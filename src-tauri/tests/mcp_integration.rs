//! In-process client -> real axum/rmcp stack against a temp workspace.

use base64::Engine as _;
use rmcp::{
    model::{CallToolRequestParams, GetPromptRequestParams},
    transport::StreamableHttpClientTransport,
    ClientLifecycleMode, ClientServiceExt, ServiceExt,
};
use std::{io::Cursor, sync::Arc};

use local_workspace_mcp_manager::{
    browser::{http::UpstreamToolResponse, lightpanda::BrowserNativeCaller},
    mcp_diagnostics::McpDiagnostics,
    screen_capture::{
        CaptureGeometry, CaptureTarget, CaptureTargetKind, CapturedImage, ScreenCaptureProvider,
    },
};

type Core = Arc<lc_core::CoreServices>;

#[derive(Debug, Default)]
struct FakeCaptureProvider;

fn fake_display_target() -> CaptureTarget {
    CaptureTarget {
        id: "display:1".into(),
        kind: CaptureTargetKind::Display,
        name: "Display 1".into(),
        application: None,
        geometry: CaptureGeometry {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        },
        scale_factor: 1.0,
        primary: true,
    }
}

fn fake_window_target() -> CaptureTarget {
    CaptureTarget {
        id: "window:7".into(),
        kind: CaptureTargetKind::Window,
        name: "Editor".into(),
        application: Some("TestApp".into()),
        geometry: CaptureGeometry {
            x: 40,
            y: 50,
            width: 800,
            height: 600,
        },
        scale_factor: 1.0,
        primary: false,
    }
}

fn fake_png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(2, 1, image::Rgba([1, 2, 3, 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

fn fake_large_png() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(1600, 900, |x, y| {
        let pixel = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519);
        let pixel = pixel.rotate_left(x % 31);
        image::Rgba([pixel as u8, (pixel >> 8) as u8, (pixel >> 16) as u8, 255])
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

impl ScreenCaptureProvider for FakeCaptureProvider {
    fn list_targets(&self) -> Result<Vec<CaptureTarget>, lc_core::error::CoreError> {
        Ok(vec![fake_display_target(), fake_window_target()])
    }

    fn capture(
        &self,
        target_id: &str,
        _max_edge: Option<u32>,
    ) -> Result<CapturedImage, lc_core::error::CoreError> {
        let target = match target_id {
            "display:1" => fake_display_target(),
            "window:7" => fake_window_target(),
            _ => {
                return Err(lc_core::error::CoreError::new(
                    lc_core::error::ErrorCode::CaptureTargetNotFound,
                    "missing capture target",
                ))
            }
        };
        let (png_bytes, width, height) = if target_id == "display:1" {
            (fake_large_png(), 1600, 900)
        } else {
            (fake_png(), 2, 1)
        };
        Ok(CapturedImage {
            png_bytes,
            target,
            original_width: width,
            original_height: height,
            returned_width: width,
            returned_height: height,
        })
    }
}

#[derive(Debug, Default)]
struct StubNativeBrowser;

#[async_trait::async_trait]
impl BrowserNativeCaller for StubNativeBrowser {
    async fn call_native(
        &self,
        _tool: &'static str,
        _arguments: serde_json::Map<String, serde_json::Value>,
        _session_id: Option<&str>,
    ) -> Result<UpstreamToolResponse, lc_core::error::CoreError> {
        Ok(UpstreamToolResponse::Result(
            rmcp::model::CallToolResult::success(vec![rmcp::model::ContentBlock::text("ok")]),
        ))
    }
}

/// Internal transport used only by this in-process MCP server test suite.
/// Production clients never connect to this URL directly: Tailscale Funnel
/// terminates public HTTPS and reverse-proxies the protected capability path
/// to the same loopback `/mcp` service.
fn local_test_mcp_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/mcp")
}

async fn spawn_server() -> (u16, Core, tempfile::TempDir, String) {
    spawn_server_with_settings(local_workspace_mcp_manager::settings::AppSettings::default()).await
}

async fn spawn_server_with_settings(
    settings: local_workspace_mcp_manager::settings::AppSettings,
) -> (u16, Core, tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let db = lc_core::db::Database::open(&dir.path().join("t.db")).unwrap();
    std::fs::create_dir_all(dir.path().join("ws")).unwrap();
    std::fs::write(dir.path().join("ws/hello.txt"), "hello world\n").unwrap();
    let ws = lc_core::workspace_repo::insert_workspace(
        &db,
        "W",
        &dir.path().join("ws").to_string_lossy(),
    )
    .unwrap();
    // Workspaces are created read-only; the roundtrip test needs write access.
    lc_core::workspace_repo::update_capabilities(&db, &ws.id, true, true).unwrap();
    let core = Arc::new(lc_core::CoreServices {
        db,
        pause: Default::default(),
        sensitive: lc_core::sensitive::SensitiveMatcher::new(),
        unrestricted: Default::default(),
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let core_for_server = core.clone();
    local_workspace_mcp_manager::settings::save_app_settings(dir.path(), &settings).unwrap();
    let agent_policy =
        Arc::new(local_workspace_mcp_manager::settings::AgentPolicyState::from_settings(&settings));
    let agent_policy_for_server = agent_policy.clone();
    let agent_settings = Arc::new(
        local_workspace_mcp_manager::settings::AgentSettingsController::new(
            dir.path().to_path_buf(),
            agent_policy.clone(),
        ),
    );
    let agent_settings_for_server = agent_settings.clone();
    let browser_for_server: Arc<dyn BrowserNativeCaller> = Arc::new(StubNativeBrowser);
    let capture_provider: Arc<dyn ScreenCaptureProvider> = Arc::new(FakeCaptureProvider);
    let capture_provider_for_server = capture_provider.clone();
    let service = rmcp::transport::streamable_http_server::StreamableHttpService::new(
        move || {
            Ok(local_workspace_mcp_manager::server::WorkspaceServer::new(
                core_for_server.clone(),
                agent_policy_for_server.clone(),
                agent_settings_for_server.clone(),
                browser_for_server.clone(),
                capture_provider_for_server.clone(),
            ))
        },
        std::sync::Arc::new(
            rmcp::transport::streamable_http_server::session::never::NeverSessionManager::default(),
        ),
        local_workspace_mcp_manager::server::streamable_http_config(),
    );
    let app = local_workspace_mcp_manager::server::mcp_router(
        service,
        Arc::new(local_workspace_mcp_manager::mcp_diagnostics::McpDiagnostics::new()),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (port, core, dir, ws.id)
}

async fn spawn_server_with_mcp_diagnostics(
) -> (u16, Core, tempfile::TempDir, String, Arc<McpDiagnostics>) {
    let dir = tempfile::tempdir().unwrap();
    let db = lc_core::db::Database::open(&dir.path().join("t.db")).unwrap();
    std::fs::create_dir_all(dir.path().join("ws")).unwrap();
    std::fs::write(dir.path().join("ws/hello.txt"), "hello world\n").unwrap();
    let ws = lc_core::workspace_repo::insert_workspace(
        &db,
        "W",
        &dir.path().join("ws").to_string_lossy(),
    )
    .unwrap();
    lc_core::workspace_repo::update_capabilities(&db, &ws.id, true, true).unwrap();
    let core = Arc::new(lc_core::CoreServices {
        db,
        pause: Default::default(),
        sensitive: lc_core::sensitive::SensitiveMatcher::new(),
        unrestricted: Default::default(),
    });

    let settings = local_workspace_mcp_manager::settings::AppSettings::default();
    local_workspace_mcp_manager::settings::save_app_settings(dir.path(), &settings).unwrap();
    let agent_policy =
        Arc::new(local_workspace_mcp_manager::settings::AgentPolicyState::from_settings(&settings));
    let agent_settings = Arc::new(
        local_workspace_mcp_manager::settings::AgentSettingsController::new(
            dir.path().to_path_buf(),
            agent_policy.clone(),
        ),
    );
    let browser: Arc<dyn BrowserNativeCaller> = Arc::new(StubNativeBrowser);
    let capture_provider: Arc<dyn ScreenCaptureProvider> = Arc::new(FakeCaptureProvider);
    let diagnostics = Arc::new(McpDiagnostics::new());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let service = rmcp::transport::streamable_http_server::StreamableHttpService::new(
        {
            let core = core.clone();
            let agent_policy = agent_policy.clone();
            let agent_settings = agent_settings.clone();
            let browser = browser.clone();
            let capture_provider = capture_provider.clone();
            let diagnostics = diagnostics.clone();
            move || {
                Ok(
                    local_workspace_mcp_manager::server::WorkspaceServer::new_with_diagnostics(
                        core.clone(),
                        agent_policy.clone(),
                        agent_settings.clone(),
                        browser.clone(),
                        capture_provider.clone(),
                        diagnostics.clone(),
                    ),
                )
            }
        },
        std::sync::Arc::new(
            rmcp::transport::streamable_http_server::session::never::NeverSessionManager::default(),
        ),
        local_workspace_mcp_manager::server::streamable_http_config(),
    );
    let app = local_workspace_mcp_manager::server::mcp_router(service, diagnostics.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (port, core, dir, ws.id, diagnostics)
}

/// Extract the first JSON object/array embedded in a serialized response
/// (content may be wrapped in SSE frames in some versions).
fn extract_json(text: &str) -> serde_json::Value {
    let s = text.trim();
    let start = s.find(['{', '[']).unwrap();
    let end = s.rfind(['}', ']']).unwrap();
    serde_json::from_str(&s[start..=end]).unwrap()
}

/// Asserts exactly one audit row exists for `op` with the expected decision
/// and error_code, carrying the workspace id.
fn assert_audit_row(
    core: &lc_core::CoreServices,
    op: &str,
    ws_id: &str,
    expected_decision: &str,
    expected_error_code: Option<&str>,
) {
    let rows = lc_core::audit::list_recent(&core.db, 100).unwrap();
    let matching: Vec<_> = rows.iter().filter(|r| r.op == op).collect();
    assert_eq!(
        matching.len(),
        1,
        "expected exactly one '{op}' row, got {matching:?}"
    );
    let row = matching[0];
    assert_eq!(row.decision, expected_decision);
    assert_eq!(row.error_code.as_deref(), expected_error_code);
    assert_eq!(row.workspace_id.as_deref(), Some(ws_id));
    assert_eq!(row.source, "mcp");
}

#[tokio::test]
async fn full_read_write_roundtrip_over_mcp() {
    let (port, core, dir, ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    // list_directory sees the seeded file
    let res = client
        .call_tool(
            CallToolRequestParams::new("list_directory").with_arguments(
                serde_json::json!({ "workspace_id": ws_id, "path": "." })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    assert!(!res.is_error.unwrap_or(false));
    let text = serde_json::to_string(&res).unwrap();
    assert!(
        text.contains("hello.txt"),
        "listing missing hello.txt: {text}"
    );
    assert_audit_row(&core, "list_directory", &ws_id, "allow", None);

    // read_file returns a revision
    let res = client
        .call_tool(
            CallToolRequestParams::new("read_file").with_arguments(
                serde_json::json!({ "workspace_id": ws_id, "path": "hello.txt" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    // The revision lives inside the tool's JSON payload in content[0].text.
    let body_text = res
        .content
        .first()
        .and_then(|c| c.as_text().map(|t| t.text.to_string()))
        .unwrap_or_default();
    let rev: String = extract_json(&body_text)["revision"]
        .as_str()
        .unwrap()
        .into();
    assert_audit_row(&core, "read_file", &ws_id, "allow", None);
    // Audit enrichment: relative path + safe byte metrics, never content.
    let row = latest_audit_row(&core, "read_file");
    assert_eq!(row.path.as_deref(), Some("hello.txt"));
    let detail = row.detail.as_ref().expect("read_file detail");
    assert!(detail["bytes"].as_u64().unwrap_or(0) > 0);
    assert!(detail["total_lines"].as_u64().unwrap_or(0) > 0);

    // apply_patch rewrites using that revision
    let res = client
        .call_tool(
            CallToolRequestParams::new("apply_patch").with_arguments(
                serde_json::json!({
                    "workspace_id": ws_id, "path": "hello.txt",
                    "old_string": "world", "new_string": "there",
                    "base_revision": rev
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    assert!(
        !res.is_error.unwrap_or(false),
        "patch failed: {}",
        serde_json::to_string(&res).unwrap()
    );
    // PatchResult carries {path, revision, bytes_changed}; verify the write
    // by reading the file back from disk.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("ws/hello.txt")).unwrap(),
        "hello there\n"
    );
    assert_audit_row(&core, "apply_patch", &ws_id, "allow", None);
    // Audit enrichment: path plus exact byte delta ("world" -> "there": 0).
    let row = latest_audit_row(&core, "apply_patch");
    assert_eq!(row.path.as_deref(), Some("hello.txt"));
    let detail = row.detail.as_ref().expect("apply_patch detail");
    assert_eq!(detail["bytes_changed"].as_i64(), Some(0));
}

/// Returns the most recent audit row for `op` (panics if none).
fn latest_audit_row(core: &lc_core::CoreServices, op: &str) -> lc_core::models::AuditEvent {
    let rows = lc_core::audit::list_recent(&core.db, 100).unwrap();
    rows.into_iter()
        .find(|r| r.op == op)
        .unwrap_or_else(|| panic!("no audit row for '{op}'"))
}

#[tokio::test]
async fn audit_rows_record_denials() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    // Unknown workspace -> error row with NULL workspace_id.
    let res = client
        .call_tool(
            CallToolRequestParams::new("read_file").with_arguments(
                serde_json::json!({
                    "workspace_id": "ghost", "path": "x"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    assert!(res.is_error.unwrap_or(false));

    // Write on a read-only workspace -> deny row carrying the workspace id.
    lc_core::workspace_repo::update_capabilities(&core.db, &ws_id, true, false).unwrap();
    let res = client
        .call_tool(
            CallToolRequestParams::new("create_file").with_arguments(
                serde_json::json!({
                    "workspace_id": ws_id, "path": "new.txt", "content": "hi"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    assert!(res.is_error.unwrap_or(false));

    let rows = lc_core::audit::list_recent(&core.db, 100).unwrap();
    let by_op = |op: &str| rows.iter().filter(|r| r.op == op).collect::<Vec<_>>();

    let not_found = by_op("read_file");
    assert_eq!(not_found.len(), 1);
    assert_eq!(not_found[0].decision, "error");
    assert_eq!(
        not_found[0].error_code.as_deref(),
        Some("WORKSPACE_NOT_FOUND")
    );
    assert_eq!(not_found[0].workspace_id, None);

    let write_denied = by_op("create_file");
    assert_eq!(write_denied.len(), 1);
    assert_eq!(write_denied[0].decision, "deny");
    assert_eq!(
        write_denied[0].error_code.as_deref(),
        Some("WRITE_DISABLED")
    );
    assert_eq!(
        write_denied[0].workspace_id.as_deref(),
        Some(ws_id.as_str())
    );
}

#[tokio::test]
async fn pause_blocks_tool_calls() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    core.pause.set(true);
    let res = client
        .call_tool(
            CallToolRequestParams::new("list_directory").with_arguments(
                serde_json::json!({ "workspace_id": ws_id })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false), "paused call must be isError");
    assert!(
        text.contains("ACCESS_PAUSED"),
        "missing ACCESS_PAUSED: {text}"
    );
}

#[tokio::test]
async fn unknown_workspace_is_invalid_error_result() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("read_file").with_arguments(
                serde_json::json!({ "workspace_id": "nope", "path": "x.txt" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("WORKSPACE_NOT_FOUND"), "{text}");
}

/// Scenario B: path traversal escapes are denied at the MCP layer with
/// PATH_OUTSIDE_WORKSPACE, and the deny row lands in the audit log.
#[tokio::test]
async fn path_traversal_denied_over_mcp() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("read_file").with_arguments(
                serde_json::json!({
                    "workspace_id": ws_id, "path": "../../../outside.txt"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false), "traversal must be isError");
    assert!(text.contains("PATH_OUTSIDE_WORKSPACE"), "{text}");
    // Post-prelude failures are classified "error" with their code (pause and
    // capability checks are the "deny" rows) — established pipeline convention.
    assert_audit_row(
        &core,
        "read_file",
        &ws_id,
        "error",
        Some("PATH_OUTSIDE_WORKSPACE"),
    );
}

/// Scenario C: sensitive files (.env) return SENSITIVE_FILE_BLOCKED.
#[tokio::test]
async fn sensitive_file_blocked_over_mcp() {
    let (port, core, dir, ws_id) = spawn_server().await;
    std::fs::write(dir.path().join("ws/.env"), "SECRET=1\n").unwrap();
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("read_file").with_arguments(
                serde_json::json!({ "workspace_id": ws_id, "path": ".env" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("SENSITIVE_FILE_BLOCKED"), "{text}");
    // The secret must not leak into the error payload.
    assert!(!text.contains("SECRET"), "secret leaked: {text}");
    assert_audit_row(
        &core,
        "read_file",
        &ws_id,
        "error",
        Some("SENSITIVE_FILE_BLOCKED"),
    );
    // The audit row must not leak the secret either: no file content in
    // path or detail (the blocked filename itself is allowed).
    let row = latest_audit_row(&core, "read_file");
    let detail_str = row
        .detail
        .as_ref()
        .map(|d| d.to_string())
        .unwrap_or_default();
    assert!(
        !detail_str.contains("SECRET") && !row.path.as_deref().unwrap_or("").contains("SECRET"),
        "audit leak: path={:?} detail={detail_str}",
        row.path
    );
}

/// Scenario E: an external edit between read and patch yields
/// FILE_CHANGED_SINCE_READ instead of silently overwriting.
#[tokio::test]
async fn stale_revision_detected_over_mcp() {
    let (port, core, dir, ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("read_file").with_arguments(
                serde_json::json!({ "workspace_id": ws_id, "path": "hello.txt" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let body_text = res
        .content
        .first()
        .and_then(|c| c.as_text().map(|t| t.text.to_string()))
        .unwrap_or_default();
    let rev: String = extract_json(&body_text)["revision"]
        .as_str()
        .unwrap()
        .into();

    // External edit behind ChatGPT's back.
    std::fs::write(dir.path().join("ws/hello.txt"), "externally edited\n").unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("apply_patch").with_arguments(
                serde_json::json!({
                    "workspace_id": ws_id, "path": "hello.txt",
                    "old_string": "world", "new_string": "there",
                    "base_revision": rev
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("FILE_CHANGED_SINCE_READ"), "{text}");
    // The external edit must be intact — no silent overwrite.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("ws/hello.txt")).unwrap(),
        "externally edited\n"
    );
    assert_audit_row(
        &core,
        "apply_patch",
        &ws_id,
        "error",
        Some("FILE_CHANGED_SINCE_READ"),
    );
}

// ---- Task 13C: execution tools (run_command / run_powershell) ----

/// Grants command execution on a workspace with the given mode.
fn enable_execute(core: &Core, ws_id: &str, mode: lc_core::models::ExecutionMode) {
    lc_core::workspace_repo::update_execution_access(&core.db, ws_id, true, mode).unwrap();
}

fn detail_keys(detail: &serde_json::Value) -> Vec<String> {
    let mut keys: Vec<String> = detail
        .as_object()
        .expect("audit detail is an object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

#[tokio::test]
async fn run_command_without_execute_is_denied() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("run_command").with_arguments(
                serde_json::json!({ "workspace_id": ws_id, "program": "git", "args": ["--version"] })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("EXECUTE_DISABLED"), "{text}");
    assert_audit_row(
        &core,
        "run_command",
        &ws_id,
        "deny",
        Some("EXECUTE_DISABLED"),
    );
}

#[tokio::test]
async fn run_command_approved_runs_and_audits_safe_metadata() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    enable_execute(
        &core,
        &ws_id,
        lc_core::models::ExecutionMode::ApprovedCommands,
    );
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("run_command").with_arguments(
                serde_json::json!({ "workspace_id": ws_id, "program": "git", "args": ["--version"] })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let body_text = res
        .content
        .first()
        .and_then(|c| c.as_text().map(|t| t.text.to_string()))
        .unwrap_or_default();
    assert!(!res.is_error.unwrap_or(false), "run failed: {body_text}");
    let body = extract_json(&body_text);
    assert_eq!(body["exit_code"], 0);
    assert!(body["stdout"].as_str().unwrap().contains("git version"));
    assert_eq!(body["timed_out"], false);
    assert_eq!(body["stderr_truncated"], false);
    assert!(body["duration_ms"].as_u64().is_some());

    // Audit: allow row carrying ONLY the safe metadata keys, never output.
    assert_audit_row(&core, "run_command", &ws_id, "allow", None);
    let row = latest_audit_row(&core, "run_command");
    assert!(row.path.is_none(), "execution rows carry no path");
    let detail = row.detail.as_ref().expect("run_command detail");
    assert_eq!(
        detail_keys(detail),
        vec![
            "arg_count",
            "cwd",
            "duration_ms",
            "exit_code",
            "program",
            "stderr_truncated",
            "stdout_truncated",
            "timed_out"
        ]
    );
    assert_eq!(detail["program"], "git");
    assert_eq!(detail["arg_count"], 1);
    assert_eq!(detail["cwd"], ".");
    assert_eq!(detail["timed_out"], false);
    // stdout/stderr content must never reach the audit log.
    let detail_str = detail.to_string();
    assert!(
        !detail_str.contains("git version"),
        "audit leaked stdout: {detail_str}"
    );
}

#[tokio::test]
async fn run_command_unapproved_program_is_command_not_allowed() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    enable_execute(
        &core,
        &ws_id,
        lc_core::models::ExecutionMode::ApprovedCommands,
    );
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("run_command").with_arguments(
                serde_json::json!({ "workspace_id": ws_id, "program": "cmd.exe" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("COMMAND_NOT_ALLOWED"), "{text}");
    assert_audit_row(
        &core,
        "run_command",
        &ws_id,
        "error",
        Some("COMMAND_NOT_ALLOWED"),
    );
}

#[cfg(windows)]
#[tokio::test]
async fn run_powershell_requires_full_powershell_mode() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    enable_execute(
        &core,
        &ws_id,
        lc_core::models::ExecutionMode::ApprovedCommands,
    );
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("run_powershell").with_arguments(
                serde_json::json!({ "workspace_id": ws_id, "script": "Write-Output ok" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("POWERSHELL_DISABLED"), "{text}");
    // Mode check lives inside the audited closure, so it lands as an
    // "error"-classified row (pipeline convention for post-prelude failures),
    // unlike the prelude capability denies (EXECUTE_DISABLED).
    assert_audit_row(
        &core,
        "run_powershell",
        &ws_id,
        "error",
        Some("POWERSHELL_DISABLED"),
    );
}

#[cfg(windows)]
#[tokio::test]
async fn run_powershell_full_mode_runs_and_audits_safe_metadata() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    enable_execute(
        &core,
        &ws_id,
        lc_core::models::ExecutionMode::FullPowerShell,
    );
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let script = "Write-Output ('ps-ok-' + (2 + 3))";
    let res = client
        .call_tool(
            CallToolRequestParams::new("run_powershell").with_arguments(
                serde_json::json!({
                    "workspace_id": ws_id,
                    "script": script
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    let body_text = res
        .content
        .first()
        .and_then(|c| c.as_text().map(|t| t.text.to_string()))
        .unwrap_or_default();
    assert!(!res.is_error.unwrap_or(false), "ps failed: {body_text}");
    let body = extract_json(&body_text);
    assert_eq!(body["exit_code"], 0);
    assert!(body["stdout"].as_str().unwrap().contains("ps-ok-5"));

    // Audit: hash + size of the script, never the script itself or output.
    assert_audit_row(&core, "run_powershell", &ws_id, "allow", None);
    let row = latest_audit_row(&core, "run_powershell");
    assert!(row.path.is_none());
    let detail = row.detail.as_ref().expect("run_powershell detail");
    assert_eq!(
        detail_keys(detail),
        vec![
            "cwd",
            "duration_ms",
            "exit_code",
            "script_bytes",
            "script_sha256",
            "stderr_truncated",
            "stdout_truncated",
            "timed_out"
        ]
    );
    assert_eq!(detail["script_sha256"].as_str().unwrap().len(), 64);
    assert_eq!(detail["script_bytes"], script.len() as u64);
    let detail_str = detail.to_string();
    assert!(
        !detail_str.contains("ps-ok") && !detail_str.contains("Write-Output"),
        "audit leaked script/output: {detail_str}"
    );
}

#[tokio::test]
async fn pause_blocks_execution_tools() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    enable_execute(
        &core,
        &ws_id,
        lc_core::models::ExecutionMode::ApprovedCommands,
    );
    core.pause.set(true);
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    for tool in ["run_command", "run_powershell"] {
        let args = if tool == "run_command" {
            serde_json::json!({ "workspace_id": ws_id, "program": "git" })
        } else {
            serde_json::json!({ "workspace_id": ws_id, "script": "Get-Date" })
        };
        let res = client
            .call_tool(
                CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone()),
            )
            .await
            .unwrap();
        let text = serde_json::to_string(&res).unwrap();
        assert!(res.is_error.unwrap_or(false));
        assert!(text.contains("ACCESS_PAUSED"), "{tool}: {text}");
        // Pause rows are deny rows with NULL workspace_id (kill switch wins).
        let row = latest_audit_row(&core, tool);
        assert_eq!(row.decision, "deny");
        assert_eq!(row.error_code.as_deref(), Some("ACCESS_PAUSED"));
        assert_eq!(row.workspace_id, None);
    }
}

#[tokio::test]
async fn run_command_cwd_escape_is_path_outside_workspace() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    enable_execute(
        &core,
        &ws_id,
        lc_core::models::ExecutionMode::ApprovedCommands,
    );
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("run_command").with_arguments(
                serde_json::json!({
                    "workspace_id": ws_id, "program": "git", "cwd": ".."
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("PATH_OUTSIDE_WORKSPACE"), "{text}");
    assert_audit_row(
        &core,
        "run_command",
        &ws_id,
        "error",
        Some("PATH_OUTSIDE_WORKSPACE"),
    );
}

#[tokio::test]
async fn run_command_timeout_over_limit_is_invalid_argument() {
    let (port, core, _dir, ws_id) = spawn_server().await;
    enable_execute(
        &core,
        &ws_id,
        lc_core::models::ExecutionMode::ApprovedCommands,
    );
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("run_command").with_arguments(
                serde_json::json!({
                    "workspace_id": ws_id, "program": "git",
                    "args": ["--version"], "timeout_ms": 999_999_999u64
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("INVALID_ARGUMENT"), "{text}");
    assert_audit_row(
        &core,
        "run_command",
        &ws_id,
        "error",
        Some("INVALID_ARGUMENT"),
    );
}

/// Tool discovery exposes the file/execution surface plus live agent policy.
#[tokio::test]
async fn tool_discovery_exposes_agent_policy_tool() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();
    let mut names: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "apply_patch",
            "browser_lightpanda_click",
            "browser_lightpanda_console_logs",
            "browser_lightpanda_detect_forms",
            "browser_lightpanda_evaluate",
            "browser_lightpanda_extract",
            "browser_lightpanda_fill",
            "browser_lightpanda_find_element",
            "browser_lightpanda_get_cookies",
            "browser_lightpanda_get_env",
            "browser_lightpanda_get_url",
            "browser_lightpanda_goto",
            "browser_lightpanda_hover",
            "browser_lightpanda_html",
            "browser_lightpanda_interactive_elements",
            "browser_lightpanda_links",
            "browser_lightpanda_markdown",
            "browser_lightpanda_node_details",
            "browser_lightpanda_press",
            "browser_lightpanda_save",
            "browser_lightpanda_scroll",
            "browser_lightpanda_search",
            "browser_lightpanda_select_option",
            "browser_lightpanda_session_close",
            "browser_lightpanda_session_list",
            "browser_lightpanda_session_new",
            "browser_lightpanda_set_checked",
            "browser_lightpanda_structured_data",
            "browser_lightpanda_tree",
            "browser_lightpanda_wait_for_script",
            "browser_lightpanda_wait_for_selector",
            "browser_lightpanda_wait_for_state",
            "capture_screen",
            "computer_action",
            "computer_end_session",
            "computer_find_elements",
            "computer_focus",
            "computer_launch_app",
            "computer_list_apps",
            "computer_observe",
            "computer_session_status",
            "computer_wait_for_element",
            "computer_wait_for_window",
            "create_file",
            "find_files",
            "get_agent_policy",
            "list_capture_targets",
            "list_directory",
            "list_workspaces",
            "read_file",
            "read_files",
            "run_command",
            "run_powershell",
            "search_text",
            "test_screenshot_viewer",
            "update_agent_settings",
        ]
    );
}

#[tokio::test]
async fn computer_tools_require_local_session_even_with_full_access() {
    let settings=local_workspace_mcp_manager::settings::AppSettings{screen_capture_enabled:true,unrestricted_access:true,..Default::default()};
    let (port,core,_dir,_ws)=spawn_server_with_settings(settings).await;
    core.unrestricted.set(true);
    let client=().serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(port))).await.unwrap();
    let names=client.list_all_tools().await.unwrap();
    assert!(!names.iter().any(|t|t.name=="computer_start_session"||t.name=="computer_list_windows"));
    let ready=client.call_tool(CallToolRequestParams::new("computer_session_status")).await.unwrap();
    assert_eq!(ready.structured_content.as_ref().unwrap()["active"],false);
    let end=client.call_tool(CallToolRequestParams::new("computer_end_session").with_arguments(serde_json::json!({"session_id":"fake"}).as_object().unwrap().clone())).await.unwrap();
    assert!(end.is_error.unwrap_or(false));
    for (tool,args) in [
        ("computer_observe",serde_json::json!({})),
        ("computer_list_apps",serde_json::json!({})),
        ("computer_launch_app",serde_json::json!({"app_name":"Best Notepad"})),
        ("computer_focus",serde_json::json!({})),
        ("computer_focus",serde_json::json!({"target_id":"window:1:0:0:100:100"})),
        ("computer_action",serde_json::json!({"session_id":"fake","observation_id":"fake","action":{"kind":"click","x":0,"y":0}})),
        ("computer_find_elements",serde_json::json!({"session_id":"fake","observation_id":"fake","role":"button"})),
        ("computer_wait_for_element",serde_json::json!({"session_id":"fake","role":"button"})),
        ("computer_wait_for_window",serde_json::json!({"session_id":"fake","timeout_ms":500})),
        ("computer_action",serde_json::json!({"session_id":"fake","observation_id":"fake","action":{"kind":"invoke_element","element_id":0}})),
        ("computer_action",serde_json::json!({"session_id":"fake","observation_id":"fake","action":{"kind":"set_value","element_id":0,"value":"test"}}))
    ]{
        let request=CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone());
        let result=client.call_tool(request.clone()).await.unwrap();
        assert!(result.is_error.unwrap_or(false));
        assert!(serde_json::to_string(&result).unwrap().contains("COMPUTER_USE_DENIED"));
        core.pause.set(true);
        let result=client.call_tool(request).await.unwrap();
        assert!(result.is_error.unwrap_or(false));
        assert!(serde_json::to_string(&result).unwrap().contains("ACCESS_PAUSED"));
        core.pause.set(false);
    }
}

#[tokio::test]
async fn repeated_tool_discovery_and_calls_keep_schema_fingerprint_stable() {
    let (port, _core, _dir, _ws_id, diagnostics) = spawn_server_with_mcp_diagnostics().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let first_tools = client.list_all_tools().await.unwrap();
    let expected_count = first_tools.len();
    assert!(expected_count > 0);

    for _ in 0..50 {
        let tools = client.list_all_tools().await.unwrap();
        assert_eq!(tools.len(), expected_count);

        let result = client
            .call_tool(CallToolRequestParams::new("list_workspaces"))
            .await
            .unwrap();
        assert!(!result.is_error.unwrap_or(false));
    }

    let snapshot = diagnostics.snapshot();
    assert_eq!(snapshot.baseline_tool_count, expected_count);
    assert_eq!(snapshot.schema_change_count, 0, "{snapshot:?}");
    assert!(!snapshot.baseline_schema_sha256.is_empty());

    // In the stateless production transport every request creates a fresh
    // handler, so 50 discovery turns plus calls exceed the 200-event ring
    // buffer. The ring is a bounded recent-events window, NOT a full history:
    // stability across all 51 discoveries is proven by `schema_change_count`
    // staying 0 (any fingerprint change anywhere would have bumped it) and
    // `handler_instance_count` proving each stateless request was served.
    assert!(
        snapshot.handler_instance_count > 51,
        "each stateless request must create a handler: {snapshot:?}"
    );

    // Every tools_list event still retained in the ring window must show the
    // same fingerprint as the baseline.
    let list_events: Vec<_> = snapshot
        .recent_events
        .iter()
        .filter(|event| event.kind == "tools_list")
        .collect();
    assert!(!list_events.is_empty(), "{snapshot:?}");
    assert!(list_events.iter().all(|event| {
        event.tool_count == Some(expected_count)
            && event.schema_sha256.as_deref() == Some(snapshot.baseline_schema_sha256.as_str())
    }));

    let call_events: Vec<_> = snapshot
        .recent_events
        .iter()
        .filter(|event| event.kind == "tool_call")
        .collect();
    assert!(!call_events.is_empty(), "{snapshot:?}");
    assert!(call_events
        .iter()
        .all(|event| event.tool_name.as_deref() == Some("list_workspaces")));
}

#[tokio::test]
async fn get_agent_policy_returns_secure_live_defaults() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(CallToolRequestParams::new("get_agent_policy"))
        .await
        .unwrap();
    assert!(!res.is_error.unwrap_or(false));
    let text = serde_json::to_string(&res).unwrap();
    assert!(text.contains("\"mode\":\"autonomous\""), "{text}");
    assert!(text.contains("\"paused\":false"), "{text}");
    assert!(text.contains("\"unrestricted_access\":false"), "{text}");
    assert!(text.contains("\"screen_capture_enabled\":false"), "{text}");
    assert!(
        text.contains("\"capture_scope\":\"windows_and_displays\""),
        "{text}"
    );
    assert!(text.contains("\"visual_verification\":true"), "{text}");
}

#[tokio::test]
async fn update_agent_settings_changes_guidance_and_persists() {
    let (port, core, dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("update_agent_settings").with_arguments(
                serde_json::json!({
                    "agent_mode": "conservative",
                    "visual_verification": false
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(!res.is_error.unwrap_or(false), "{text}");
    assert!(text.contains("\"mode\":\"conservative\""), "{text}");
    assert!(text.contains("\"visual_verification\":false"), "{text}");

    let saved = local_workspace_mcp_manager::settings::load_app_settings(dir.path()).unwrap();
    assert_eq!(
        saved.agent_mode,
        local_workspace_mcp_manager::settings::AgentMode::Conservative
    );
    assert!(!saved.visual_verification);
    assert!(!saved.screen_capture_enabled);
    assert_eq!(
        saved.capture_scope,
        local_workspace_mcp_manager::settings::CaptureScope::WindowsAndDisplays
    );

    let live = client
        .call_tool(CallToolRequestParams::new("get_agent_policy"))
        .await
        .unwrap();
    let live_text = serde_json::to_string(&live).unwrap();
    assert!(
        live_text.contains("\"mode\":\"conservative\""),
        "{live_text}"
    );
    assert!(
        live_text.contains("\"visual_verification\":false"),
        "{live_text}"
    );

    let row = latest_audit_row(&core, "update_agent_settings");
    assert_eq!(row.decision, "allow");
    assert_eq!(row.workspace_id, None);
    let detail = row.detail.as_ref().expect("settings audit detail");
    assert!(detail.to_string().contains("agent_mode"));
    assert!(detail.to_string().contains("visual_verification"));
}

#[tokio::test]
async fn update_agent_settings_can_reduce_capture_privilege() {
    let settings = local_workspace_mcp_manager::settings::AppSettings {
        screen_capture_enabled: true,
        capture_scope: local_workspace_mcp_manager::settings::CaptureScope::WindowsAndDisplays,
        ..Default::default()
    };
    let (port, _core, dir, _ws_id) = spawn_server_with_settings(settings).await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("update_agent_settings").with_arguments(
                serde_json::json!({
                    "screen_capture_enabled": false,
                    "capture_scope": "windows_only"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    assert!(
        !res.is_error.unwrap_or(false),
        "{}",
        serde_json::to_string(&res).unwrap()
    );
    let saved = local_workspace_mcp_manager::settings::load_app_settings(dir.path()).unwrap();
    assert!(!saved.screen_capture_enabled);
    assert_eq!(
        saved.capture_scope,
        local_workspace_mcp_manager::settings::CaptureScope::WindowsOnly
    );
}

#[tokio::test]
async fn update_agent_settings_cannot_enable_capture() {
    let (port, core, dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();
    let res = client
        .call_tool(
            CallToolRequestParams::new("update_agent_settings").with_arguments(
                serde_json::json!({ "screen_capture_enabled": true })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false), "{text}");
    assert!(text.contains("SETTINGS_ELEVATION_REQUIRES_USER"), "{text}");
    assert!(
        !local_workspace_mcp_manager::settings::load_app_settings(dir.path())
            .unwrap()
            .screen_capture_enabled
    );
    let row = latest_audit_row(&core, "update_agent_settings");
    assert_eq!(row.decision, "deny");
    assert_eq!(
        row.error_code.as_deref(),
        Some("SETTINGS_ELEVATION_REQUIRES_USER")
    );
}

#[tokio::test]
async fn update_agent_settings_cannot_broaden_capture_scope() {
    let settings = local_workspace_mcp_manager::settings::AppSettings {
        screen_capture_enabled: true,
        capture_scope: local_workspace_mcp_manager::settings::CaptureScope::WindowsOnly,
        ..Default::default()
    };
    let (port, core, dir, _ws_id) = spawn_server_with_settings(settings).await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();
    let res = client
        .call_tool(
            CallToolRequestParams::new("update_agent_settings").with_arguments(
                serde_json::json!({ "capture_scope": "windows_and_displays" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false), "{text}");
    assert!(text.contains("SETTINGS_ELEVATION_REQUIRES_USER"), "{text}");
    let saved = local_workspace_mcp_manager::settings::load_app_settings(dir.path()).unwrap();
    assert_eq!(
        saved.capture_scope,
        local_workspace_mcp_manager::settings::CaptureScope::WindowsOnly
    );
    let row = latest_audit_row(&core, "update_agent_settings");
    assert_eq!(row.decision, "deny");
}

#[tokio::test]
async fn update_agent_settings_pause_wins() {
    let (port, core, dir, _ws_id) = spawn_server().await;
    core.pause.set(true);
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();
    let res = client
        .call_tool(
            CallToolRequestParams::new("update_agent_settings").with_arguments(
                serde_json::json!({ "agent_mode": "conservative" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false), "{text}");
    assert!(text.contains("ACCESS_PAUSED"), "{text}");
    assert_eq!(
        local_workspace_mcp_manager::settings::load_app_settings(dir.path())
            .unwrap()
            .agent_mode,
        local_workspace_mcp_manager::settings::AgentMode::Autonomous
    );
    let row = latest_audit_row(&core, "update_agent_settings");
    assert_eq!(row.decision, "deny");
    assert_eq!(row.error_code.as_deref(), Some("ACCESS_PAUSED"));
}

#[tokio::test]
async fn update_agent_settings_rejects_empty_patch() {
    let (port, core, dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();
    let res = client
        .call_tool(
            CallToolRequestParams::new("update_agent_settings")
                .with_arguments(serde_json::json!({}).as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false), "{text}");
    assert!(text.contains("INVALID_ARGUMENT"), "{text}");
    assert_eq!(
        local_workspace_mcp_manager::settings::load_app_settings(dir.path()).unwrap(),
        local_workspace_mcp_manager::settings::AppSettings::default()
    );
    let row = latest_audit_row(&core, "update_agent_settings");
    assert_eq!(row.decision, "error");
    assert_eq!(row.error_code.as_deref(), Some("INVALID_ARGUMENT"));
}

#[tokio::test]
async fn capture_tools_are_denied_when_capture_is_disabled() {
    let (port, core, _dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    for (tool, args) in [
        ("list_capture_targets", serde_json::json!({})),
        (
            "capture_screen",
            serde_json::json!({ "target_id": "window:7" }),
        ),
    ] {
        let res = client
            .call_tool(
                CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone()),
            )
            .await
            .unwrap();
        let text = serde_json::to_string(&res).unwrap();
        assert!(res.is_error.unwrap_or(false), "{tool}: {text}");
        assert!(text.contains("SCREEN_CAPTURE_DISABLED"), "{tool}: {text}");
        let row = latest_audit_row(&core, tool);
        assert_eq!(row.decision, "deny");
        assert_eq!(row.error_code.as_deref(), Some("SCREEN_CAPTURE_DISABLED"));
        assert_eq!(row.workspace_id, None);
    }
}

#[tokio::test]
async fn capture_pause_wins_over_enabled_permission() {
    let settings = local_workspace_mcp_manager::settings::AppSettings {
        screen_capture_enabled: true,
        ..Default::default()
    };
    let (port, core, _dir, _ws_id) = spawn_server_with_settings(settings).await;
    core.pause.set(true);
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(
            CallToolRequestParams::new("capture_screen").with_arguments(
                serde_json::json!({ "target_id": "window:7" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false), "{text}");
    assert!(text.contains("ACCESS_PAUSED"), "{text}");
    let row = latest_audit_row(&core, "capture_screen");
    assert_eq!(row.decision, "deny");
    assert_eq!(row.error_code.as_deref(), Some("ACCESS_PAUSED"));
}

#[tokio::test]
async fn list_capture_targets_honors_windows_only_scope() {
    let settings = local_workspace_mcp_manager::settings::AppSettings {
        screen_capture_enabled: true,
        capture_scope: local_workspace_mcp_manager::settings::CaptureScope::WindowsOnly,
        ..Default::default()
    };
    let (port, core, _dir, _ws_id) = spawn_server_with_settings(settings).await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let res = client
        .call_tool(CallToolRequestParams::new("list_capture_targets"))
        .await
        .unwrap();
    assert!(!res.is_error.unwrap_or(false));
    let body_text = res
        .content
        .first()
        .and_then(|c| c.as_text().map(|t| t.text.to_string()))
        .unwrap_or_default();
    let body = extract_json(&body_text);
    let targets = body.as_array().expect("capture target array");
    assert_eq!(targets.len(), 1, "{body_text}");
    assert_eq!(targets[0]["id"], "window:7");
    assert_eq!(targets[0]["kind"], "window");

    let row = latest_audit_row(&core, "list_capture_targets");
    assert_eq!(row.decision, "allow");
    assert_eq!(row.detail.as_ref().unwrap()["count"], 1);
}

#[tokio::test]
async fn capture_screen_returns_png_image_metadata_and_safe_audit() {
    let settings = local_workspace_mcp_manager::settings::AppSettings {
        screen_capture_enabled: true,
        ..Default::default()
    };
    let (port, core, _dir, _ws_id) = spawn_server_with_settings(settings).await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let probe_tool = client.list_all_tools().await.unwrap().into_iter()
        .find(|tool| tool.name == "test_screenshot_viewer").unwrap();
    let probe_wire = serde_json::to_value(&probe_tool).unwrap();
    let probe_uri = "ui://local-workspace/ui-probe-v1.html";
    assert_eq!(probe_wire["_meta"]["ui"]["resourceUri"], probe_uri);
    let probe = client.read_resource(rmcp::model::ReadResourceRequestParams::new(probe_uri)).await.unwrap();
    let wire = serde_json::to_value(&probe).unwrap();
    assert_eq!(wire["contents"][0]["mimeType"], "text/html;profile=mcp-app");
    let html=wire["contents"][0]["text"].as_str().unwrap();
    assert!(html.contains("UI probe loaded"));
    assert!(html.contains("ui/initialize") && !html.contains("<img") && !html.contains("<script src"));
    let result = client.call_tool(CallToolRequestParams::new("test_screenshot_viewer")).await.unwrap();
    assert!(!result.is_error.unwrap_or(false));
    let capture_tool = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .find(|tool| tool.name == "capture_screen")
        .unwrap();
    assert!(capture_tool.output_schema.is_none());
    let descriptor = serde_json::to_value(&capture_tool).unwrap();
    let uri = "ui://local-workspace/screenshot-v2.html";
    assert_eq!(descriptor["_meta"]["ui"]["resourceUri"], uri);
    assert_eq!(descriptor["_meta"]["openai/outputTemplate"], uri);
    for resource_uri in [uri, "ui://local-workspace/screenshot-v1.html"] {
        let resource = client.read_resource(rmcp::model::ReadResourceRequestParams::new(resource_uri)).await.unwrap();
        let wire = serde_json::to_value(&resource).unwrap();
        assert_eq!(wire["contents"][0]["uri"], resource_uri);
        assert_eq!(wire["contents"][0]["mimeType"], "text/html;profile=mcp-app");
        assert_eq!(wire["contents"][0]["_meta"]["ui"]["csp"]["connectDomains"], serde_json::json!([]));
        assert!(wire["contents"][0]["text"].as_str().unwrap().contains("toolResponseMetadata"));
    }

    let res = client
        .call_tool(
            CallToolRequestParams::new("capture_screen").with_arguments(
                serde_json::json!({ "target_id": "window:7", "max_edge": 100 })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let wire = serde_json::to_value(&res).unwrap();
    let serialized = wire.to_string();
    assert!(!res.is_error.unwrap_or(false), "{serialized}");
    let png = fake_png();
    let sha256 = lc_core::ops::sha256_hex(&png);
    assert_eq!(wire["content"][0]["type"], "image");
    assert_eq!(wire["content"][0]["mimeType"], "image/png");
    let encoded = wire["content"][0]["data"].as_str().unwrap();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .expect("valid base64 screenshot");
    assert_eq!(decoded, png);
    let image = image::load_from_memory_with_format(&decoded, image::ImageFormat::Png)
        .expect("valid PNG screenshot");
    assert_eq!((image.width(), image.height()), (2, 1));
    assert_eq!(wire["content"][1]["type"], "text");
    let text_metadata: serde_json::Value =
        serde_json::from_str(wire["content"][1]["text"].as_str().unwrap()).unwrap();
    assert!(wire.get("structuredContent").is_none());
    let metadata = &text_metadata;
    assert_eq!(metadata["target_id"], "window:7");
    assert_eq!(metadata["target_kind"], "window");
    assert_eq!(metadata["name"], "Editor");
    assert_eq!(metadata["application"], "TestApp");
    assert_eq!(metadata["original_width"], 2);
    assert_eq!(metadata["original_height"], 1);
    assert_eq!(metadata["returned_width"], image.width());
    assert_eq!(metadata["returned_height"], image.height());
    assert_eq!(metadata["encoded_bytes"], png.len());
    assert_eq!(metadata["sha256"], sha256);

    let row = latest_audit_row(&core, "capture_screen");
    assert_eq!(row.decision, "allow");
    assert_eq!(row.workspace_id, None);
    let detail = row.detail.as_ref().expect("capture audit detail");
    assert_eq!(detail["target_id"], "window:7");
    assert_eq!(detail["target_kind"], "window");
    assert_eq!(detail["original_width"], 2);
    assert_eq!(detail["original_height"], 1);
    assert_eq!(detail["returned_width"], 2);
    assert_eq!(detail["returned_height"], 1);
    assert_eq!(detail["encoded_bytes"], png.len() as u64);
    assert_eq!(detail["sha256"], sha256);
    let detail_text = detail.to_string();
    assert!(!detail_text.contains(&encoded), "audit leaked image bytes");
    assert!(!detail_text.contains("Editor") && !detail_text.contains("TestApp"));
}

#[tokio::test]
async fn capture_screen_returns_large_png_through_http_transport() {
    let settings = local_workspace_mcp_manager::settings::AppSettings {
        screen_capture_enabled: true,
        ..Default::default()
    };
    let (port, _core, _dir, _ws_id) = spawn_server_with_settings(settings).await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(port)))
        .await
        .unwrap();
    let result = client
        .call_tool(
            CallToolRequestParams::new("capture_screen").with_arguments(
                serde_json::json!({ "target_id": "display:1" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let wire = serde_json::to_value(&result).unwrap();
    assert!(!result.is_error.unwrap_or(false));
    assert_eq!(wire["content"][0]["type"], "image");
    assert_eq!(wire["content"][0]["mimeType"], "image/png");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(wire["content"][0]["data"].as_str().unwrap())
        .unwrap();
    assert!(decoded.len() > 1_000_000, "large PNG fixture too small");
    let image = image::load_from_memory_with_format(&decoded, image::ImageFormat::Png).unwrap();
    assert_eq!((image.width(), image.height()), (1600, 900));
    let metadata: serde_json::Value =
        serde_json::from_str(wire["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(metadata["encoded_bytes"], decoded.len());
    assert_eq!(
        metadata["sha256"],
        lc_core::ops::sha256_hex(&decoded)
    );
}

#[tokio::test]
async fn capture_screen_rejects_invalid_and_disallowed_targets() {
    let settings = local_workspace_mcp_manager::settings::AppSettings {
        screen_capture_enabled: true,
        capture_scope: local_workspace_mcp_manager::settings::CaptureScope::WindowsOnly,
        ..Default::default()
    };
    let (port, core, _dir, _ws_id) = spawn_server_with_settings(settings).await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(port)))
        .await
        .unwrap();
    for target in ["window:invalid", "display:1"] {
        let result = client
            .call_tool(
                CallToolRequestParams::new("capture_screen").with_arguments(
                    serde_json::json!({ "target_id": target })
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
            )
            .await
            .unwrap();
        assert!(result.is_error.unwrap_or(false));
        let wire = serde_json::to_value(&result).unwrap();
        assert!(wire.to_string().contains("CAPTURE_TARGET_NOT_FOUND"));
        assert!(wire["content"].as_array().unwrap().iter().all(|block| block["type"] != "image"));
        let row = latest_audit_row(&core, "capture_screen");
        assert_eq!(row.error_code.as_deref(), Some("CAPTURE_TARGET_NOT_FOUND"));
    }
}

#[tokio::test]
async fn server_instructions_define_the_agent_operating_loop() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let peer = client.peer_info().expect("server peer info");
    let instructions = peer.instructions.as_deref().unwrap_or_default();
    for required in [
        "DISCOVER",
        "PLAN",
        "INSPECT",
        "ACT",
        "VERIFY",
        "RECOVER",
        "REPORT",
        "FILE_CHANGED_SINCE_READ",
        "get_agent_policy",
        "update_agent_settings",
        "desktop Settings",
        "cannot enable screen capture",
        "capture_screen",
        "visual evidence",
        "disabled screen capture",
        "Never bypass",
        // Native Lightpanda browser evidence/tooling guidance.
        "browser_lightpanda_goto",
        "browser_lightpanda_tree",
        "browser_lightpanda_console_logs",
        "browser_lightpanda_session_new",
        "backendNodeId",
        "PandaScript",
        "non-visual",
        // Never shell out around a disabled/paused browser.
        "disabled Browser Automation",
        "run_command",
        "run_powershell",
    ] {
        assert!(
            instructions.contains(required),
            "agent instructions missing {required:?}: {instructions}"
        );
    }
}

#[tokio::test]
async fn prompt_discovery_exposes_the_agent_skill_pack() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let mut names: Vec<String> = client
        .list_all_prompts()
        .await
        .unwrap()
        .into_iter()
        .map(|p| p.name.to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "agent-task",
            "debug-fix",
            "debug-web",
            "explore-project",
            "implement-change",
            "review-verify",
        ]
    );

    // The debug-web prompt teaches the native browser evidence loop.
    let result = client
        .get_prompt(
            GetPromptRequestParams::new("debug-web").with_arguments(
                serde_json::json!({ "problem": "checkout button does nothing" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = result
        .messages
        .first()
        .and_then(|m| m.content.as_text())
        .map(|t| t.text.as_str())
        .unwrap_or_default();
    assert!(text.contains("checkout button does nothing"), "{text}");
    for required in [
        // Reproduce and capture semantic/console/URL evidence.
        "browser_lightpanda_goto",
        "browser_lightpanda_tree",
        "browser_lightpanda_console_logs",
        // Fix through workspace tools, then rerun the browser flow.
        "apply_patch",
        // Report the evidence that changed.
        "evidence changed",
        // Report user-controlled blockers instead of working around them.
        "paused",
    ] {
        assert!(
            text.contains(required),
            "debug-web prompt missing {required:?}: {text}"
        );
    }
}

#[tokio::test]
async fn agent_task_prompt_embeds_goal_and_autonomous_completion_contract() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    let result = client
        .get_prompt(
            GetPromptRequestParams::new("agent-task").with_arguments(
                serde_json::json!({ "task": "fix the flaky parser test" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    let text = result
        .messages
        .first()
        .and_then(|m| m.content.as_text())
        .map(|t| t.text.as_str())
        .unwrap_or_default();
    assert!(text.contains("fix the flaky parser test"), "{text}");
    assert!(text.contains("work autonomously"), "{text}");
    assert!(text.contains("verify"), "{text}");
    assert!(
        text.contains("blocked by user-controlled permissions"),
        "{text}"
    );
}

#[tokio::test]
async fn tool_descriptions_teach_the_model_safe_composition() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();
    let tools = client.list_all_tools().await.unwrap();
    let description = |name: &str| {
        tools
            .iter()
            .find(|t| t.name.as_ref() == name)
            .and_then(|t| t.description.as_deref())
            .unwrap_or_default()
    };

    assert!(description("search_text").contains("Prefer this before reading many files"));
    assert!(description("read_file").contains("before apply_patch"));
    assert!(description("apply_patch").contains("FILE_CHANGED_SINCE_READ"));
    assert!(description("run_command").contains("verify changes"));
    assert!(description("run_powershell").contains("Only use when"));
}

/// Scenario H: two workspaces — a path valid in workspace 1 is rejected when
/// passed with workspace 2's id (cross-confinement).
#[tokio::test]
async fn cross_workspace_confinement_over_mcp() {
    let (port, core, dir, _ws_a) = spawn_server().await;
    let db = &core.db;
    std::fs::create_dir_all(dir.path().join("ws-b")).unwrap();
    std::fs::write(dir.path().join("ws-b/secret-b.txt"), "b\n").unwrap();
    let ws_b = lc_core::workspace_repo::insert_workspace(
        db,
        "B",
        &dir.path().join("ws-b").to_string_lossy(),
    )
    .unwrap();

    let client = ()
        .serve(StreamableHttpClientTransport::from_uri(local_test_mcp_uri(
            port,
        )))
        .await
        .unwrap();

    // Absolute path into workspace A, presented under workspace B's id.
    let abs = dir
        .path()
        .join("ws/hello.txt")
        .display()
        .to_string()
        .replace('\\', "/");
    let res = client
        .call_tool(
            CallToolRequestParams::new("read_file").with_arguments(
                serde_json::json!({
                    "workspace_id": ws_b.id, "path": abs
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&res).unwrap();
    assert!(res.is_error.unwrap_or(false));
    assert!(text.contains("PATH_OUTSIDE_WORKSPACE"), "{text}");
}

// ---- cross-turn stateless regression (Local_Workspaces disappearing) ----

/// One complete stateless chat turn over a brand-new HTTP client. The caller
/// owns the client so destroying it between calls also destroys connection
/// pooling, matching the ChatGPT user-message boundary rather than reusing a
/// persistent MCP transport.
async fn stateless_chat_turn(
    http: &reqwest::Client,
    port: u16,
    protocol_version: &str,
    id_base: u64,
) -> serde_json::Value {
    let uri = local_test_mcp_uri(port);
    let initialize = http
        .post(&uri)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id_base,
                "method": "initialize",
                "params": {
                    "protocolVersion": protocol_version,
                    "capabilities": {},
                    "clientInfo": { "name": "turn-boundary-test", "version": "0" }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(initialize.status(), 200, "initialize failed");
    assert!(
        initialize.headers().get("mcp-session-id").is_none(),
        "stateless production transport must not mint an MCP session id"
    );

    let initialized = http
        .post(&uri)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("mcp-protocol-version", protocol_version)
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(initialized.status(), 202, "initialized notification failed");

    let tools = http
        .post(&uri)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("mcp-protocol-version", protocol_version)
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id_base + 1,
                "method": "tools/list"
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(tools.status(), 200, "tools/list failed");
    assert!(tools.headers().get("mcp-session-id").is_none());
    let tools_body = tools.text().await.unwrap();
    let tools_json = extract_json(&tools_body);
    let tool_list = tools_json["result"]["tools"].clone();
    assert!(tool_list.as_array().is_some_and(|tools| !tools.is_empty()));

    let call = http
        .post(&uri)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("mcp-protocol-version", protocol_version)
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id_base + 2,
                "method": "tools/call",
                "params": { "name": "list_workspaces", "arguments": {} }
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(call.status(), 200, "list_workspaces tool call failed");
    let call_body = call.text().await.unwrap();
    let call_json = extract_json(&call_body);
    assert!(
        call_json["result"]["isError"].as_bool() != Some(true),
        "list_workspaces returned a tool error: {call_body}"
    );
    tool_list
}

/// Regression for the exact user-message boundary. Turn 1 destroys its HTTP
/// client, the clock then advances beyond rmcp 3.1.4's former 300-second
/// legacy-session TTL, and turn 2 creates a fresh client. A stateless Local
/// Workspaces endpoint must remain discoverable and callable throughout.
#[tokio::test(start_paused = true)]
async fn production_transport_survives_idle_chat_turn_reconnect() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;

    let turn1 = reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();
    let tools1 = stateless_chat_turn(&turn1, port, "2025-06-18", 10).await;
    drop(turn1);

    tokio::time::advance(std::time::Duration::from_secs(301)).await;
    tokio::task::yield_now().await;

    let turn2 = reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();
    let tools2 = stateless_chat_turn(&turn2, port, "2025-06-18", 20).await;
    assert_eq!(tools2, tools1, "tool registry changed across chat turns");
}

/// Soak the actual failure boundary rather than repeatedly calling one client:
/// every turn gets a fresh reqwest client/connection, initializes, lists tools,
/// calls `list_workspaces`, then is destroyed. The public tool registry must
/// stay byte-for-byte stable for all 50 turns.
#[tokio::test]
async fn production_fifty_fresh_chat_turns_keep_schema_stable() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let mut baseline: Option<serde_json::Value> = None;
    for turn in 0..50u64 {
        let http = reqwest::Client::builder()
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        let tools = stateless_chat_turn(&http, port, "2025-06-18", 100 + turn * 10).await;
        if let Some(expected) = baseline.as_ref() {
            assert_eq!(
                &tools,
                expected,
                "tool registry changed on turn {}",
                turn + 1
            );
        } else {
            baseline = Some(tools);
        }
        drop(http);
    }
}

/// One complete 2026-07-28 chat turn using rmcp's real modern lifecycle.
/// `server/discover` establishes protocol metadata; ordinary requests are then
/// self-contained and never use the legacy initialize/initialized handshake or
/// an MCP session id.
async fn modern_stateless_chat_turn(port: u16) -> serde_json::Value {
    let transport = StreamableHttpClientTransport::from_uri(local_test_mcp_uri(port));
    let client = rmcp::model::ClientInfo::default()
        .serve_with_lifecycle(
            transport,
            ClientLifecycleMode::Discover {
                preferred_versions: vec![rmcp::model::ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .expect("modern discover lifecycle should start");

    let tools = client
        .list_tools(None)
        .await
        .expect("modern tools/list should succeed");
    assert!(
        !tools.tools.is_empty(),
        "modern tool registry must not be empty"
    );
    let tool_list = serde_json::to_value(&tools.tools).unwrap();

    let call = client
        .call_tool(CallToolRequestParams::new("list_workspaces"))
        .await
        .expect("modern list_workspaces call should succeed");
    assert!(
        call.is_error != Some(true),
        "modern list_workspaces returned a tool error: {call:?}"
    );

    client
        .cancel()
        .await
        .expect("modern client should shut down");
    tool_list
}

#[tokio::test]
async fn usage_measures_real_stateless_mcp_traffic() {
    let (port, _core, dir, _ws_id, diagnostics) = spawn_server_with_mcp_diagnostics().await;
    diagnostics.usage.start(dir.path().join("usage-test.sqlite3")).unwrap();
    let _ = modern_stateless_chat_turn(port).await;
    let snapshot = diagnostics.usage.snapshot(24).await.unwrap();
    assert!(snapshot.totals.http_requests >= 1);
    assert_eq!(snapshot.totals.tool_calls, 1);
    assert_eq!(snapshot.totals.succeeded, 1);
    assert!(snapshot.totals.tokens_in > 0 && snapshot.totals.tokens_out > 0);
    assert_eq!(snapshot.tools[0].label, "list_workspaces");
    assert_eq!(snapshot.active_count, 0);
    assert_eq!(snapshot.dropped, 0);
}

/// rmcp 3.1.4 supports the modern stateless protocol through
/// `server/discover`. Keep one explicit regression so fixing legacy
/// 2025-06-18 compatibility cannot accidentally break the newest protocol
/// generation the server advertises. Each turn creates and destroys a complete
/// rmcp HTTP transport to exercise a real user-message reconnect boundary.
#[tokio::test]
async fn production_modern_protocol_reconnect_is_stateless() {
    let (port, _core, _dir, _ws_id) = spawn_server().await;
    let tools1 = modern_stateless_chat_turn(port).await;
    let tools2 = modern_stateless_chat_turn(port).await;
    assert_eq!(
        tools2, tools1,
        "modern tool registry changed across chat turns"
    );
}

// ---- session idle-timeout regression (legacy fallback behavior) ----
//
// The historical server vulnerability (distinct from the ChatGPT host-registry
// namespace drop, which happens before any request reaches the server): rmcp's
// LocalSessionManager defaults to a 5-minute idle keep-alive. A legacy-mode
// client that holds one session per conversation and idles longer than that
// loses it; every later request with the old `Mcp-Session-Id` then gets the
// spec-mandated HTTP 404. These tests drive the real HTTP + session-worker
// stack under an explicitly LEGACY server config: the first reproduces the
// 404 with the buggy default, the second proves `keep_alive = None` (the
// 0.2.0-era fix) keeps the session callable. Production is stateless
// (`legacy_session_mode=false` + `NeverSessionManager`), so this 404 class
// cannot occur on the shipped endpoint at all; these tests remain as
// independent-vulnerability evidence.

/// Spawns a server identical to `spawn_server` but with an injectable
/// session manager, returning the port. `legacy_session_mode` stays ON
/// (rmcp's default config) so these tests exercise the legacy initialize
/// lifecycle against a real session store — this is NOT the production
/// configuration; production is fully stateless (`legacy_session_mode=false`,
/// `NeverSessionManager`). These tests exist as regression evidence for the
/// independent rmcp server vulnerability (idle-session eviction → 404) and
/// as historical exclusion evidence for the stale-initialize hypothesis.
async fn spawn_server_with_session_manager(
    session_manager: std::sync::Arc<
        rmcp::transport::streamable_http_server::session::local::LocalSessionManager,
    >,
) -> (u16, Core, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let db = lc_core::db::Database::open(&dir.path().join("t.db")).unwrap();
    let core = Arc::new(lc_core::CoreServices {
        db,
        pause: Default::default(),
        sensitive: lc_core::sensitive::SensitiveMatcher::new(),
        unrestricted: Default::default(),
    });

    let settings = local_workspace_mcp_manager::settings::AppSettings::default();
    local_workspace_mcp_manager::settings::save_app_settings(dir.path(), &settings).unwrap();
    let agent_policy =
        Arc::new(local_workspace_mcp_manager::settings::AgentPolicyState::from_settings(&settings));
    let agent_settings = Arc::new(
        local_workspace_mcp_manager::settings::AgentSettingsController::new(
            dir.path().to_path_buf(),
            agent_policy.clone(),
        ),
    );
    let browser: Arc<dyn BrowserNativeCaller> = Arc::new(StubNativeBrowser);
    let capture_provider: Arc<dyn ScreenCaptureProvider> = Arc::new(FakeCaptureProvider);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let service = rmcp::transport::streamable_http_server::StreamableHttpService::new(
        {
            let core = core.clone();
            let agent_policy = agent_policy.clone();
            let agent_settings = agent_settings.clone();
            let browser = browser.clone();
            let capture_provider = capture_provider.clone();
            move || {
                Ok(local_workspace_mcp_manager::server::WorkspaceServer::new(
                    core.clone(),
                    agent_policy.clone(),
                    agent_settings.clone(),
                    browser.clone(),
                    capture_provider.clone(),
                ))
            }
        },
        session_manager,
        Default::default(),
    );
    // No production `mcp_router` here: it is typed to the stateless
    // NeverSessionManager stack. The legacy harness serves the rmcp service
    // directly so these tests exercise rmcp's own legacy session lifecycle.
    let app: axum::Router = axum::Router::new().nest_service("/mcp", service);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (port, core, dir)
}

/// Performs the legacy-lifecycle initialize handshake over raw HTTP and
/// returns the negotiated `Mcp-Session-Id`. Uses the exact request shape the
/// rmcp client transport sends, so the server routes it through the
/// session-mode POST path.
async fn legacy_initialize(
    http: &reqwest::Client,
    port: u16,
) -> Result<String, Box<dyn std::error::Error>> {
    let response = http
        .post(local_test_mcp_uri(port))
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "idle-test", "version": "0" }
                }
            })
            .to_string(),
        )
        .send()
        .await?;
    assert_eq!(response.status(), 200);
    let session_id = response
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("initialize must return a session id")
        .to_string();
    // completed handshake notification
    let response = http
        .post(local_test_mcp_uri(port))
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("mcp-session-id", &session_id)
        .header("mcp-protocol-version", "2025-06-18")
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            })
            .to_string(),
        )
        .send()
        .await?;
    assert_eq!(response.status(), 202);
    Ok(session_id)
}

/// One tools/list call on an established session; reports the HTTP status so
/// callers can assert 404 (session evicted) vs 200 (session alive).
async fn legacy_tools_list_status(http: &reqwest::Client, port: u16, session_id: &str) -> u16 {
    let response = http
        .post(local_test_mcp_uri(port))
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("mcp-session-id", session_id)
        .header("mcp-protocol-version", "2025-06-18")
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("tools/list request must be sendable");
    response.status().as_u16()
}

/// The bug, reproduced: with rmcp's default session config, a session idling
/// past the keep-alive window is evicted and later requests receive the
/// spec-mandated HTTP 404 — the transport-level event behind "Local_
/// Workspaces disappeared" in ChatGPT. Runs under a paused tokio clock with a
/// 200ms keep-alive, so the eviction fires deterministically without real
/// sleeping.
#[tokio::test(start_paused = true)]
async fn default_session_config_evicts_idle_session_with_404() {
    let http = reqwest::Client::new();
    let manager =
        rmcp::transport::streamable_http_server::session::local::LocalSessionManager::default();
    assert_eq!(
        manager.session_config.keep_alive,
        Some(std::time::Duration::from_secs(300)),
        "if this rmcp default ever changes, revisit server::session_manager()"
    );
    let (port, _core, _dir) = spawn_server_with_session_manager(std::sync::Arc::new(manager)).await;

    let session_id = legacy_initialize(&http, port).await.unwrap();
    assert_eq!(
        legacy_tools_list_status(&http, port, &session_id).await,
        200
    );

    // Idle past the configured keep-alive: advance the paused clock beyond
    // the 300s default. The session worker exits and unregisters the session.
    tokio::time::advance(std::time::Duration::from_secs(301)).await;
    // Give the eviction cleanup task (which closes the session after the
    // worker exits) a chance to run under the paused clock.
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;

    let status = legacy_tools_list_status(&http, port, &session_id).await;
    assert_eq!(
        status, 404,
        "default config must still reproduce the idle-eviction bug"
    );
}

/// Historical exclusion evidence (kept from the 0.2.0-era fix): a legacy-mode
/// server with `keep_alive = None` keeps an idle session callable far beyond
/// rmcp's 300s default eviction. Production no longer uses legacy sessions at
/// all (`legacy_session_mode=false` + `NeverSessionManager` — see
/// `production_transport_survives_idle_chat_turn_reconnect` for the stateless
/// equivalent), but this test documents that the rmcp idle-eviction 404 was a
/// real, independently reproducible server vulnerability, distinct from the
/// ChatGPT host-registry namespace drop.
#[tokio::test(start_paused = true)]
async fn keep_alive_none_legacy_manager_keeps_idle_session_alive() {
    let http = reqwest::Client::new();
    let mut manager =
        rmcp::transport::streamable_http_server::session::local::LocalSessionManager::default();
    manager.session_config.keep_alive = None;
    let (port, _core, _dir) = spawn_server_with_session_manager(Arc::new(manager)).await;

    let session_id = legacy_initialize(&http, port).await.unwrap();
    assert_eq!(
        legacy_tools_list_status(&http, port, &session_id).await,
        200
    );

    // Idle for over a day of conversation pauses — far past the old
    // 5-minute default. The session must remain callable.
    tokio::time::advance(std::time::Duration::from_secs(90_000)).await;
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;

    let status = legacy_tools_list_status(&http, port, &session_id).await;
    assert_eq!(
        status, 200,
        "idle session was evicted despite keep_alive = None"
    );
}

// ---- ChatGPT session-reset regression (msg2 namespace drop) ----
//
// ChatGPT's connector client does not persist MCP sessions; it re-initializes
// on every turn. Under rmcp's LEGACY session mode any request whose
// `Mcp-Session-Id` names an unknown session gets HTTP 404 — including
// `initialize` itself — which was the historical server-side trigger behind
// the msg2 namespace drop (fixed in 0.2.1 by stripping the header from
// initialize POSTs). The production architecture has since moved to fully
// stateless transport (`legacy_session_mode=false` + `NeverSessionManager`),
// which makes the entire session id lifecycle — minting, staleness, and the
// strip middleware that patched it — structurally impossible. This test
// proves the stateless endpoint ignores a stale session header outright: the
// request succeeds and the server never mints a session id for ChatGPT to
// cache and later carry back as stale.
#[tokio::test]
async fn stale_session_header_is_ignored_by_stateless_transport() {
    let http = reqwest::Client::new();
    let (port, _core, _dir, _ws_id) = spawn_server().await;

    // ChatGPT-style reset: initialize carrying an arbitrary dead session id.
    // (Sourced from a legacy-session server so the id is genuinely well-formed.)
    let dead_id = {
        let (legacy_port, _core, _dir) = spawn_server_with_session_manager(Arc::new(
            rmcp::transport::streamable_http_server::session::local::LocalSessionManager::default(),
        ))
        .await;
        let dead = legacy_initialize(&http, legacy_port).await.unwrap();
        let response = http
            .delete(local_test_mcp_uri(legacy_port))
            .header("mcp-session-id", &dead)
            .header("mcp-protocol-version", "2025-06-18")
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            202,
            "DELETE must terminate the legacy session"
        );
        dead
    };

    let response = http
        .post(local_test_mcp_uri(port))
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("mcp-session-id", &dead_id) // stale/dead id, must be ignored
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "reset-test", "version": "0" }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        200,
        "stateless transport must never 404 an initialize over a session header"
    );
    assert!(
        response.headers().get("mcp-session-id").is_none(),
        "stateless transport must not mint a session id"
    );

    // Ordinary requests still work on the same turn, still sessionless.
    let tools = http
        .post(local_test_mcp_uri(port))
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("mcp-protocol-version", "2025-06-18")
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list"
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(tools.status(), 200);
    assert!(tools.headers().get("mcp-session-id").is_none());
}
