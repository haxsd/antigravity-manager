//! `am-bridge` 端到端集成测试：安全边界、工具层、OAuth 2.1 与 MCP 全链路。

use std::path::{Path, PathBuf};

use am_bridge::security::{resolve_workspace_path, validate_workspace_root};
use am_bridge::tools::{call_tool, ToolContext, ToolOutput};
use am_bridge::{ApiState, BridgeManager};
use am_core::config::BridgeConfig;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

// ---------------- 测试脚手架 ----------------

struct Fixture {
    _data: tempfile::TempDir,
    _parent: tempfile::TempDir,
    workspace: PathBuf,
    manager: BridgeManager,
}

fn sha256_raw(raw: &str) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(raw.as_bytes());
    h.finalize().to_vec()
}

fn b64url(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn write_sample_workspace(root: &Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("README.md"), "# 示例项目\n\nhello bridge\n").unwrap();
    std::fs::write(
        root.join("src/main.rs"),
        "fn main() { println!(\"hi\"); }\n",
    )
    .unwrap();
    std::fs::write(root.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(root.join(".env.example"), "SECRET=\n").unwrap();
    std::fs::write(root.join("docs/说明.md"), "中文文档内容\n").unwrap();
}

fn setup(profile: &str) -> Fixture {
    let data = tempfile::tempdir().unwrap();
    let parent = tempfile::tempdir().unwrap();
    // 目录名带 `&` 与中文，模拟真实用户路径
    let workspace = parent.path().join("haxsd&java");
    write_sample_workspace(&workspace);

    let manager = BridgeManager::with_base_dir(data.path().join("bridge-data")).unwrap();
    let cfg = BridgeConfig {
        enabled: true,
        port: 0,
        workspace_root: Some(workspace.to_string_lossy().into_owned()),
        security_profile: profile.to_string(),
        writes_paused: false,
        auto_start_with_app: false,
        auto_tunnel_funnel: false,
        public_url_override: None,
        health_watch_enabled: false,
        allowed_redirect_hosts: Vec::new(),
    };
    manager.set_config(cfg);

    Fixture {
        _data: data,
        _parent: parent,
        workspace,
        manager,
    }
}

fn ctx_of(manager: &BridgeManager) -> ToolContext {
    manager.tool_context().unwrap()
}

fn output_text(out: ToolOutput) -> String {
    match out {
        ToolOutput::Text(s) => s,
        ToolOutput::Blocks { content, .. } => content
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    if bytes.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
}

async fn body_text(resp: axum::response::Response) -> String {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn req(method: Method, uri: &str) -> axum::http::request::Builder {
    Request::builder().method(method).uri(uri)
}

// ---------------- 安全边界 ----------------

#[test]
fn workspace_root_rejects_only_os_roots() {
    // 普通含 dev / bin 字样的目录必须放行（历史 Bug 会误杀 <drive>:\dev\...）
    let parent = tempfile::tempdir().unwrap();
    let normal = parent.path().join("dev").join("bin");
    std::fs::create_dir_all(&normal).unwrap();
    assert!(validate_workspace_root(normal.to_string_lossy().as_ref()).is_ok());

    #[cfg(windows)]
    {
        assert!(validate_workspace_root("C:\\").is_err());
        if Path::new("C:\\Windows").is_dir() {
            assert!(validate_workspace_root("C:\\Windows").is_err());
        }
    }
    #[cfg(not(windows))]
    {
        assert!(validate_workspace_root("/").is_err());
        if Path::new("/etc").is_dir() {
            assert!(validate_workspace_root("/etc").is_err());
        }
    }
    #[cfg(target_os = "macos")]
    {
        for protected in [
            "/private",
            "/private/etc",
            "/private/var",
            "/private/var/db",
        ] {
            if Path::new(protected).is_dir() {
                assert!(
                    validate_workspace_root(protected).is_err(),
                    "macOS protected path must be rejected: {protected}"
                );
            }
        }
    }
}

#[test]
fn traversal_absolute_and_ads_are_rejected() {
    let fx = setup("standard");
    let root = validate_workspace_root(fx.workspace.to_string_lossy().as_ref()).unwrap();
    assert!(resolve_workspace_path(&root, "../outside.txt", false).is_err());
    assert!(resolve_workspace_path(&root, "src/../../x.txt", false).is_err());
    assert!(resolve_workspace_path(&root, "C:/Windows/win.ini", true).is_err());
    assert!(resolve_workspace_path(&root, "notes.txt:stream", true).is_err());
    // 子目录必须可解析（历史 Bug：被误判为「目录不能按文件读取」）
    assert!(resolve_workspace_path(&root, "src", false).is_ok());
    assert!(resolve_workspace_path(&root, "docs", false).is_ok());
}

#[test]
fn secrets_blocked_templates_allowed() {
    let fx = setup("standard");
    let root = validate_workspace_root(fx.workspace.to_string_lossy().as_ref()).unwrap();
    assert!(resolve_workspace_path(&root, ".env", false).is_err());
    assert!(resolve_workspace_path(&root, ".env.local", false).is_err());
    assert!(resolve_workspace_path(&root, ".env.example", false).is_ok());
    assert!(resolve_workspace_path(&root, "src/main.rs", false).is_ok());
}

// ---------------- 工具层 ----------------

#[tokio::test]
async fn subdirectory_listing_and_search_work() {
    let fx = setup("standard");
    let ctx = ctx_of(&fx.manager);

    let listed = output_text(
        call_tool(&ctx, "files_list", &json!({"path": "src"}))
            .await
            .expect("files_list(src) 应成功"),
    );
    assert!(listed.contains("main.rs"));

    let searched = output_text(
        call_tool(
            &ctx,
            "files_search",
            &json!({"pattern": "println", "path": "src"}),
        )
        .await
        .expect("files_search(src) 应成功"),
    );
    assert!(searched.contains("main.rs"));
    let searched_json: Value = serde_json::from_str(&searched).unwrap();
    assert_eq!(searched_json["mode"], "content");

    let root_list = output_text(call_tool(&ctx, "files_list", &json!({})).await.unwrap());
    assert!(!root_list.contains("\".env\""));
    assert!(root_list.contains(".env.example"));

    let cjk = output_text(
        call_tool(&ctx, "files_read", &json!({"path": "docs/说明.md"}))
            .await
            .unwrap(),
    );
    assert!(cjk.contains("中文文档内容"));
}

#[tokio::test]
async fn readonly_profile_and_paused_writes_are_enforced() {
    let fx = setup("readonly");
    let ctx = ctx_of(&fx.manager);
    let err = call_tool(
        &ctx,
        "files_write",
        &json!({"path": "new.txt", "content": "x"}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("files_write"), "实际错误: {err}");

    let fx = setup("standard");
    let mut cfg = fx.manager.config();
    cfg.writes_paused = true;
    fx.manager.set_config(cfg);
    let ctx = ctx_of(&fx.manager);
    let err = call_tool(
        &ctx,
        "files_write",
        &json!({"path": "new.txt", "content": "x"}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("暂停"), "实际错误: {err}");
    assert!(!fx.workspace.join("new.txt").exists());
}

#[tokio::test]
async fn patch_creates_restorable_checkpoint() {
    let fx = setup("standard");
    let ctx = ctx_of(&fx.manager);
    let out = output_text(
        call_tool(
            &ctx,
            "files_patch",
            &json!({
                "path": "README.md",
                "edits": [{"target": "hello bridge", "replacement": "hello antigravity"}]
            }),
        )
        .await
        .unwrap(),
    );
    let v: Value = serde_json::from_str(&out).unwrap();
    let cp_id = v["checkpoint_id"].as_str().unwrap().to_string();
    assert!(std::fs::read_to_string(fx.workspace.join("README.md"))
        .unwrap()
        .contains("hello antigravity"));

    let diff = output_text(
        call_tool(
            &ctx,
            "checkpoints_manage",
            &json!({"action": "diff", "id": cp_id}),
        )
        .await
        .unwrap(),
    );
    assert!(diff.contains("hello antigravity"));

    call_tool(
        &ctx,
        "checkpoints_manage",
        &json!({"action": "restore", "id": cp_id}),
    )
    .await
    .unwrap();
    assert!(std::fs::read_to_string(fx.workspace.join("README.md"))
        .unwrap()
        .contains("hello bridge"));
}

#[tokio::test]
async fn restore_refuses_to_overwrite_manual_edits_unless_forced() {
    let fx = setup("standard");
    let ctx = ctx_of(&fx.manager);
    let out = output_text(
        call_tool(
            &ctx,
            "files_write",
            &json!({"path": "README.md", "content": "ai version\n"}),
        )
        .await
        .unwrap(),
    );
    let cp_id = serde_json::from_str::<Value>(&out).unwrap()["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 用户在 AI 改完后又手动改了文件
    std::fs::write(fx.workspace.join("README.md"), "user version\n").unwrap();

    let err = call_tool(
        &ctx,
        "checkpoints_manage",
        &json!({"action": "restore", "id": cp_id}),
    )
    .await
    .unwrap_err();
    let v: Value = serde_json::from_str(&err).expect("冲突应返回结构化 JSON");
    assert_eq!(v["error"], "restore_conflict");
    assert_eq!(v["conflicts"][0]["path"], "README.md");
    assert_eq!(v["conflicts"][0]["reason"], "modified");
    assert_eq!(
        std::fs::read_to_string(fx.workspace.join("README.md")).unwrap(),
        "user version\n"
    );

    // 桌面端同样拦截，force 后覆盖
    assert!(fx.manager.restore_checkpoint(&cp_id, false).is_err());
    call_tool(
        &ctx,
        "checkpoints_manage",
        &json!({"action": "restore", "id": cp_id, "force": true}),
    )
    .await
    .unwrap();
    assert!(std::fs::read_to_string(fx.workspace.join("README.md"))
        .unwrap()
        .contains("hello bridge"));
}

#[tokio::test]
async fn failed_write_and_delete_leave_no_orphan_checkpoints() {
    let fx = setup("standard");
    let ctx = ctx_of(&fx.manager);
    let before = fx.manager.list_checkpoints(50).unwrap().len();

    // 目标是已存在目录 → files_write 写入失败，不得残留快照
    std::fs::create_dir_all(fx.workspace.join("as_dir")).unwrap();
    assert!(call_tool(
        &ctx,
        "files_write",
        &json!({"path": "as_dir", "content": "nope"}),
    )
    .await
    .is_err());

    // 目标不存在 → files_delete 失败，不得残留快照
    assert!(
        call_tool(&ctx, "files_delete", &json!({"path": "missing.txt"}))
            .await
            .is_err()
    );

    assert_eq!(
        fx.manager.list_checkpoints(50).unwrap().len(),
        before,
        "失败的写/删操作不应留下孤儿快照"
    );
}

#[tokio::test]
async fn shell_exec_gated_by_profile() {
    let standard = setup("standard");
    let ctx = ctx_of(&standard.manager);
    assert!(
        call_tool(&ctx, "shell_exec", &json!({"command": "echo hi"}))
            .await
            .is_err()
    );

    let power = setup("power");
    let ctx = ctx_of(&power.manager);
    let err = call_tool(
        &ctx,
        "shell_exec",
        &json!({"command": "Start-Sleep -Seconds 3"}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("纯等待"), "实际错误: {err}");

    let out = output_text(
        call_tool(&ctx, "shell_exec", &json!({"command": "echo am-bridge-ok"}))
            .await
            .unwrap(),
    );
    assert!(out.contains("am-bridge-ok"));
}

#[test]
fn profile_tool_counts_match_contract() {
    assert_eq!(setup("readonly").manager.tool_defs().len(), 8);
    assert_eq!(setup("standard").manager.tool_defs().len(), 13);
    assert_eq!(setup("power").manager.tool_defs().len(), 14);
}

#[tokio::test]
async fn docx_extraction_roundtrip() {
    use std::io::Write;
    let fx = setup("standard");
    let path = fx.workspace.join("report.docx");
    let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>Antigravity 写作</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
    {
        let file = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
        zw.start_file("word/document.xml", opts).unwrap();
        zw.write_all(xml.as_bytes()).unwrap();
        zw.finish().unwrap();
    }
    let ctx = ctx_of(&fx.manager);
    let out = output_text(
        call_tool(&ctx, "files_read_doc", &json!({"path": "report.docx"}))
            .await
            .unwrap(),
    );
    let v: Value = serde_json::from_str(&out).unwrap();
    let text = v["content"].as_str().unwrap();
    assert!(text.contains("Antigravity"));
    assert!(text.contains("CellA"));
    assert_eq!(v["kind"], "docx");
}

// ---------------- OAuth 2.1 + MCP 全链路 ----------------

async fn register_and_authorize(
    fx: &Fixture,
    label: &str,
    verifier: &str,
) -> (String, String, String) {
    let state = ApiState::new(fx.manager.clone());
    let redirect_uri = format!("https://oauth-redirect.googleusercontent.com/r/{label}");
    let challenge = b64url(&sha256_raw(verifier));

    let app = am_bridge::build_router(state.clone());
    let reg = app
        .oneshot(
            req(Method::POST, "/oauth/register")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"client_name": format!("Gemini {label}"), "redirect_uris": [redirect_uri]})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg.status(), StatusCode::CREATED);
    let client_id = body_json(reg).await["client_id"]
        .as_str()
        .unwrap()
        .to_string();

    let code = fx.manager.generate_pairing_code().unwrap();
    let app = am_bridge::build_router(state);
    let ok = app
        .oneshot(
            req(Method::POST, "/oauth/authorize")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "client_id={client_id}&redirect_uri={redirect_uri}&code_challenge={challenge}\
                     &code_challenge_method=S256&code={}&state=st",
                    code.code
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::SEE_OTHER);
    let loc = ok
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(loc.starts_with(redirect_uri.as_str()), "实际跳转: {loc}");
    assert!(loc.contains("state=st"));
    let auth_code = loc
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    (client_id, redirect_uri, auth_code)
}

async fn token_request(fx: &Fixture, body: String, json_body: bool) -> axum::response::Response {
    let app = am_bridge::build_router(ApiState::new(fx.manager.clone()));
    let builder = req(Method::POST, "/oauth/token");
    let builder = if json_body {
        builder.header("content-type", "application/json")
    } else {
        builder.header("content-type", "application/x-www-form-urlencoded")
    };
    app.oneshot(builder.body(Body::from(body)).unwrap())
        .await
        .unwrap()
}

async fn fresh_access_token(fx: &Fixture, label: &str) -> String {
    let verifier = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJK";
    let (client_id, redirect_uri, auth_code) = register_and_authorize(fx, label, verifier).await;
    let resp = token_request(
        fx,
        format!(
            "grant_type=authorization_code&code={auth_code}&code_verifier={verifier}\
             &client_id={client_id}&redirect_uri={redirect_uri}"
        ),
        false,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK, "token 端点失败");
    body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn oauth_metadata_and_pkce_flow() {
    let fx = setup("standard");
    let state = ApiState::new(fx.manager.clone());

    let app = am_bridge::build_router(state.clone());
    let meta = app
        .oneshot(
            req(Method::GET, "/.well-known/oauth-protected-resource/mcp")
                .header("host", "127.0.0.1:8787")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(meta.status(), StatusCode::OK);
    let meta_json = body_json(meta).await;
    assert!(meta_json["resource"].as_str().unwrap().ends_with("/mcp"));

    let app = am_bridge::build_router(state.clone());
    let asmeta = app
        .oneshot(
            req(Method::GET, "/.well-known/oauth-authorization-server")
                .header("host", "127.0.0.1:8787")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let as_json = body_json(asmeta).await;
    assert_eq!(as_json["code_challenge_methods_supported"][0], "S256");
    assert_eq!(as_json["grant_types_supported"][1], "refresh_token");

    // 未注册客户端 → 400
    let app = am_bridge::build_router(state.clone());
    let unknown = app
        .oneshot(
            req(
                Method::GET,
                "/oauth/authorize?client_id=nope&redirect_uri=https://x/cb",
            )
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);

    // 错误配对码 → 303 回跳 error=bad_code
    let verifier = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJK";
    let challenge = b64url(&sha256_raw(verifier));
    let redirect_uri = "https://oauth-redirect.googleusercontent.com/r/bad";
    let app = am_bridge::build_router(state.clone());
    let reg = app
        .oneshot(
            req(Method::POST, "/oauth/register")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"client_name":"Bad","redirect_uris":[redirect_uri]}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let client_id = body_json(reg).await["client_id"]
        .as_str()
        .unwrap()
        .to_string();

    let app = am_bridge::build_router(state.clone());
    let bad = app
        .oneshot(
            req(Method::POST, "/oauth/authorize")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "client_id={client_id}&redirect_uri={redirect_uri}&code_challenge={challenge}\
                     &code_challenge_method=S256&code=AAAA-AAAA&state=s1"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::SEE_OTHER);
    let loc = bad.headers().get("location").unwrap().to_str().unwrap();
    assert!(loc.contains("error=bad_code"), "实际跳转: {loc}");

    // 正确码 → 拿授权码 → 错 PKCE 被拒
    let (client_id, _redirect_uri, auth_code) = register_and_authorize(&fx, "pkce", verifier).await;
    let resp = token_request(
        &fx,
        format!(
            "grant_type=authorization_code&code={auth_code}&code_verifier=wrong-verifier\
             &client_id={client_id}"
        ),
        false,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(resp).await["error"], "invalid_grant");

    // 正确码 + 正确 PKCE（JSON body）→ token
    let (client_id, redirect_uri, auth_code) = register_and_authorize(&fx, "pkce2", verifier).await;
    let resp = token_request(
        &fx,
        json!({
            "grant_type": "authorization_code",
            "code": auth_code,
            "code_verifier": verifier,
            "client_id": client_id,
            "redirect_uri": redirect_uri,
        })
        .to_string(),
        true,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let tok = body_json(resp).await;
    assert_eq!(tok["token_type"], "Bearer");
    let refresh = tok["refresh_token"].as_str().unwrap().to_string();

    // refresh 轮换 → 旧 refresh 重放 → 整族吊销
    let resp = token_request(
        &fx,
        format!("grant_type=refresh_token&refresh_token={refresh}"),
        false,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let rotated = body_json(resp).await;
    let new_access = rotated["access_token"].as_str().unwrap().to_string();

    let resp = token_request(
        &fx,
        format!("grant_type=refresh_token&refresh_token={refresh}"),
        false,
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "旧 refresh 必须被拒绝"
    );
    assert!(
        fx.manager
            .store()
            .validate_access_token(&new_access)
            .unwrap()
            .is_none(),
        "重放后整族应被吊销"
    );
}

#[tokio::test]
async fn wrong_pkce_verifier_does_not_burn_auth_code() {
    let fx = setup("standard");
    let verifier = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJK";
    let (client_id, redirect_uri, auth_code) =
        register_and_authorize(&fx, "no-burn", verifier).await;

    // 1. 错误 verifier → 400，且不得烧掉授权码
    let resp = token_request(
        &fx,
        format!(
            "grant_type=authorization_code&code={auth_code}&code_verifier=totally-wrong\
             &client_id={client_id}&redirect_uri={redirect_uri}"
        ),
        false,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(resp).await["error"], "invalid_grant");

    // 2. 同一授权码 + 正确 verifier → 成功
    let resp = token_request(
        &fx,
        format!(
            "grant_type=authorization_code&code={auth_code}&code_verifier={verifier}\
             &client_id={client_id}&redirect_uri={redirect_uri}"
        ),
        false,
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "错误 verifier 不应消费授权码"
    );
    let tok = body_json(resp).await;
    assert_eq!(tok["token_type"], "Bearer");
    assert!(!tok["access_token"].as_str().unwrap().is_empty());

    // 3. 重放同一授权码 → 已被消费
    let resp = token_request(
        &fx,
        format!(
            "grant_type=authorization_code&code={auth_code}&code_verifier={verifier}\
             &client_id={client_id}&redirect_uri={redirect_uri}"
        ),
        false,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "授权码只能用一次");
}

#[tokio::test]
async fn oauth_register_validates_inputs_and_rate_limits() {
    let fx = setup("standard");
    let state = ApiState::new(fx.manager.clone());

    let register = |name: String, uris: Vec<String>| {
        let app = am_bridge::build_router(state.clone());
        async move {
            app.oneshot(
                req(Method::POST, "/oauth/register")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"client_name": name, "redirect_uris": uris}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap()
        }
    };

    // 超长 client_name → 400
    let resp = register("x".repeat(129), vec!["https://a/cb".to_string()]).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // 伪回环域名 → 400
    let resp = register(
        "evil".to_string(),
        vec!["http://localhost.evil.com/cb".to_string()],
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "localhost.evil.com 不是回环地址"
    );

    // 真实回环允许
    let resp = register(
        "local".to_string(),
        vec!["http://localhost:1455/cb".to_string()],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);

    // 不在白名单内的 https 域名 → 400
    let resp = register(
        "other".to_string(),
        vec!["https://mcp.partner.dev/cb".to_string()],
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "未放行的 https 域名应被拒"
    );

    // 在桥接配置里追加额外允许的域名后放行
    let mut cfg = fx.manager.config();
    cfg.allowed_redirect_hosts = vec!["mcp.partner.dev".to_string()];
    fx.manager.set_config(cfg);
    let resp = register(
        "other".to_string(),
        vec!["https://mcp.partner.dev/cb".to_string()],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED, "额外允许的域名应放行");

    // 连续注册达到阈值后触发 429
    let mut last = StatusCode::CREATED;
    for i in 0..20 {
        last = register(format!("c{i}"), vec![format!("https://a{i}/cb")])
            .await
            .status();
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS, "超过 20 次/分钟应限流");
}

#[tokio::test]
async fn oauth_authorize_rechecks_redirect_allowlist_for_existing_clients() {
    let fx = setup("standard");
    let redirect_uri = "https://mcp.partner.dev/cb";

    // 先在白名单内注册客户端（模拟旧版升级前已注册的客户端）
    let mut cfg = fx.manager.config();
    cfg.allowed_redirect_hosts = vec!["mcp.partner.dev".to_string()];
    fx.manager.set_config(cfg);

    let state = ApiState::new(fx.manager.clone());
    let reg = am_bridge::build_router(state.clone())
        .oneshot(
            req(Method::POST, "/oauth/register")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"client_name": "legacy", "redirect_uris": [redirect_uri]}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg.status(), StatusCode::CREATED);
    let client_id = body_json(reg).await["client_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 移除白名单域名
    let mut cfg = fx.manager.config();
    cfg.allowed_redirect_hosts = Vec::new();
    fx.manager.set_config(cfg);

    let verifier = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJK";
    let challenge = b64url(&sha256_raw(verifier));

    // GET /oauth/authorize 必须拒绝
    let get_resp = am_bridge::build_router(state.clone())
        .oneshot(
            req(
                Method::GET,
                &format!(
                    "/oauth/authorize?client_id={client_id}&redirect_uri={redirect_uri}\
                     &code_challenge={challenge}&code_challenge_method=S256"
                ),
            )
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::BAD_REQUEST);

    // POST /oauth/authorize 即便带合法配对码也必须拒绝，且不得创建 grant
    let pairing = fx.manager.generate_pairing_code().unwrap();
    let post_resp = am_bridge::build_router(state)
        .oneshot(
            req(Method::POST, "/oauth/authorize")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "client_id={client_id}&redirect_uri={redirect_uri}&code_challenge={challenge}\
                     &code_challenge_method=S256&code={}&state=st",
                    pairing.code
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_resp.status(), StatusCode::BAD_REQUEST);
    assert!(
        fx.manager.list_grants().unwrap().is_empty(),
        "被白名单拒绝的授权请求不得创建 grant"
    );
}

#[tokio::test]
async fn mcp_requires_bearer_and_serves_tools() {
    let fx = setup("standard");
    let state = ApiState::new(fx.manager.clone());

    // 无 Bearer → 401 + WWW-Authenticate
    let app = am_bridge::build_router(state.clone());
    let unauth = app
        .oneshot(
            req(Method::POST, "/mcp")
                .header("host", "127.0.0.1:8787")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    let challenge = unauth
        .headers()
        .get("www-authenticate")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(challenge.contains("resource_metadata="));

    let access = fresh_access_token(&fx, "mcp").await;

    // initialize
    let app = am_bridge::build_router(state.clone());
    let init = app
        .oneshot(
            req(Method::POST, "/mcp")
                .header("authorization", format!("Bearer {access}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                           "params":{"protocolVersion":"2025-06-18"}})
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(init.status(), StatusCode::OK);
    assert!(init.headers().get("mcp-session-id").is_some());
    let init_json = body_json(init).await;
    assert_eq!(init_json["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(
        init_json["result"]["serverInfo"]["name"],
        "antigravity-bridge"
    );

    // tools/list
    let app = am_bridge::build_router(state.clone());
    let list = app
        .oneshot(
            req(Method::POST, "/mcp")
                .header("authorization", format!("Bearer {access}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let list_json = body_json(list).await;
    let tools = list_json["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 13, "standard 档位应有 13 个工具");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"files_outline"));
    assert!(names.contains(&"files_read_doc"));
    assert!(names.contains(&"files_patch_docx"));
    assert!(!names.contains(&"shell_exec"));

    // tools/call → files_search
    let app = am_bridge::build_router(state.clone());
    let call = app
        .oneshot(
            req(Method::POST, "/mcp")
                .header("authorization", format!("Bearer {access}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
                           "params":{"name":"files_search","arguments":{"pattern":"hello","path":"."}}})
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(call.status(), StatusCode::OK);
    let call_json = body_json(call).await;
    assert_eq!(call_json["result"]["isError"], false);
    let text = call_json["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(text.contains("README.md"), "实际输出: {text}");

    // 审计日志已落库
    let audit = fx.manager.list_audit(10).unwrap();
    assert!(audit.iter().any(|a| a.tool_name == "files_search"));

    // 未知工具 → isError（而不是 HTTP 错误）
    let app = am_bridge::build_router(state.clone());
    let unk = app
        .oneshot(
            req(Method::POST, "/mcp")
                .header("authorization", format!("Bearer {access}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":4,"method":"tools/call",
                           "params":{"name":"nope","arguments":{}}})
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(unk).await["result"]["isError"], true);

    // 全部吊销后 token 立即失效
    assert!(fx.manager.revoke_all_grants().unwrap() >= 1);
    let app = am_bridge::build_router(state);
    let after = app
        .oneshot(
            req(Method::POST, "/mcp")
                .header("authorization", format!("Bearer {access}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":5,"method":"ping"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn pairing_code_is_single_use() {
    let fx = setup("standard");
    let rec = fx.manager.generate_pairing_code().unwrap();
    assert_eq!(rec.code.len(), 9);
    assert!(fx.manager.consume_pairing_code(&rec.code).unwrap());
    assert!(
        !fx.manager.consume_pairing_code(&rec.code).unwrap(),
        "配对码只能使用一次"
    );
}

#[tokio::test]
async fn empty_file_read_and_subdir_search_paths() {
    let fx = setup("standard");
    std::fs::create_dir_all(fx.workspace.join("sub")).unwrap();
    std::fs::write(fx.workspace.join("sub/file.txt"), "needle here\n").unwrap();
    std::fs::write(fx.workspace.join("empty.txt"), "").unwrap();
    let ctx = ctx_of(&fx.manager);

    let out = call_tool(&ctx, "files_read", &json!({"path": "empty.txt"}))
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&output_text(out)).unwrap();
    assert_eq!(v["total_lines"], 0);
    assert_eq!(v["content"], "");

    // 起始行超出范围也不应 panic
    let out = call_tool(
        &ctx,
        "files_read",
        &json!({"path": "sub/file.txt", "start_line": 999}),
    )
    .await
    .unwrap();
    let v: Value = serde_json::from_str(&output_text(out)).unwrap();
    assert_eq!(v["truncated"], false);

    // 子目录搜索返回相对工作区根的路径
    let out = call_tool(
        &ctx,
        "files_search",
        &json!({"pattern": "needle", "path": "sub"}),
    )
    .await
    .unwrap();
    let v: Value = serde_json::from_str(&output_text(out)).unwrap();
    let hits = v["hits"].as_array().unwrap();
    assert_eq!(hits[0]["path"], "sub/file.txt", "实际输出: {v}");
}

#[tokio::test]
async fn files_patch_batch_is_atomic_and_no_orphan_checkpoint() {
    let fx = setup("standard");
    std::fs::create_dir_all(fx.workspace.join("batch")).unwrap();
    std::fs::write(fx.workspace.join("batch/a.txt"), "A1\n").unwrap();
    std::fs::write(fx.workspace.join("batch/b.txt"), "B1\n").unwrap();
    let ctx = ctx_of(&fx.manager);
    let before = fx.manager.list_checkpoints(50).unwrap().len();

    // 第 2 个文件 target 不存在 → 整批失败，磁盘零改动、零快照
    let failed = call_tool(
        &ctx,
        "files_patch",
        &json!({"files": [
            {"path": "batch/a.txt", "edits": [{"target": "A1", "replacement": "A2"}]},
            {"path": "batch/b.txt", "edits": [{"target": "ZZZ", "replacement": "x"}]}
        ]}),
    )
    .await;
    assert!(failed.is_err(), "批量预检失败必须报错");
    assert_eq!(
        std::fs::read_to_string(fx.workspace.join("batch/a.txt")).unwrap(),
        "A1\n"
    );
    assert_eq!(
        std::fs::read_to_string(fx.workspace.join("batch/b.txt")).unwrap(),
        "B1\n"
    );
    assert_eq!(
        fx.manager.list_checkpoints(50).unwrap().len(),
        before,
        "预检失败不应产生残留快照"
    );

    // 全部合法 → 一次成功，两个快照
    let out = call_tool(
        &ctx,
        "files_patch",
        &json!({"files": [
            {"path": "batch/a.txt", "edits": [{"target": "A1", "replacement": "A2"}]},
            {"path": "batch/b.txt", "edits": [{"target": "B1", "replacement": "B2"}]}
        ]}),
    )
    .await
    .unwrap();
    let v: Value = serde_json::from_str(&output_text(out)).unwrap();
    assert_eq!(v["files_updated"], 2);
    assert_eq!(
        std::fs::read_to_string(fx.workspace.join("batch/a.txt")).unwrap(),
        "A2\n"
    );
    assert_eq!(
        std::fs::read_to_string(fx.workspace.join("batch/b.txt")).unwrap(),
        "B2\n"
    );
    assert_eq!(fx.manager.list_checkpoints(50).unwrap().len(), before + 2);
}

#[tokio::test]
async fn files_read_image_returns_native_image_block() {
    use base64::Engine;
    let fx = setup("standard");
    // 1x1 透明 PNG
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8AAAwAB/AF/4c1lAAAAAElFTkSuQmCC")
        .unwrap();
    std::fs::write(fx.workspace.join("dot.png"), &png).unwrap();
    let ctx = ctx_of(&fx.manager);

    let out = call_tool(&ctx, "files_read_image", &json!({"path": "dot.png"}))
        .await
        .unwrap();
    match out {
        ToolOutput::Blocks { content, .. } => {
            assert_eq!(content.len(), 2);
            assert_eq!(content[1]["type"], "image");
            assert_eq!(content[1]["mimeType"], "image/png");
            assert_eq!(
                content[1]["data"].as_str().unwrap(),
                base64::engine::general_purpose::STANDARD.encode(&png)
            );
        }
        ToolOutput::Text(_) => panic!("应返回原生图片内容块"),
    }

    // 不支持的图片后缀给出明确错误
    std::fs::write(fx.workspace.join("x.bmp"), b"BM").unwrap();
    assert!(
        call_tool(&ctx, "files_read_image", &json!({"path": "x.bmp"}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn public_url_override_takes_precedence_over_cached_tunnel() {
    let fx = setup("standard");
    let mut cfg = fx.manager.config();
    cfg.public_url_override = Some("https://override.test".into());
    fx.manager.set_config(cfg);
    fx.manager
        .set_cached_public_base(Some("https://auto.ts.net".into()));

    let app = am_bridge::build_router(ApiState::new(fx.manager.clone()));
    let resp = app
        .oneshot(
            req(Method::GET, "/.well-known/oauth-protected-resource")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let v = body_json(resp).await;
    assert_eq!(v["resource"], "https://override.test/mcp");
    assert_eq!(
        fx.manager.status().public_base_url.as_deref(),
        Some("https://override.test")
    );
}

#[tokio::test]
async fn quick_tunnel_trycloudflare_url_works_with_oauth_and_pairing() {
    let fx = setup("standard");
    let quick_base = "https://demo-quick-123.trycloudflare.com";
    fx.manager.set_cached_public_base(Some(quick_base.into()));

    let status = fx.manager.status();
    assert_eq!(status.public_base_url.as_deref(), Some(quick_base));
    assert_eq!(
        status.mcp_endpoint.as_deref(),
        Some("https://demo-quick-123.trycloudflare.com/mcp")
    );

    let app = am_bridge::build_router(ApiState::new(fx.manager.clone()));
    let pr = app
        .oneshot(
            req(Method::GET, "/.well-known/oauth-protected-resource")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pr.status(), StatusCode::OK);
    let pr_json = body_json(pr).await;
    assert_eq!(
        pr_json["resource"],
        "https://demo-quick-123.trycloudflare.com/mcp"
    );
    assert_eq!(pr_json["authorization_servers"][0], quick_base);

    let app = am_bridge::build_router(ApiState::new(fx.manager.clone()));
    let asmeta = app
        .oneshot(
            req(Method::GET, "/.well-known/oauth-authorization-server")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(asmeta.status(), StatusCode::OK);
    let as_json = body_json(asmeta).await;
    assert_eq!(as_json["issuer"], quick_base);

    // 完整走一遍 DCR + 一次性配对码 + PKCE 换 token，确认鉴权链路完全不变
    let access = fresh_access_token(&fx, "trycloud-quick").await;
    let app = am_bridge::build_router(ApiState::new(fx.manager.clone()));
    let init = app
        .oneshot(
            req(Method::POST, "/mcp")
                .header("authorization", format!("Bearer {access}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                           "params":{"protocolVersion":"2025-06-18"}})
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(init.status(), StatusCode::OK);
    let init_json = body_json(init).await;
    assert_eq!(
        init_json["result"]["serverInfo"]["name"],
        "antigravity-bridge"
    );
}

#[tokio::test]
async fn health_endpoint_is_public() {
    let fx = setup("standard");
    let app = am_bridge::build_router(ApiState::new(fx.manager.clone()));
    let resp = app
        .oneshot(req(Method::GET, "/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp).await;
    assert_eq!(json["ok"], true);
    assert_eq!(json["service"], "antigravity-bridge");
    let _ = body_text;
}

#[tokio::test]
async fn files_patch_docx_preserves_assets_and_supports_diff_and_rollback() {
    use std::io::{Read, Write};
    let fx = setup("standard");
    let docx_path = fx.workspace.join("proposal.docx");
    let orig_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>第一章 </w:t></w:r><w:proofErr w:type="spellStart"/><w:r><w:t>研究意义</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>进度：未开始</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
    let styles = b"<w:styles>keep-all-styles</w:styles>";
    let media = [1u8, 2, 3, 4, 5, 6];
    let orig_bytes = {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
            zw.start_file("word/document.xml", opts).unwrap();
            zw.write_all(orig_xml.as_bytes()).unwrap();
            zw.start_file("word/styles.xml", opts).unwrap();
            zw.write_all(styles).unwrap();
            zw.start_file("word/media/pic.bin", opts).unwrap();
            zw.write_all(&media).unwrap();
            zw.finish().unwrap();
        }
        buf.into_inner()
    };
    std::fs::write(&docx_path, &orig_bytes).unwrap();

    // 1. 只读档位与暂停写入均拒绝
    let ro_fx = setup("readonly");
    let ro_ctx = ctx_of(&ro_fx.manager);
    assert!(call_tool(
        &ro_ctx,
        "files_patch_docx",
        &json!({"path": "proposal.docx", "edits": [{"target": "x", "replacement": "y"}]})
    )
    .await
    .is_err());

    let mut paused_cfg = fx.manager.config();
    paused_cfg.writes_paused = true;
    fx.manager.set_config(paused_cfg);
    assert!(call_tool(
        &ctx_of(&fx.manager),
        "files_patch_docx",
        &json!({"path": "proposal.docx", "edits": [{"target": "研究意义", "replacement": "y"}]})
    )
    .await
    .is_err());

    let mut normal_cfg = fx.manager.config();
    normal_cfg.writes_paused = false;
    fx.manager.set_config(normal_cfg);
    let ctx = ctx_of(&fx.manager);

    // 2. 匹配失败不留快照
    assert!(call_tool(
        &ctx,
        "files_patch_docx",
        &json!({"path": "proposal.docx", "edits": [{"target": "不存在这段话", "replacement": "y"}]})
    )
    .await
    .is_err());
    assert!(fx.manager.list_checkpoints(10).unwrap().is_empty());

    // 3. 跨 run + 表格替换 + insert_after
    let res = output_text(
        call_tool(
            &ctx,
            "files_patch_docx",
            &json!({
                "path": "proposal.docx",
                "edits": [
                    {"op": "replace", "target": "第一章 研究意义", "replacement": "第一章 选题背景与意义"},
                    {"op": "replace", "target": "进度：未开始", "replacement": "进度：已完成"},
                    {"op": "insert_after", "target": "第一章 选题背景与意义", "text": "本节补充国内外研究现状。"}
                ]
            }),
        )
        .await
        .unwrap(),
    );
    let rv: Value = serde_json::from_str(&res).unwrap();
    let cp_id = rv["checkpoint_id"].as_str().unwrap().to_string();

    // 验证内容、资源无损
    let read_back = output_text(
        call_tool(&ctx, "files_read_doc", &json!({"path": "proposal.docx"}))
            .await
            .unwrap(),
    );
    assert!(read_back.contains("第一章 选题背景与意义"));
    assert!(read_back.contains("本节补充国内外研究现状。"));
    assert!(read_back.contains("进度：已完成"));

    let new_bytes = std::fs::read(&docx_path).unwrap();
    let mut ar = zip::ZipArchive::new(std::io::Cursor::new(&new_bytes)).unwrap();
    let mut got_styles = Vec::new();
    ar.by_name("word/styles.xml")
        .unwrap()
        .read_to_end(&mut got_styles)
        .unwrap();
    assert_eq!(got_styles, styles);
    let mut got_media = Vec::new();
    ar.by_name("word/media/pic.bin")
        .unwrap()
        .read_to_end(&mut got_media)
        .unwrap();
    assert_eq!(got_media, media);

    // 4. 可读文本 Diff
    let diff = fx.manager.checkpoint_diff(&cp_id).unwrap();
    assert!(!diff.diff.contains("[binary]"));
    assert!(diff.diff.contains("-第一章 研究意义"));
    assert!(diff.diff.contains("+第一章 选题背景与意义"));

    // 5. 一键回滚完全还原原字节
    fx.manager.restore_checkpoint(&cp_id, false).unwrap();
    assert_eq!(std::fs::read(&docx_path).unwrap(), orig_bytes);
}

#[tokio::test]
async fn switching_workspace_isolates_checkpoints() {
    let fx = setup("standard");
    let ctx = ctx_of(&fx.manager);
    let ws1_file = fx.workspace.join("note.txt");
    std::fs::write(&ws1_file, "before ws1\n").unwrap();

    let res = output_text(
        call_tool(
            &ctx,
            "files_patch",
            &json!({
                "path": "note.txt",
                "edits": [{"target": "before", "replacement": "after"}]
            }),
        )
        .await
        .unwrap(),
    );
    let cp_id = serde_json::from_str::<Value>(&res).unwrap()["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(fx.manager.list_checkpoints(50).unwrap().len(), 1);

    // 切换到另一个工作区目录
    let ws2 = fx._parent.path().join("workspace-2");
    std::fs::create_dir_all(&ws2).unwrap();
    std::fs::write(ws2.join("note.txt"), "ws2 original\n").unwrap();
    let mut cfg = fx.manager.config();
    cfg.workspace_root = Some(ws2.to_string_lossy().into_owned());
    fx.manager.set_config(cfg);

    // 切工作区后：旧快照既不可列举，也不可 diff 或 restore
    assert!(fx.manager.list_checkpoints(50).unwrap().is_empty());
    assert!(fx.manager.checkpoint_diff(&cp_id).is_err());
    assert!(fx.manager.restore_checkpoint(&cp_id, false).is_err());

    // MCP 侧 checkpoints_manage 同样隔离
    let ctx2 = ctx_of(&fx.manager);
    assert!(call_tool(
        &ctx2,
        "checkpoints_manage",
        &json!({"action": "diff", "id": cp_id})
    )
    .await
    .is_err());
    assert!(call_tool(
        &ctx2,
        "checkpoints_manage",
        &json!({"action": "restore", "id": cp_id})
    )
    .await
    .is_err());

    // 原工作区与新工作区文件均未被篡改
    assert_eq!(std::fs::read_to_string(&ws1_file).unwrap(), "after ws1\n");
    assert_eq!(
        std::fs::read_to_string(ws2.join("note.txt")).unwrap(),
        "ws2 original\n"
    );
}

#[tokio::test]
async fn files_read_doc_pagination_offset_not_shifted_by_redaction() {
    use std::io::Write;
    let fx = setup("readonly");
    let ctx = ctx_of(&fx.manager);

    // 构造长度 > 500 字符的文档，前 500 字符内含 39 字符的 Google API Key（脱敏后变短为 [REDACTED]）
    let secret = "AIzaSyABCDEFGHIJKLMNOPQRSTUV1234567890X";
    let prefix = "A".repeat(100);
    let mid = "B".repeat(500 - 100 - secret.len());
    let second_page = "C".repeat(300);
    let expected_page2_start = "CCCCCCCCCC";
    let body_text = format!("{prefix}{secret}{mid}{second_page}");
    assert_eq!(body_text.chars().count(), 800);

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>{body_text}</w:t></w:r></w:p>
</w:body></w:document>"#
    );
    let docx_bytes = {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
            zw.start_file("word/document.xml", opts).unwrap();
            zw.write_all(xml.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        buf.into_inner()
    };
    std::fs::write(fx.workspace.join("paged.docx"), docx_bytes).unwrap();

    let page1_raw = output_text(
        call_tool(
            &ctx,
            "files_read_doc",
            &json!({"path": "paged.docx", "max_chars": 500, "offset_chars": 0}),
        )
        .await
        .unwrap(),
    );
    let page1: Value = serde_json::from_str(&page1_raw).unwrap();
    assert_eq!(page1["truncated"], json!(true));
    assert_eq!(page1["next_offset_chars"], json!(500));
    let content1 = page1["content"].as_str().unwrap();
    assert!(!content1.contains(secret));
    assert!(content1.contains("[REDACTED]"));

    let page2_raw = output_text(
        call_tool(
            &ctx,
            "files_read_doc",
            &json!({"path": "paged.docx", "max_chars": 500, "offset_chars": 500}),
        )
        .await
        .unwrap(),
    );
    let page2: Value = serde_json::from_str(&page2_raw).unwrap();
    let content2 = page2["content"].as_str().unwrap();
    assert!(
        content2.starts_with(expected_page2_start),
        "第 2 页不应重复第 1 页尾部 B 字符，实际开头: {:?}",
        &content2[..content2.len().min(30)]
    );
    assert!(!content2.contains('B'), "第 2 页出现了跨页重复字符 B");
}

// ---------------- Token/额度相关：读切片、批量读、大纲、glob、搜索去重 ----------------

#[tokio::test]
async fn files_read_clamps_lines_caps_chars_and_supports_batch() {
    let fx = setup("standard");
    let long: String = (1..=900).map(|i| format!("line-{i}\n")).collect::<String>();
    std::fs::write(fx.workspace.join("long.txt"), &long).unwrap();
    let ctx = ctx_of(&fx.manager);

    // end_line 超过硬上限 → clamp 到 800 行，并给出续读游标
    let raw = output_text(
        call_tool(
            &ctx,
            "files_read",
            &json!({"path": "long.txt", "end_line": 9999}),
        )
        .await
        .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["total_lines"], 900);
    assert_eq!(v["end_line"], 800);
    assert_eq!(v["truncated"], true);
    assert_eq!(v["next_start_line"], 801);
    let content = v["content"].as_str().unwrap();
    assert!(
        content.starts_with("1: line-1\n"),
        "实际开头: {:?}",
        &content[..content.len().min(20)]
    );
    assert!(!content.contains('\t'), "行号前缀不应包含制表符");

    let raw = output_text(
        call_tool(
            &ctx,
            "files_read",
            &json!({"path": "long.txt", "start_line": 850, "end_line": 9999}),
        )
        .await
        .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["end_line"], 900);
    assert_eq!(v["truncated"], false);
    assert!(v.get("next_start_line").is_none());

    // 字符预算截断
    std::fs::write(fx.workspace.join("dense.txt"), "x".repeat(4000) + "\n").unwrap();
    let raw = output_text(
        call_tool(
            &ctx,
            "files_read",
            &json!({"path": "dense.txt", "max_chars": 500}),
        )
        .await
        .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["truncated"], true);
    assert!(v["content"].as_str().unwrap().chars().count() <= 520);

    // 批量读：多文件一次往返，敏感文件逐项隔离
    let raw = output_text(
        call_tool(
            &ctx,
            "files_read",
            &json!({"files": [
                {"path": "README.md"},
                {"path": ".env"},
                {"path": "docs/说明.md"}
            ]}),
        )
        .await
        .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["count"], 3);
    let files = v["files"].as_array().unwrap();
    assert_eq!(files[0]["ok"], true);
    assert!(files[0]["content"]
        .as_str()
        .unwrap()
        .contains("hello bridge"));
    assert_eq!(files[1]["ok"], false, "敏感文件必须被逐项拒绝");
    assert_eq!(files[2]["ok"], true);
    assert!(files[2]["content"]
        .as_str()
        .unwrap()
        .contains("中文文档内容"));

    let err = call_tool(
        &ctx,
        "files_read",
        &json!({"files": (0..9).map(|_| json!({"path": "README.md"})).collect::<Vec<_>>()}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("最多"), "实际错误: {err}");
}

#[tokio::test]
async fn files_outline_extracts_structure_and_blocks_sensitive_paths() {
    let fx = setup("standard");
    let ctx = ctx_of(&fx.manager);

    let raw = output_text(
        call_tool(&ctx, "files_outline", &json!({"path": "README.md"}))
            .await
            .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    let outline = v["outline"].as_array().unwrap();
    assert!(outline
        .iter()
        .any(|l| l.as_str().unwrap_or("").starts_with("L1: # 示例项目")));

    let raw = output_text(
        call_tool(&ctx, "files_outline", &json!({"path": "src/main.rs"}))
            .await
            .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert!(v["outline"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l.as_str().unwrap_or("").starts_with("L1: fn main")));

    // 批量：逐项错误隔离
    let raw = output_text(
        call_tool(
            &ctx,
            "files_outline",
            &json!({"paths": ["README.md", ".env"]}),
        )
        .await
        .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    let files = v["files"].as_array().unwrap();
    assert_eq!(files[0]["ok"], true);
    assert_eq!(files[1]["ok"], false);

    // 单文件：敏感路径与越界路径直接报错
    assert!(call_tool(&ctx, "files_outline", &json!({"path": ".env"}))
        .await
        .is_err());
    assert!(
        call_tool(&ctx, "files_outline", &json!({"path": "../outside.txt"}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn files_glob_supports_braces_and_skips_sensitive() {
    let fx = setup("standard");
    let ctx = ctx_of(&fx.manager);
    let raw = output_text(
        call_tool(&ctx, "files_glob", &json!({"pattern": "**/*.{md,rs}"}))
            .await
            .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    let files: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f.as_str())
        .collect();
    assert!(files.contains(&"README.md"), "实际: {files:?}");
    assert!(files.contains(&"docs/说明.md"), "实际: {files:?}");
    assert!(files.contains(&"src/main.rs"), "实际: {files:?}");
    assert!(!files.iter().any(|f| f.ends_with(".env.example")));
    assert!(!files.contains(&".env"));
}

#[tokio::test]
async fn files_search_deduplicates_fields_and_truncates_long_lines() {
    let fx = setup("standard");
    let long_line = format!("needle {}\n", "z".repeat(600));
    std::fs::write(
        fx.workspace.join("long_line.txt"),
        format!("{long_line}tail\n"),
    )
    .unwrap();
    let ctx = ctx_of(&fx.manager);

    let raw = output_text(
        call_tool(
            &ctx,
            "files_search",
            &json!({"pattern": "needle", "glob": "*.txt", "context_lines": 0}),
        )
        .await
        .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    let hits = v["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    let text = hits[0]["text"].as_str().unwrap();
    assert!(
        hits[0].get("context").is_none(),
        "零上下文时不应重复输出 context"
    );
    assert!(
        text.chars().count() <= 310,
        "单行未截断: {}",
        text.chars().count()
    );
    assert!(text.ends_with("..."));

    let raw = output_text(
        call_tool(
            &ctx,
            "files_search",
            &json!({"pattern": "needle", "glob": "*.txt", "context_lines": 1}),
        )
        .await
        .unwrap(),
    );
    let v: Value = serde_json::from_str(&raw).unwrap();
    let hits = v["hits"].as_array().unwrap();
    assert!(hits[0].get("text").is_none(), "有上下文时不应重复输出 text");
    let ctx_text = hits[0]["context"].as_str().unwrap();
    assert!(ctx_text.contains("2: tail"));
    assert!(ctx_text.chars().count() <= 700);
}
