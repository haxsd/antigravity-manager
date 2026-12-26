//! 文档解析与无损编辑工具：
//! - `files_read_doc`：原生提取 `.docx` 与文本型 `.pdf` 内容
//! - `files_patch_docx`：原地保样式修改 `.docx`（保留样式、页眉页脚、图片与表格边框）
//! - `files_read_image`：读取工作区图片并返回原生 MCP 图像内容块

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::ops::Range;

use serde_json::{json, Value};

use super::{bool_arg, ok, ok_blocks, str_arg, tool_schema, u64_arg, ToolContext, ToolOutput};
use crate::checkpoint::{atomic_write, ChangeAction};
use crate::security::{ensure_writable, redact_secrets, resolve_workspace_path};

const DEFAULT_MAX_CHARS: usize = 12_000;
const MAX_DOC_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DOCX_EDITS: usize = 50;
const MAX_ZIP_ENTRIES: usize = 2_000;
const MAX_DOCX_XML_BYTES: u64 = 16 * 1024 * 1024;

pub fn def_files_read_doc() -> Value {
    tool_schema(
        "files_read_doc",
        "读取 Word / PDF 文档",
        "原生解析 .docx 与文本型 .pdf 并返回正文（不是二进制乱码）。可分段读取以适配上下文长度。若需保留样式的原地修改 .docx，请调用 files_patch_docx。",
        json!({
            "path": {"type": "string", "description": "相对工作区的文档路径（.docx / .pdf）"},
            "max_chars": {"type": "integer", "minimum": 500, "maximum": 60000, "description": "本次最多返回字符数，默认 12000"},
            "offset_chars": {"type": "integer", "minimum": 0, "description": "从第几个字符开始（分页读取）"},
            "start_page": {"type": "integer", "minimum": 1, "description": "PDF 起始页（1 基）"},
            "end_page": {"type": "integer", "minimum": 1, "description": "PDF 结束页（含）"},
            "include_tables": {"type": "boolean", "description": "docx 是否包含表格文本，默认 true"}
        }),
        vec!["path"],
    )
}

pub async fn files_read_doc(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();
    let rel = str_arg(args, "path").ok_or("缺少 path")?;
    let max_chars =
        u64_arg(args, "max_chars", DEFAULT_MAX_CHARS as u64).clamp(500, 60_000) as usize;
    let offset_chars = u64_arg(args, "offset_chars", 0) as usize;
    let include_tables = bool_arg(args, "include_tables", true);
    let start_page = args
        .get("start_page")
        .and_then(|v| v.as_u64())
        .map(|v| v.max(1) as usize);
    let end_page = args
        .get("end_page")
        .and_then(|v| v.as_u64())
        .map(|v| v.max(1) as usize);

    let target = resolve_workspace_path(&root, &rel, false).map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&target).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(format!("{rel} 不是文件"));
    }
    if meta.len() > MAX_DOC_BYTES {
        return Err(format!(
            "文档过大（{} MiB），上限 32 MiB",
            meta.len() / 1024 / 1024
        ));
    }
    let ext = target
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    let permit = ctx
        .io_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    let path = target.clone();
    let body = tokio::task::spawn_blocking(move || -> Result<DocExtract, String> {
        let _p = permit;
        match ext.as_str() {
            "docx" | "docm" => extract_docx(&path, include_tables),
            "pdf" => extract_pdf(&path, start_page, end_page),
            other => Err(format!(
                "不支持的文件类型 .{other}（仅支持 .docx / .pdf；.doc 请另存为 .docx）"
            )),
        }
    })
    .await
    .map_err(|e| e.to_string())??;

    let total_chars = body.text.chars().count();
    let total_pages = body.pages;
    let raw_slice: String = body
        .text
        .chars()
        .skip(offset_chars)
        .take(max_chars)
        .collect();
    // 分页偏移量必须按脱敏前的原始字符数推进：脱敏会把密钥替换成更短的
    // `[REDACTED]`，若用脱敏后的长度算 offset，下一页会重复已读内容。
    let raw_consumed = raw_slice.chars().count();
    let slice = redact_secrets(&raw_slice);
    let next_offset = offset_chars + raw_consumed;
    let truncated = next_offset < total_chars;

    let mut payload = json!({
        "path": rel,
        "kind": body.kind,
        "total_chars": total_chars,
        "offset_chars": offset_chars,
        "returned_chars": slice.chars().count(),
        "truncated": truncated,
        "next_offset_chars": if truncated { Some(next_offset) } else { None::<usize> },
        "content": slice,
    });
    if let Some(pages) = total_pages {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("total_pages".into(), json!(pages));
        }
    }
    if body.text.trim().is_empty() {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "note".into(),
                json!("未提取到文字：可能是扫描件/图片型 PDF，请直接把该文件拖入网页端让模型原生识图。"),
            );
        }
    }
    ok(payload)
}

struct DocExtract {
    kind: &'static str,
    text: String,
    pages: Option<usize>,
}

/// 从 `.docx` 原始字节中提取纯文本（供读文档与变更 Diff 复用）。
pub fn extract_docx_bytes(bytes: &[u8], include_tables: bool) -> Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("不是合法的 .docx（zip）: {e}"))?;
    let xml = read_docx_document_xml_with_limit(&mut archive, MAX_ZIP_ENTRIES, MAX_DOCX_XML_BYTES)?;
    docx_xml_to_text(&xml, include_tables)
}

/// 读取 `word/document.xml`，同时限制压缩条目数与解压后大小，防御高压缩比 ZIP 炸弹。
fn read_docx_document_xml_with_limit<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    max_entries: usize,
    max_xml_bytes: u64,
) -> Result<String, String> {
    if archive.len() > max_entries {
        return Err(format!(
            "压缩包条目数（{}）超过上限 {max_entries}，已拒绝处理",
            archive.len()
        ));
    }
    let entry = archive
        .by_name("word/document.xml")
        .map_err(|_| "缺少 word/document.xml，可能不是 Word 文档".to_string())?;
    if entry.size() > max_xml_bytes {
        return Err(format!(
            "word/document.xml 解压后大小（{} MiB）超过上限 {} MiB，已拒绝处理",
            entry.size() / 1024 / 1024,
            max_xml_bytes / 1024 / 1024
        ));
    }
    let mut raw = Vec::with_capacity(entry.size().min(max_xml_bytes) as usize);
    entry
        .take(max_xml_bytes + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > max_xml_bytes {
        return Err(format!(
            "word/document.xml 解压后超过 {} MiB 上限（疑似 ZIP 炸弹），已拒绝处理",
            max_xml_bytes / 1024 / 1024
        ));
    }
    String::from_utf8(raw).map_err(|e| format!("document.xml 不是合法 UTF-8: {e}"))
}

fn extract_docx(path: &std::path::Path, include_tables: bool) -> Result<DocExtract, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("打开失败: {e}"))?;
    let text = extract_docx_bytes(&bytes, include_tables)?;
    Ok(DocExtract {
        kind: "docx",
        text,
        pages: None,
    })
}

/// 解码 XML 实体引用（quick-xml 0.42 会把 `&amp;` 等拆成独立 GeneralRef 事件）。
fn decode_general_ref(r: &quick_xml::events::BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = r.resolve_char_ref() {
        return ch.to_string();
    }
    match r.as_ref() {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        other => format!("&{other};"),
    }
}

/// 把 `word/document.xml` 转换为可读文本：段落换行、表格按 `|` 分列。
pub fn docx_xml_to_text(xml: &str, include_tables: bool) -> Result<String, String> {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = String::new();
    let mut in_text = false;
    let mut depth_table = 0usize;
    let mut in_table_cell = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let name = e.name();
                match name.as_ref() {
                    "w:t" => in_text = true,
                    "w:tab" => out.push('\t'),
                    "w:br" => out.push('\n'),
                    "w:tbl" => depth_table += 1,
                    "w:tc" => in_table_cell = true,
                    _ => {}
                }
            }
            Ok(Event::End(e)) => match e.name().as_ref() {
                "w:t" => in_text = false,
                "w:p" => {
                    if !in_table_cell || include_tables {
                        out.push('\n');
                    }
                }
                "w:tc" => {
                    if include_tables && depth_table > 0 {
                        out.push_str(" | ");
                    }
                    in_table_cell = false;
                }
                "w:tr" => {
                    if include_tables && depth_table > 0 {
                        out.push('\n');
                    }
                }
                "w:tbl" => {
                    depth_table = depth_table.saturating_sub(1);
                    out.push('\n');
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_text && (include_tables || depth_table == 0) => {
                let raw = quick_xml::escape::unescape(t.as_ref()).map_err(|e| e.to_string())?;
                out.push_str(&raw);
            }
            Ok(Event::GeneralRef(r)) if in_text && (include_tables || depth_table == 0) => {
                out.push_str(&decode_general_ref(&r));
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 document.xml 失败: {e}")),
            _ => {}
        }
    }
    Ok(normalize_blank_lines(&out))
}

fn normalize_blank_lines(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut blank_run = 0;
    for line in raw.split('\n') {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
            out.push('\n');
        } else {
            blank_run = 0;
            out.push_str(trimmed);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

fn extract_pdf(
    path: &std::path::Path,
    start_page: Option<usize>,
    end_page: Option<usize>,
) -> Result<DocExtract, String> {
    let text = pdf_extract::extract_text(path).map_err(|e| format!("PDF 解析失败: {e}"))?;
    let mut pages_vec: Vec<&str> = text.split('\u{c}').collect();
    if pages_vec.len() > 1
        && pages_vec
            .last()
            .map(|s| s.trim().is_empty())
            .unwrap_or(false)
    {
        pages_vec.pop();
    }
    let total = pages_vec.len();
    let text = if total > 1 && (start_page.is_some() || end_page.is_some()) {
        let s = start_page.unwrap_or(1).clamp(1, total);
        let e = end_page.unwrap_or(total).clamp(s, total);
        pages_vec[s - 1..e].join("\n\n")
    } else {
        text.replace('\u{c}', "\n\n")
    };
    Ok(DocExtract {
        kind: "pdf",
        text: text.trim().to_string(),
        pages: if total > 1 { Some(total) } else { None },
    })
}

fn image_mime(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

pub fn def_files_read_image() -> Value {
    tool_schema(
        "files_read_image",
        "读取图片",
        "读取工作区内的图片（.png/.jpg/.webp/.gif）并作为原生图像内容返回，让模型直接看图（支持截图、设计稿、图表）。",
        json!({
            "path": {"type": "string", "description": "相对工作区的图片路径"}
        }),
        vec!["path"],
    )
}

pub async fn files_read_image(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    use base64::Engine;
    let root = ctx.workspace_or_err()?.clone();
    let rel = str_arg(args, "path").ok_or("缺少 path")?;
    let target = resolve_workspace_path(&root, &rel, false).map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&target).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(format!("{rel} 不是文件"));
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(format!("图片过大（{} KiB），上限 4 MiB", meta.len() / 1024));
    }
    let ext = target
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mime = image_mime(&ext).ok_or_else(|| {
        format!("不支持的图片类型 .{ext}（仅支持 .png / .jpg / .jpeg / .webp / .gif）")
    })?;
    let permit = ctx
        .io_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    let path = target.clone();
    let bytes = tokio::task::spawn_blocking(move || {
        let _p = permit;
        std::fs::read(&path)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let summary = format!("read image {rel} ({mime}, {} bytes)", bytes.len());
    ok_blocks(
        vec![
            json!({"type": "text", "text": format!("image {rel} ({mime}, {} bytes)", bytes.len())}),
            json!({"type": "image", "data": data, "mimeType": mime}),
        ],
        summary,
    )
}

// ============================================================================
// files_patch_docx：保样式原地修改 .docx Word 文档
// ============================================================================

#[derive(Debug, Clone)]
pub enum DocxOp {
    Replace {
        target: String,
        replacement: String,
        replace_all: bool,
    },
    InsertAfter {
        target: String,
        text: String,
    },
    InsertBefore {
        target: String,
        text: String,
    },
    DeleteParagraph {
        target: String,
    },
}

#[derive(Debug, Clone)]
enum ParaPart {
    TextSeg {
        open_tag_start: usize,
        open_tag_end: usize,
        inner_start: usize,
        inner_end: usize,
        is_empty_tag: bool,
        decoded: String,
        logical_start: usize,
        logical_end: usize,
    },
    Break {
        span: Range<usize>,
        logical_start: usize,
        logical_end: usize,
    },
}

impl ParaPart {
    fn logical_range(&self) -> Range<usize> {
        match self {
            ParaPart::TextSeg {
                logical_start,
                logical_end,
                ..
            } => *logical_start..*logical_end,
            ParaPart::Break {
                logical_start,
                logical_end,
                ..
            } => *logical_start..*logical_end,
        }
    }
}

#[derive(Debug, Clone)]
struct Paragraph {
    span: Range<usize>,
    ppr_span: Option<Range<usize>>,
    first_rpr_span: Option<Range<usize>>,
    has_sect_pr: bool,
    tc_id: Option<usize>,
    is_sole_tc_paragraph: bool,
    parts: Vec<ParaPart>,
    full_text: String,
}

struct ParagraphBuilder {
    p_start: usize,
    base_depth: usize,
    ppr_start: Option<usize>,
    ppr_span: Option<Range<usize>>,
    first_rpr_start: Option<usize>,
    first_rpr_span: Option<Range<usize>>,
    in_first_run: bool,
    seen_run: bool,
    has_sect_pr: bool,
    tc_id: Option<usize>,
    parts: Vec<ParaPart>,
    full_text: String,
    open_wt: Option<(usize, usize, String)>,
}

struct TcState {
    id: usize,
    p_depth_at_open: usize,
}

pub fn def_files_patch_docx() -> Value {
    tool_schema(
        "files_patch_docx",
        "保样式修改 Word 文档",
        "原地修改 .docx/.docm 正文与表格文字，保留原模板样式、页眉页脚、图片与表格边框。支持跨 XML fragment 自动拼接、在指定段落前后插入新段落、删除段落。适用边界：覆盖正文与表格中的纯文字；不覆盖批注、修订轨迹、超链接目标与复杂域代码。修改前纯内存预检并留存整份原文件快照，可一键完整还原。",
        json!({
            "path": {"type": "string", "description": "相对工作区的 .docx / .docm 路径"},
            "edits": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_DOCX_EDITS,
                "description": "按顺序执行的编辑操作列表（最多 50 条）",
                "items": {
                    "type": "object",
                    "properties": {
                        "op": {
                            "type": "string",
                            "enum": ["replace", "insert_after", "insert_before", "delete_paragraph"],
                            "description": "操作类型，默认 replace"
                        },
                        "target": {
                            "type": "string",
                            "description": "待替换原文本（replace），或用于唯一匹配锚点段落的文本片段（insert_after / insert_before / delete_paragraph）"
                        },
                        "replacement": {
                            "type": "string",
                            "description": "op=replace 时的替换文本（支持 \\n 换行）"
                        },
                        "text": {
                            "type": "string",
                            "description": "op=insert_after / insert_before 时的新段落正文（自动克隆锚点段落样式）"
                        },
                        "replace_all": {
                            "type": "boolean",
                            "description": "仅 op=replace 有效：是否替换全部匹配项，默认 false（非唯一匹配时报错）"
                        }
                    },
                    "required": ["target"],
                    "additionalProperties": false
                }
            }
        }),
        vec!["path", "edits"],
    )
}

fn parse_docx_ops(args: &Value) -> Result<Vec<DocxOp>, String> {
    let raw = args
        .get("edits")
        .and_then(|v| v.as_array())
        .ok_or("缺少 edits 数组")?;
    if raw.is_empty() {
        return Err("edits 不能为空".into());
    }
    if raw.len() > MAX_DOCX_EDITS {
        return Err(format!(
            "单次最多 {MAX_DOCX_EDITS} 条编辑（当前 {} 条）",
            raw.len()
        ));
    }
    let mut ops = Vec::with_capacity(raw.len());
    for (idx, item) in raw.iter().enumerate() {
        let op_name = item.get("op").and_then(|v| v.as_str()).unwrap_or("replace");
        let target = item
            .get("target")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("edits[{idx}] 缺少 target"))?
            .to_string();
        if target.is_empty() {
            return Err(format!("edits[{idx}].target 不能为空"));
        }
        match op_name {
            "replace" => {
                let replacement = item
                    .get("replacement")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("edits[{idx}] op=replace 缺少 replacement"))?
                    .to_string();
                let replace_all = item
                    .get("replace_all")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                ops.push(DocxOp::Replace {
                    target,
                    replacement,
                    replace_all,
                });
            }
            "insert_after" => {
                let text = item
                    .get("text")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("edits[{idx}] op=insert_after 缺少 text"))?
                    .to_string();
                ops.push(DocxOp::InsertAfter { target, text });
            }
            "insert_before" => {
                let text = item
                    .get("text")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("edits[{idx}] op=insert_before 缺少 text"))?
                    .to_string();
                ops.push(DocxOp::InsertBefore { target, text });
            }
            "delete_paragraph" => {
                ops.push(DocxOp::DeleteParagraph { target });
            }
            other => return Err(format!("edits[{idx}] 不支持的 op: {other}")),
        }
    }
    Ok(ops)
}

/// 解析 `word/document.xml` 为带精确字节区间的段落结构。
fn parse_paragraphs(xml: &str) -> Result<Vec<Paragraph>, String> {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut depth = 0usize;
    let mut del_depth = 0usize;
    let mut instr_depth = 0usize;
    let mut next_tc_id = 1usize;
    let mut tc_stack: Vec<TcState> = Vec::new();
    let mut p_stack: Vec<ParagraphBuilder> = Vec::new();
    let mut paragraphs: Vec<Paragraph> = Vec::new();

    loop {
        let ev_start = reader.buffer_position() as usize;
        let ev = reader.read_event();
        let ev_end = reader.buffer_position() as usize;

        match ev {
            Ok(Event::Start(e)) => {
                let tag = e.name().as_ref().to_string();
                depth += 1;
                match tag.as_str() {
                    "w:del" => del_depth += 1,
                    "w:instrText" | "w:delText" => instr_depth += 1,
                    "w:tc" => {
                        tc_stack.push(TcState {
                            id: next_tc_id,
                            p_depth_at_open: p_stack.len(),
                        });
                        next_tc_id += 1;
                    }
                    "w:p" => {
                        let tc_id = tc_stack.last().and_then(|tc| {
                            if p_stack.len() == tc.p_depth_at_open {
                                Some(tc.id)
                            } else {
                                None
                            }
                        });
                        p_stack.push(ParagraphBuilder {
                            p_start: ev_start,
                            base_depth: depth,
                            ppr_start: None,
                            ppr_span: None,
                            first_rpr_start: None,
                            first_rpr_span: None,
                            in_first_run: false,
                            seen_run: false,
                            has_sect_pr: false,
                            tc_id,
                            parts: Vec::new(),
                            full_text: String::new(),
                            open_wt: None,
                        });
                    }
                    "w:pPr" => {
                        if let Some(p) = p_stack.last_mut() {
                            if depth == p.base_depth + 1 && p.ppr_span.is_none() {
                                p.ppr_start = Some(ev_start);
                            }
                        }
                    }
                    "w:sectPr" => {
                        if let Some(p) = p_stack.last_mut() {
                            p.has_sect_pr = true;
                        }
                    }
                    "w:r" => {
                        if let Some(p) = p_stack.last_mut() {
                            if depth == p.base_depth + 1 && !p.seen_run && del_depth == 0 {
                                p.seen_run = true;
                                p.in_first_run = true;
                            }
                        }
                    }
                    "w:rPr" => {
                        if let Some(p) = p_stack.last_mut() {
                            if p.in_first_run
                                && depth == p.base_depth + 2
                                && p.first_rpr_span.is_none()
                            {
                                p.first_rpr_start = Some(ev_start);
                            }
                        }
                    }
                    "w:t" if del_depth == 0 && instr_depth == 0 => {
                        if let Some(p) = p_stack.last_mut() {
                            p.open_wt = Some((ev_start, ev_end, String::new()));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let tag = e.name().as_ref().to_string();
                match tag.as_str() {
                    "w:sectPr" => {
                        if let Some(p) = p_stack.last_mut() {
                            p.has_sect_pr = true;
                        }
                    }
                    "w:t" if del_depth == 0 && instr_depth == 0 => {
                        if let Some(p) = p_stack.last_mut() {
                            let ls = p.full_text.len();
                            p.parts.push(ParaPart::TextSeg {
                                open_tag_start: ev_start,
                                open_tag_end: ev_end,
                                inner_start: ev_end,
                                inner_end: ev_end,
                                is_empty_tag: true,
                                decoded: String::new(),
                                logical_start: ls,
                                logical_end: ls,
                            });
                        }
                    }
                    "w:br" | "w:tab" if del_depth == 0 && instr_depth == 0 => {
                        if let Some(p) = p_stack.last_mut() {
                            let ch = if tag == "w:tab" { '\t' } else { '\n' };
                            let ls = p.full_text.len();
                            p.full_text.push(ch);
                            let le = p.full_text.len();
                            p.parts.push(ParaPart::Break {
                                span: ev_start..ev_end,
                                logical_start: ls,
                                logical_end: le,
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) if del_depth == 0 && instr_depth == 0 => {
                if let Some(p) = p_stack.last_mut() {
                    if let Some((_, _, ref mut buf)) = p.open_wt {
                        let raw =
                            quick_xml::escape::unescape(t.as_ref()).map_err(|e| e.to_string())?;
                        buf.push_str(&raw);
                    }
                }
            }
            Ok(Event::GeneralRef(r)) if del_depth == 0 && instr_depth == 0 => {
                if let Some(p) = p_stack.last_mut() {
                    if let Some((_, _, ref mut buf)) = p.open_wt {
                        buf.push_str(&decode_general_ref(&r));
                    }
                }
            }
            Ok(Event::End(e)) => {
                let tag = e.name().as_ref().to_string();
                match tag.as_str() {
                    "w:t" => {
                        if let Some(p) = p_stack.last_mut() {
                            if let Some((tag_s, tag_e, decoded)) = p.open_wt.take() {
                                let ls = p.full_text.len();
                                p.full_text.push_str(&decoded);
                                let le = p.full_text.len();
                                p.parts.push(ParaPart::TextSeg {
                                    open_tag_start: tag_s,
                                    open_tag_end: tag_e,
                                    inner_start: tag_e,
                                    inner_end: ev_start,
                                    is_empty_tag: false,
                                    decoded,
                                    logical_start: ls,
                                    logical_end: le,
                                });
                            }
                        }
                    }
                    "w:rPr" => {
                        if let Some(p) = p_stack.last_mut() {
                            if let Some(s) = p.first_rpr_start.take() {
                                p.first_rpr_span = Some(s..ev_end);
                            }
                        }
                    }
                    "w:r" => {
                        if let Some(p) = p_stack.last_mut() {
                            if depth == p.base_depth + 1 {
                                p.in_first_run = false;
                            }
                        }
                    }
                    "w:pPr" => {
                        if let Some(p) = p_stack.last_mut() {
                            if depth == p.base_depth + 1 {
                                if let Some(s) = p.ppr_start.take() {
                                    p.ppr_span = Some(s..ev_end);
                                }
                            }
                        }
                    }
                    "w:p" => {
                        if let Some(p) = p_stack.pop() {
                            paragraphs.push(Paragraph {
                                span: p.p_start..ev_end,
                                ppr_span: p.ppr_span,
                                first_rpr_span: p.first_rpr_span,
                                has_sect_pr: p.has_sect_pr,
                                tc_id: p.tc_id,
                                is_sole_tc_paragraph: false,
                                parts: p.parts,
                                full_text: p.full_text,
                            });
                        }
                    }
                    "w:tc" => {
                        tc_stack.pop();
                    }
                    "w:instrText" | "w:delText" => instr_depth = instr_depth.saturating_sub(1),
                    "w:del" => del_depth = del_depth.saturating_sub(1),
                    _ => {}
                }
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 document.xml 失败: {e}")),
            _ => {}
        }
    }

    // 统计每个表格单元格内的段落数，保护仅剩 1 段的单元格不被删空 `<w:p>`
    let mut tc_counts: HashMap<usize, usize> = HashMap::new();
    for p in &paragraphs {
        if let Some(id) = p.tc_id {
            *tc_counts.entry(id).or_insert(0) += 1;
        }
    }
    for p in &mut paragraphs {
        if let Some(id) = p.tc_id {
            p.is_sole_tc_paragraph = tc_counts.get(&id).copied().unwrap_or(0) <= 1;
        }
    }
    // 按文档出现顺序排列（文本框嵌套场景下内层 p 先 finish，按 span.start 排序保持序）
    paragraphs.sort_by_key(|p| p.span.start);
    Ok(paragraphs)
}

fn escape_xml_text_only(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push('\t'),
            '\n' | '\r' => {}
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

/// 转义普通文本，并把 `\n` 转为 Word 内嵌换行 `</w:t><w:br/><w:t xml:space="preserve">`。
fn escape_xml_with_breaks(s: &str) -> String {
    let normalized = s.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            out.push_str("</w:t><w:br/><w:t xml:space=\"preserve\">");
        }
        out.push_str(&escape_xml_text_only(line));
    }
    out
}

fn needs_xml_space_preserve(s: &str) -> bool {
    s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace) || s.contains("  ")
}

/// 生成单个 `TextSeg` 被更新后的字节区间补丁。
fn build_text_seg_patch(
    xml: &str,
    open_tag_start: usize,
    open_tag_end: usize,
    inner_start: usize,
    inner_end: usize,
    is_empty_tag: bool,
    new_text: &str,
) -> (Range<usize>, String) {
    let escaped = escape_xml_with_breaks(new_text);
    if is_empty_tag {
        let space = if needs_xml_space_preserve(new_text) {
            " xml:space=\"preserve\""
        } else {
            ""
        };
        return (
            open_tag_start..open_tag_end,
            format!("<w:t{space}>{escaped}</w:t>"),
        );
    }
    let open_tag = &xml[open_tag_start..open_tag_end];
    let has_preserve =
        open_tag.contains("xml:space=\"preserve\"") || open_tag.contains("xml:space='preserve'");
    if !has_preserve && needs_xml_space_preserve(new_text) && open_tag.ends_with('>') {
        // 在开标签 `>` 前插入 ` xml:space="preserve"` 并同时替换内容，保留所有原有属性
        return (
            (open_tag_end - 1)..inner_end,
            format!(" xml:space=\"preserve\">{escaped}"),
        );
    }
    (inner_start..inner_end, escaped)
}

/// 从 `<w:pPr>...</w:pPr>` 中剥离 `<w:sectPr>`，防止插入新段落时意外复制分节符。
fn strip_sect_pr(ppr: &str) -> String {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;

    let mut reader = Reader::from_str(ppr);
    reader.config_mut().trim_text(false);
    let mut out = String::with_capacity(ppr.len());
    let mut sect_depth = 0usize;
    loop {
        let s = reader.buffer_position() as usize;
        let ev = reader.read_event();
        let e = reader.buffer_position() as usize;
        match ev {
            Ok(Event::Start(tag)) => {
                if tag.name().as_ref() == "w:sectPr" {
                    sect_depth += 1;
                } else if sect_depth == 0 {
                    out.push_str(&ppr[s..e]);
                }
            }
            Ok(Event::Empty(tag)) => {
                if tag.name().as_ref() != "w:sectPr" && sect_depth == 0 {
                    out.push_str(&ppr[s..e]);
                }
            }
            Ok(Event::End(tag)) => {
                if tag.name().as_ref() == "w:sectPr" {
                    sect_depth = sect_depth.saturating_sub(1);
                } else if sect_depth == 0 {
                    out.push_str(&ppr[s..e]);
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {
                if sect_depth == 0 {
                    out.push_str(&ppr[s..e]);
                }
            }
            Err(_) => return ppr.to_string(),
        }
    }
    out
}

fn find_non_overlapping_matches(haystack: &str, needle: &str) -> Vec<(usize, usize)> {
    let mut res = Vec::new();
    let mut offset = 0usize;
    while offset <= haystack.len() {
        let Some(pos) = haystack[offset..].find(needle) else {
            break;
        };
        let start = offset + pos;
        let end = start + needle.len();
        res.push((start, end));
        offset = end;
    }
    res
}

fn apply_byte_patches(
    xml: &str,
    mut patches: Vec<(Range<usize>, String)>,
) -> Result<String, String> {
    patches.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(xml.len());
    let mut cursor = 0usize;
    for (range, rep) in patches {
        if range.start < cursor || range.end > xml.len() || range.start > range.end {
            return Err("内部 XML 补丁区间冲突，操作已中止".into());
        }
        out.push_str(&xml[cursor..range.start]);
        out.push_str(&rep);
        cursor = range.end;
    }
    out.push_str(&xml[cursor..]);
    Ok(out)
}

fn apply_replace_in_paragraph(
    xml: &str,
    para: &Paragraph,
    matches: &[(usize, usize)],
    replacement: &str,
) -> Result<Vec<(Range<usize>, String)>, String> {
    #[derive(Clone)]
    enum PartBuf {
        Text {
            open_tag_start: usize,
            open_tag_end: usize,
            inner_start: usize,
            inner_end: usize,
            is_empty_tag: bool,
            ls: usize,
            orig: String,
            cur: String,
        },
        Break {
            span: Range<usize>,
            removed: bool,
        },
    }

    let mut bufs: Vec<PartBuf> = para
        .parts
        .iter()
        .map(|p| match p {
            ParaPart::TextSeg {
                open_tag_start,
                open_tag_end,
                inner_start,
                inner_end,
                is_empty_tag,
                decoded,
                logical_start,
                ..
            } => PartBuf::Text {
                open_tag_start: *open_tag_start,
                open_tag_end: *open_tag_end,
                inner_start: *inner_start,
                inner_end: *inner_end,
                is_empty_tag: *is_empty_tag,
                ls: *logical_start,
                orig: decoded.clone(),
                cur: decoded.clone(),
            },
            ParaPart::Break { span, .. } => PartBuf::Break {
                span: span.clone(),
                removed: false,
            },
        })
        .collect();

    // 从后往前逐一应用段落内命中：右边替换不会影响左边尚未触及的原始逻辑偏移
    for &(m_start, m_end) in matches.iter().rev() {
        let mut i0: Option<usize> = None;
        let mut i1: Option<usize> = None;
        for (idx, part) in para.parts.iter().enumerate() {
            let r = part.logical_range();
            if r.start < m_end && r.end > m_start {
                if i0.is_none() {
                    i0 = Some(idx);
                }
                i1 = Some(idx);
            }
        }
        let (Some(i0), Some(i1)) = (i0, i1) else {
            return Err("无法定位目标文本所在的 XML 片段".into());
        };
        let host = (i0..=i1)
            .find(|&idx| matches!(bufs[idx], PartBuf::Text { .. }))
            .ok_or("目标不能仅包含纯换行或制表符，请包含前后文字")?;

        if i0 == i1 {
            if let PartBuf::Text {
                ls, ref mut cur, ..
            } = bufs[host]
            {
                let local_s = m_start - ls;
                let local_e = m_end - ls;
                cur.replace_range(local_s..local_e, replacement);
            }
        } else {
            for item in &mut bufs[i0..host] {
                if let PartBuf::Break { removed, .. } = item {
                    *removed = true;
                }
            }
            if let PartBuf::Text {
                ls, ref mut cur, ..
            } = bufs[host]
            {
                let prefix = if host == i0 {
                    cur[..(m_start - ls)].to_string()
                } else {
                    String::new()
                };
                *cur = format!("{prefix}{replacement}");
            }
            for item in &mut bufs[(host + 1)..i1] {
                match item {
                    PartBuf::Text { cur, .. } => cur.clear(),
                    PartBuf::Break { removed, .. } => *removed = true,
                }
            }
            match bufs[i1] {
                PartBuf::Text {
                    ls, ref mut cur, ..
                } => {
                    let cut = m_end - ls;
                    *cur = cur[cut..].to_string();
                }
                PartBuf::Break {
                    ref mut removed, ..
                } => {
                    *removed = true;
                }
            }
        }
    }

    let mut patches = Vec::new();
    for buf in bufs {
        match buf {
            PartBuf::Text {
                open_tag_start,
                open_tag_end,
                inner_start,
                inner_end,
                is_empty_tag,
                orig,
                cur,
                ..
            } if cur != orig => {
                patches.push(build_text_seg_patch(
                    xml,
                    open_tag_start,
                    open_tag_end,
                    inner_start,
                    inner_end,
                    is_empty_tag,
                    &cur,
                ));
            }
            PartBuf::Break {
                span,
                removed: true,
            } => {
                patches.push((span, String::new()));
            }
            _ => {}
        }
    }
    Ok(patches)
}

fn find_unique_anchor<'a>(
    paragraphs: &'a [Paragraph],
    target: &str,
    op_label: &str,
) -> Result<&'a Paragraph, String> {
    let hits: Vec<&Paragraph> = paragraphs
        .iter()
        .filter(|p| p.full_text.contains(target))
        .collect();
    if hits.is_empty() {
        return Err(format!(
            "{op_label} 未找到包含指定文本的段落（请先用 files_read_doc 确认原文）: {target}"
        ));
    }
    if hits.len() > 1 {
        return Err(format!(
            "{op_label} 匹配到 {} 个段落，target 必须唯一；请提供更长的上下文片段",
            hits.len()
        ));
    }
    Ok(hits[0])
}

fn apply_single_docx_op(xml: &str, op: &DocxOp) -> Result<(String, usize), String> {
    let paragraphs = parse_paragraphs(xml)?;
    match op {
        DocxOp::Replace {
            target,
            replacement,
            replace_all,
        } => {
            let mut per_para: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
            let mut total_hits = 0usize;
            for (idx, p) in paragraphs.iter().enumerate() {
                let hits = find_non_overlapping_matches(&p.full_text, target);
                if !hits.is_empty() {
                    total_hits += hits.len();
                    per_para.push((idx, hits));
                }
            }
            if total_hits == 0 {
                return Err(format!(
                    "未找到要替换的文本（跨样式碎片已自动拼接；请先用 files_read_doc 核对原文）: {target}"
                ));
            }
            if total_hits > 1 && !replace_all {
                return Err(format!(
                    "匹配到 {total_hits} 处文本，非唯一匹配；请补充更多上下文，或设置 replace_all=true"
                ));
            }
            let mut patches = Vec::new();
            for (p_idx, hits) in per_para {
                patches.extend(apply_replace_in_paragraph(
                    xml,
                    &paragraphs[p_idx],
                    &hits,
                    replacement,
                )?);
            }
            let next_xml = apply_byte_patches(xml, patches)?;
            Ok((next_xml, total_hits))
        }
        DocxOp::InsertAfter { target, text } | DocxOp::InsertBefore { target, text } => {
            let is_after = matches!(op, DocxOp::InsertAfter { .. });
            let label = if is_after {
                "insert_after"
            } else {
                "insert_before"
            };
            let anchor = find_unique_anchor(&paragraphs, target, label)?;
            let ppr = anchor
                .ppr_span
                .as_ref()
                .map(|r| strip_sect_pr(&xml[r.clone()]))
                .unwrap_or_default();
            let rpr = anchor
                .first_rpr_span
                .as_ref()
                .map(|r| &xml[r.clone()])
                .unwrap_or("");
            let escaped = escape_xml_with_breaks(text);
            let space = if needs_xml_space_preserve(text) {
                " xml:space=\"preserve\""
            } else {
                ""
            };
            let new_para = format!("<w:p>{ppr}<w:r>{rpr}<w:t{space}>{escaped}</w:t></w:r></w:p>");
            let pos = if is_after {
                anchor.span.end
            } else {
                anchor.span.start
            };
            let next_xml = apply_byte_patches(xml, vec![(pos..pos, new_para)])?;
            Ok((next_xml, 1))
        }
        DocxOp::DeleteParagraph { target } => {
            let anchor = find_unique_anchor(&paragraphs, target, "delete_paragraph")?;
            let patches = if anchor.has_sect_pr || anchor.is_sole_tc_paragraph {
                // 分节符或表格单元格唯一段落不可直接移除 <w:p>，改为清空正文保结构
                anchor
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        ParaPart::TextSeg {
                            inner_start,
                            inner_end,
                            is_empty_tag: false,
                            decoded,
                            ..
                        } if !decoded.is_empty() => Some((*inner_start..*inner_end, String::new())),
                        ParaPart::Break { span, .. } => Some((span.clone(), String::new())),
                        _ => None,
                    })
                    .collect()
            } else {
                vec![(anchor.span.clone(), String::new())]
            };
            let next_xml = apply_byte_patches(xml, patches)?;
            Ok((next_xml, 1))
        }
    }
}

fn validate_xml_wellformed(xml: &str) -> Result<(), String> {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => return Ok(()),
            Err(e) => return Err(format!("生成后的 document.xml 校验失败: {e}")),
            _ => {}
        }
    }
}

/// 在纯内存中完成所有补丁，验证 XML 合法后无损重打包 `.docx`。
pub fn patch_docx_bytes(orig_bytes: &[u8], ops: &[DocxOp]) -> Result<(Vec<u8>, usize), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(orig_bytes))
        .map_err(|e| format!("不是合法的 .docx（zip）: {e}"))?;
    let mut xml =
        read_docx_document_xml_with_limit(&mut archive, MAX_ZIP_ENTRIES, MAX_DOCX_XML_BYTES)?;

    let mut total_changes = 0usize;
    for op in ops {
        let (next, count) = apply_single_docx_op(&xml, op)?;
        xml = next;
        total_changes += count;
    }
    validate_xml_wellformed(&xml)?;

    let mut out_buf = Cursor::new(Vec::with_capacity(orig_bytes.len() + 4096));
    {
        let mut zw = zip::ZipWriter::new(&mut out_buf);
        let len = archive.len();
        for i in 0..len {
            let entry = archive
                .by_index_raw(i)
                .map_err(|e| format!("读取压缩条目失败: {e}"))?;
            if entry
                .name()
                .map(|n| n == "word/document.xml")
                .unwrap_or(false)
            {
                drop(entry);
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                zw.start_file("word/document.xml", opts)
                    .map_err(|e| format!("写入 document.xml 失败: {e}"))?;
                zw.write_all(xml.as_bytes()).map_err(|e| e.to_string())?;
            } else {
                zw.raw_copy_file(entry)
                    .map_err(|e| format!("复制压缩条目失败: {e}"))?;
            }
        }
        zw.finish().map_err(|e| format!("封装 .docx 失败: {e}"))?;
    }
    Ok((out_buf.into_inner(), total_changes))
}

pub async fn files_patch_docx(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    ensure_writable(ctx.profile, ctx.writes_paused).map_err(|e| e.to_string())?;
    let root = ctx.workspace_or_err()?.clone();
    let rel = str_arg(args, "path").ok_or("缺少 path")?;
    let ops = parse_docx_ops(args)?;

    let target = resolve_workspace_path(&root, &rel, true).map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&target).map_err(|_| format!("文件不存在: {rel}"))?;
    if !meta.is_file() {
        return Err(format!("{rel} 不是文件"));
    }
    if meta.len() > MAX_DOC_BYTES {
        return Err(format!(
            "文档过大（{} MiB），上限 32 MiB",
            meta.len() / 1024 / 1024
        ));
    }
    let ext = target
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "docx" && ext != "docm" {
        return Err(format!(
            "仅支持 .docx / .docm（当前为 .{ext}；纯文本文件请用 files_patch）"
        ));
    }

    let permit = ctx
        .io_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    let path_for_read = target.clone();
    let ops_count = ops.len();
    let (repacked, replacements, after_state) = tokio::task::spawn_blocking(
        move || -> Result<(Vec<u8>, usize, crate::checkpoint::AfterState), String> {
            let _p = permit;
            let orig = std::fs::read(&path_for_read).map_err(|e| format!("读取失败: {e}"))?;
            let (repacked, replacements) = patch_docx_bytes(&orig, &ops)?;
            let after_state = crate::checkpoint::AfterState::from_bytes(&repacked);
            Ok((repacked, replacements, after_state))
        },
    )
    .await
    .map_err(|e| e.to_string())??;

    // 预检与重打包全部成功后再建快照并原子写盘，确保失败零副作用
    let checkpoint = ctx
        .checkpoints
        .create(&root, &target, &rel, ChangeAction::Modify)
        .map_err(|e| e.to_string())?;
    let new_size = repacked.len();
    if let Err(e) = atomic_write(&target, &repacked) {
        let _ = ctx.checkpoints.discard(&checkpoint.id);
        return Err(format!(
            "写入 .docx 失败（文件可能正被 Word / WPS 打开占用，请先关闭后重试）: {e}"
        ));
    }
    super::fs_tools::record_after_state_best_effort(&ctx.checkpoints, &checkpoint.id, after_state);

    ok(json!({
        "path": rel,
        "edits_applied": ops_count,
        "replacements": replacements,
        "checkpoint_id": checkpoint.id,
        "new_size": new_size,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_test_docx(doc_xml: &str, extra_files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
            zw.start_file("word/document.xml", opts).unwrap();
            zw.write_all(doc_xml.as_bytes()).unwrap();
            for (name, bytes) in extra_files {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(bytes).unwrap();
            }
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    fn read_zip_entry(docx_bytes: &[u8], name: &str) -> Vec<u8> {
        let mut ar = zip::ZipArchive::new(Cursor::new(docx_bytes)).unwrap();
        let mut out = Vec::new();
        ar.by_name(name).unwrap().read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn docx_xml_keeps_paragraph_breaks_and_tables() {
        let xml = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>第一段</w:t></w:r></w:p>
<w:p><w:r><w:t>第二段 &amp; 符号</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
        let text = docx_xml_to_text(xml, true).unwrap();
        assert!(text.contains("第一段"));
        assert!(text.contains("第二段 & 符号"));
        assert!(text.contains("A1"));
        assert!(text.contains("B2"));
    }

    #[test]
    fn docx_can_exclude_tables() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>正文段落</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>表格文字</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
        let with_tables = docx_xml_to_text(xml, true).unwrap();
        assert!(with_tables.contains("表格文字"));
        let without_tables = docx_xml_to_text(xml, false).unwrap();
        assert!(without_tables.contains("正文段落"));
        assert!(!without_tables.contains("表格文字"));
    }

    #[test]
    fn docx_fixture_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.docx");
        let bytes = build_test_docx(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Antigravity</w:t></w:r></w:p></w:body></w:document>"#,
            &[],
        );
        std::fs::write(&path, bytes).unwrap();
        let extracted = extract_docx(&path, true).unwrap();
        assert_eq!(extracted.kind, "docx");
        assert!(extracted.text.contains("Antigravity"));
    }

    #[test]
    fn patch_docx_cross_run_and_preserves_assets() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>开题</w:t></w:r><w:proofErr w:type="spellStart"/><w:r><w:rPr><w:i/></w:rPr><w:t>报告 &amp; </w:t></w:r><w:r><w:t>研究背景</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>状态：待定</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
        let styles = b"<w:styles>keep-verbatim</w:styles>";
        let pic = [0x89u8, b'P', b'N', b'G', 1, 2, 3, 4];
        let orig = build_test_docx(
            xml,
            &[("word/styles.xml", styles), ("word/media/pic.png", &pic)],
        );

        let ops = vec![
            DocxOp::Replace {
                target: "开题报告 & 研究背景".into(),
                replacement: "开题报告（终稿）".into(),
                replace_all: false,
            },
            DocxOp::Replace {
                target: "状态：待定".into(),
                replacement: "状态：已通过".into(),
                replace_all: false,
            },
        ];
        let (patched, count) = patch_docx_bytes(&orig, &ops).unwrap();
        assert_eq!(count, 2);

        let text = extract_docx_bytes(&patched, true).unwrap();
        assert!(text.contains("开题报告（终稿）"));
        assert!(!text.contains("研究背景"));
        assert!(text.contains("状态：已通过"));

        // 首段样式与非正文资源字节级无损
        let new_xml = String::from_utf8(read_zip_entry(&patched, "word/document.xml")).unwrap();
        assert!(new_xml.contains("<w:jc w:val=\"center\"/>"));
        assert!(new_xml.contains("<w:b/>"));
        assert_eq!(read_zip_entry(&patched, "word/styles.xml"), styles);
        assert_eq!(read_zip_entry(&patched, "word/media/pic.png"), pic);
    }

    #[test]
    fn patch_docx_replace_all_and_uniqueness_guard() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>项目A</w:t></w:r><w:r><w:t>和项目A</w:t></w:r></w:p>
<w:p><w:r><w:t>项目A结束</w:t></w:r></w:p>
</w:body></w:document>"#;
        let orig = build_test_docx(xml, &[]);

        let err = patch_docx_bytes(
            &orig,
            &[DocxOp::Replace {
                target: "项目A".into(),
                replacement: "项目B".into(),
                replace_all: false,
            }],
        )
        .unwrap_err();
        assert!(err.contains("3 处"));

        let (patched, count) = patch_docx_bytes(
            &orig,
            &[DocxOp::Replace {
                target: "项目A".into(),
                replacement: "项目B".into(),
                replace_all: true,
            }],
        )
        .unwrap();
        assert_eq!(count, 3);
        let text = extract_docx_bytes(&patched, true).unwrap();
        assert!(!text.contains("项目A"));
        assert!(text.contains("项目B和项目B"));
        assert!(text.contains("项目B结束"));
    }

    #[test]
    fn patch_docx_insert_strips_sect_pr_and_delete_protects_sole_tc_para() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/><w:sectPr><w:pgSz w:w="12240"/></w:sectPr></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>第一章 绪论</w:t></w:r></w:p>
<w:p><w:r><w:t>待删除整段</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>唯一表格段落</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
        let orig = build_test_docx(xml, &[]);
        let ops = vec![
            DocxOp::InsertAfter {
                target: "第一章 绪论".into(),
                text: "这是新增的引言段落\n第二行".into(),
            },
            DocxOp::DeleteParagraph {
                target: "待删除整段".into(),
            },
            DocxOp::DeleteParagraph {
                target: "唯一表格段落".into(),
            },
        ];
        let (patched, _) = patch_docx_bytes(&orig, &ops).unwrap();
        let new_xml = String::from_utf8(read_zip_entry(&patched, "word/document.xml")).unwrap();
        let text = extract_docx_bytes(&patched, true).unwrap();
        assert!(text.contains("这是新增的引言段落"));
        assert!(text.contains("第二行"));
        assert!(!text.contains("待删除整段"));
        assert!(!text.contains("唯一表格段落"));
        // sectPr 只保留原先的 1 处（插入的新段落没有复制 sectPr）
        assert_eq!(new_xml.matches("<w:sectPr").count(), 1);
        // 表格单元格内仍然保留着 <w:p>
        assert!(new_xml.contains("<w:tc><w:p>"));
        // 克隆了锚点的样式与粗体
        assert_eq!(new_xml.matches("Heading1").count(), 2);
        assert_eq!(new_xml.matches("<w:b/>").count(), 2);
    }

    #[test]
    fn docx_xml_size_limit_blocks_zip_bomb() {
        let filler = "A".repeat(MAX_DOCX_XML_BYTES as usize + 1024);
        let xml = format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{filler}</w:t></w:r></w:p></w:body></w:document>"#
        );
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("word/document.xml", opts).unwrap();
            zw.write_all(xml.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        let bytes = buf.into_inner();
        assert!(
            bytes.len() < xml.len() / 4,
            "测试样本未构成高压缩比：{} / {}",
            bytes.len(),
            xml.len()
        );
        let err = extract_docx_bytes(&bytes, true).unwrap_err();
        assert!(err.contains("上限"), "unexpected: {err}");
    }

    #[test]
    fn patch_docx_real_word_structure_preserves_bookmarks_hyperlinks_and_attrs() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"><w:body>
<w:p w14:paraId="1A2B3C4D" w14:textId="77777777"><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="1" w:name="Intro"/><w:r><w:rPr><w:b/></w:rPr><w:t>旧文本</w:t></w:r><w:bookmarkEnd w:id="1"/><w:hyperlink r:id="rId4"><w:r><w:t>链接文字</w:t></w:r></w:hyperlink></w:p>
<w:sectPr><w:headerReference w:type="default" r:id="rId7"/></w:sectPr>
</w:body></w:document>"#;
        let orig = build_test_docx(xml, &[]);

        let (patched, count) = patch_docx_bytes(
            &orig,
            &[DocxOp::Replace {
                target: "旧文本".into(),
                replacement: "新文本".into(),
                replace_all: false,
            }],
        )
        .unwrap();
        assert_eq!(count, 1);

        let new_xml = String::from_utf8(read_zip_entry(&patched, "word/document.xml")).unwrap();
        assert!(new_xml.contains("新文本"));
        assert!(!new_xml.contains("旧文本"));
        assert!(new_xml.contains("w14:paraId=\"1A2B3C4D\""));
        assert!(new_xml.contains("w14:textId=\"77777777\""));
        assert!(new_xml.contains("<w:pStyle w:val=\"Heading1\"/>"));
        assert!(new_xml.contains("<w:bookmarkStart w:id=\"1\" w:name=\"Intro\"/>"));
        assert!(new_xml.contains("<w:bookmarkEnd w:id=\"1\"/>"));
        assert!(new_xml.contains("<w:hyperlink r:id=\"rId4\">"));
        assert!(new_xml.contains("<w:headerReference w:type=\"default\" r:id=\"rId7\"/>"));
        assert!(new_xml.contains("<w:b/>"));
        assert_eq!(new_xml.matches("<w:bookmarkStart").count(), 1);
        assert_eq!(new_xml.matches("<w:hyperlink").count(), 1);
        assert_eq!(new_xml.matches("<w:sectPr").count(), 1);
        assert_eq!(new_xml.matches("<w:headerReference").count(), 1);

        let text = extract_docx_bytes(&patched, true).unwrap();
        assert!(text.contains("新文本"));
        assert!(text.contains("链接文字"));
    }
}
