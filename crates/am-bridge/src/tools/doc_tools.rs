//! 文档解析工具：原生提取 `.docx` 与文本型 `.pdf` 内容。

use std::io::Read;

use serde_json::{json, Value};

use super::{bool_arg, ok, ok_blocks, str_arg, tool_schema, u64_arg, ToolContext, ToolOutput};
use crate::security::{redact_secrets, resolve_workspace_path};

const DEFAULT_MAX_CHARS: usize = 12_000;
const MAX_DOC_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 4 * 1024 * 1024;

pub fn def_files_read_doc() -> Value {
    tool_schema(
        "files_read_doc",
        "读取 Word / PDF 文档",
        "原生解析 .docx 与文本型 .pdf 并返回正文（不是二进制乱码）。可分段读取以适配上下文长度。",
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
    let slice: String = body
        .text
        .chars()
        .skip(offset_chars)
        .take(max_chars)
        .collect();
    let slice = redact_secrets(&slice);
    let next_offset = offset_chars + slice.chars().count();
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

fn extract_docx(path: &std::path::Path, include_tables: bool) -> Result<DocExtract, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("打开失败: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("不是合法的 .docx（zip）: {e}"))?;
    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .map_err(|_| "缺少 word/document.xml，可能不是 Word 文档".to_string())?
        .read_to_string(&mut xml)
        .map_err(|e| e.to_string())?;
    let text = docx_xml_to_text(&xml, include_tables)?;
    Ok(DocExtract {
        kind: "docx",
        text,
        pages: None,
    })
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
                // quick-xml 0.42 会把 `&amp;` 等实体拆成独立的 GeneralRef 事件
                if let Ok(Some(ch)) = r.resolve_char_ref() {
                    out.push(ch);
                } else {
                    match r.as_ref() {
                        "amp" => out.push('&'),
                        "lt" => out.push('<'),
                        "gt" => out.push('>'),
                        "quot" => out.push('"'),
                        "apos" => out.push('\''),
                        other => {
                            out.push('&');
                            out.push_str(other);
                            out.push(';');
                        }
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::*;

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
        // 现场构造一个最小 .docx（zip + document.xml）
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.docx");
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
            zw.start_file("word/document.xml", opts).unwrap();
            zw.write_all(
                br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Antigravity</w:t></w:r></w:p></w:body></w:document>"#,
            )
            .unwrap();
            zw.finish().unwrap();
        }
        let extracted = extract_docx(&path, true).unwrap();
        assert_eq!(extracted.kind, "docx");
        assert!(extracted.text.contains("Antigravity"));
    }
}
