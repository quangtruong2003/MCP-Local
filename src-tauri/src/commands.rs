//! Tauri IPC commands backing the manager UI.
//!
//! Workspace/security administrative mutations record best-effort UI audit
//! rows after the backend mutation succeeds. This is intentionally distinct
//! from MCP tool auditing, which is fail-closed before a tool response is
//! returned. Commands use stable JSON errors where applicable.

use serde::Serialize;
use tauri::{Manager, State};

use crate::{
    browser::runtime::RuntimeProvisionState,
    connection::{
        manager::{ConnectionError, ConnectionManager as TailscaleManager},
        state::ConnectionState,
        ConnectionStatus,
    },
    settings, AppState,
};
use lc_core::{audit, error::CoreError, models::AuditEvent, workspace_repo};

fn err_string(e: CoreError) -> String {
    serde_json::json!({
        "code": e.code.as_str(),
        "message": e.message,
        "detail": e.detail,
    })
    .to_string()
}

/// Serializes a [`ConnectionError`] into the same stable `{code,message}`
/// JSON shape the UI already parses. Never carries the capability token.
fn conn_err_string(e: ConnectionError) -> String {
    serde_json::json!({
        "code": e.code,
        "message": e.message,
    })
    .to_string()
}

fn settings_err(code: &str, message: impl std::fmt::Display) -> String {
    serde_json::json!({ "code": code, "message": message.to_string() }).to_string()
}

/// Validates a Tailscale Funnel hostname label: 1-63 characters, lowercase
/// ASCII letters / digits / hyphens only, starting and ending with a letter
/// or digit. On failure the error string uses the stable JSON shape with
/// code `HOSTNAME_INVALID`.
pub(crate) fn validate_hostname(hostname: &str) -> Result<(), String> {
    let valid = !hostname.is_empty()
        && hostname.len() <= 63
        && hostname
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && hostname
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && hostname
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    if valid {
        Ok(())
    } else {
        Err(settings_err(
            "HOSTNAME_INVALID",
            format!("invalid hostname '{hostname}': use 1-63 lowercase letters, digits, or hyphens, starting and ending with a letter or digit"),
        ))
    }
}

#[derive(Serialize)]
pub struct Status {
    pub port: u16,
    pub paused: bool,
}

/// Records a UI-source audit row; a failed audit write is logged loudly instead of
/// silently swallowed (the mutation itself has already succeeded and is returned).
fn audit_ui(
    db: &lc_core::db::Database,
    workspace_id: Option<&str>,
    op: &str,
    error_code: Option<&str>,
    path: Option<&str>,
    detail: Option<serde_json::Value>,
) {
    if let Err(e) = audit::record_simple(
        db,
        "ui",
        None,
        workspace_id,
        op,
        "allow",
        error_code,
        path,
        detail,
    ) {
        eprintln!("audit write failed for ui op {op}: {e}");
    }
}

#[tauri::command]
pub fn add_workspace(
    state: State<'_, AppState>,
    root_path: String,
    name: Option<String>,
    profile: Option<workspace_repo::PermissionProfile>,
) -> Result<lc_core::models::Workspace, String> {
    let profile=profile.unwrap_or(workspace_repo::PermissionProfile::ReadOnly);
    let canonical = dunce::canonicalize(&root_path).map_err(|e| {
        err_string(CoreError::new(
            lc_core::error::ErrorCode::InvalidArgument,
            format!("invalid path {root_path}: {e}"),
        ))
    })?;
    if !canonical.is_dir() {
        return Err(err_string(CoreError::new(
            lc_core::error::ErrorCode::InvalidArgument,
            format!("{root_path} is not a directory"),
        )));
    }
    let ws = workspace_repo::insert_with_profile(
        &state.core.db,
        &name.unwrap_or_else(|| {
            canonical.file_name().map_or_else(
                || canonical.display().to_string(),
                |f| f.to_string_lossy().into_owned(),
            )
        }),
        &canonical.display().to_string(),
        profile,
    )
    .map_err(err_string)?;
    audit_ui(
        &state.core.db,
        Some(&ws.id),
        "add_workspace",
        None,
        Some(&canonical.display().to_string()),
        Some(serde_json::json!({"profile":profile})),
    );
    Ok(ws)
}

#[tauri::command]
pub fn set_workspace_profile(state:State<'_,AppState>,id:String,profile:workspace_repo::PermissionProfile)->Result<(),String>{
    if state.core.unrestricted.get() {
        return Err(settings_err("UNRESTRICTED_ACTIVE","Disable global unrestricted access before applying workspace profiles."));
    }
    workspace_repo::apply_profile(&state.core.db,&id,profile).map_err(err_string)?;
    audit_ui(&state.core.db,Some(&id),"set_workspace_profile",None,None,Some(serde_json::json!({"profile":profile})));
    Ok(())
}

/// Lists mounted drive roots so the UI can grant a whole drive in one click.
#[tauri::command]
pub fn list_drives() -> Vec<String> {
    ('A'..='Z')
        .map(|letter| format!("{letter}:\\"))
        .filter(|root| std::path::Path::new(root).is_dir())
        .collect()
}

#[tauri::command]
pub fn list_workspaces(
    state: State<'_, AppState>,
) -> Result<Vec<lc_core::models::Workspace>, String> {
    workspace_repo::list_workspaces(&state.core.db).map_err(err_string)
}

#[tauri::command]
pub fn set_capabilities(
    state: State<'_, AppState>,
    id: String,
    can_read: bool,
    can_write: bool,
) -> Result<(), String> {
    workspace_repo::update_capabilities(&state.core.db, &id, can_read, can_write)
        .map_err(err_string)?;
    audit_ui(
        &state.core.db,
        Some(&id),
        "set_capabilities",
        None,
        None,
        None,
    );
    Ok(())
}

/// Toggles a workspace's execute permission and execution mode. Read/write
/// capabilities are untouched.
#[tauri::command]
pub fn set_execution_access(
    state: State<'_, AppState>,
    id: String,
    can_execute: bool,
    execution_mode: lc_core::models::ExecutionMode,
) -> Result<(), String> {
    lc_core::workspace_repo::update_execution_access(
        &state.core.db,
        &id,
        can_execute,
        execution_mode,
    )
    .map_err(err_string)?;
    audit_ui(
        &state.core.db,
        Some(&id),
        "set_execution_access",
        None,
        None,
        None,
    );
    Ok(())
}

/// Removes the workspace registration; the files on disk are untouched.
#[tauri::command]
pub fn remove_workspace(state: State<'_, AppState>, id: String) -> Result<(), String> {
    workspace_repo::delete_workspace(&state.core.db, &id).map_err(err_string)?;
    audit_ui(
        &state.core.db,
        Some(&id),
        "remove_workspace",
        None,
        None,
        None,
    );
    Ok(())
}

#[tauri::command]
pub async fn set_paused(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    paused: bool,
) -> Result<(), String> {
    let _operation=state.pause_operation.lock().await;
    state.core.pause.set(paused);
    if paused {state.mcp_diagnostics.computer.stop();}
    app.state::<TailscaleManager>().publish_status().await;
    crate::tray::update_paused(&app);
    state.browser.on_pause_changed(paused).await;
    audit_ui(
        &state.core.db,
        None,
        if paused { "pause" } else { "resume" },
        None,
        None,
        None,
    );
    use tauri::Emitter;
    app.emit("access-paused", state.core.pause.is_paused())
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn audit_history_page(state: State<'_,AppState>, upper_id: Option<i64>, before: Option<i64>, decision: Option<String>, query: String) -> Result<audit::AuditPage,String> {
    let core=state.core.clone();
    tauri::async_runtime::spawn_blocking(move || audit::history_page(&core.db,upper_id,before,decision.as_deref(),&query).map_err(err_string))
        .await.map_err(|_|settings_err("IO_ERROR","History query worker failed"))?
}

#[tauri::command]
pub fn recent_audit(state: State<'_, AppState>) -> Result<Vec<AuditEvent>, String> {
    audit::list_recent(&state.core.db, 100).map_err(err_string)
}

#[tauri::command]
pub fn server_status(state: State<'_, AppState>) -> Status {
    Status {
        port: state.port,
        paused: state.core.pause.is_paused(),
    }
}

/// Thin wrapper over the Tailscale [`TailscaleManager`]: current status.
/// Async commands taking `State<'_, _>` must return `Result`, hence the
/// infallible `Ok`.
#[tauri::command]
pub async fn connection_status(
    manager: State<'_, TailscaleManager>,
) -> Result<ConnectionStatus, String> {
    Ok(manager.status().await)
}

/// Starts the funnel connection via the new manager.
#[tauri::command]
pub async fn start_connection(
    manager: State<'_, TailscaleManager>,
) -> Result<ConnectionStatus, String> {
    manager.start().await.map_err(conn_err_string)
}

/// Stops the funnel connection via the new manager.
#[tauri::command]
pub async fn stop_connection(
    manager: State<'_, TailscaleManager>, state: State<'_, AppState>,
) -> Result<ConnectionStatus, String> {
    state.mcp_diagnostics.computer.stop();
    manager.stop().await.map_err(conn_err_string)
}

/// Stop then start: retries the funnel connection.
#[tauri::command]
pub async fn retry_connection(
    manager: State<'_, TailscaleManager>, state: State<'_, AppState>,
) -> Result<ConnectionStatus, String> {
    state.mcp_diagnostics.computer.stop();
    manager.retry().await.map_err(conn_err_string)
}

/// Rotates the capability secret (restarts when running). Never returns the token.
#[tauri::command]
pub async fn rotate_connection_url(
    manager: State<'_, TailscaleManager>, state: State<'_, AppState>,
) -> Result<ConnectionStatus, String> {
    state.mcp_diagnostics.computer.stop();
    manager.rotate_capability().await.map_err(conn_err_string)
}

/// Resets Tailscale identity: stops, optionally removes the Tailscale state
/// directory, rotates the capability secret, and restarts only if asked.
#[tauri::command]
pub async fn reset_tailscale_identity(
    remove_state_dir: bool,
    restart: bool,
    manager: State<'_, TailscaleManager>, state: State<'_, AppState>,
) -> Result<ConnectionStatus, String> {
    state.mcp_diagnostics.computer.stop();
    manager
        .reset_identity(remove_state_dir, restart)
        .await
        .map_err(conn_err_string)
}

/// The Tailscale state directory path, shown (elided) on the Settings page.
#[tauri::command]
pub async fn tailscale_state_dir(manager: State<'_, TailscaleManager>) -> Result<String, String> {
    Ok(manager.state_dir().await.to_string_lossy().to_string())
}

/// Redacted diagnostics report for the Settings page. Security invariants:
/// never contains the capability token, the full capability endpoint URL
/// (only its host FQDN), any Tailscale login auth URL, or file contents;
/// `recent_sidecar_logs` lines are pre-redacted by sidecar.rs.
#[derive(Serialize)]
pub struct DiagnosticsReport {
    pub app_version: &'static str,
    pub connection_state: String,
    pub local_port: u16,
    pub fqdn: Option<String>,
    pub paused: bool,
    pub workspace_count: usize,
    pub recent_sidecar_logs: Vec<String>,
    pub mcp_diagnostics: crate::mcp_diagnostics::McpDiagnosticsSnapshot,
}

/// FQDN only from states where it is present; never an endpoint URL.
fn safe_fqdn(state: &ConnectionState) -> Option<String> {
    match state {
        ConnectionState::Online { fqdn, .. } | ConnectionState::Verifying { fqdn } => {
            Some(fqdn.clone())
        }
        ConnectionState::Degraded { fqdn, .. } => fqdn.clone(),
        _ => None,
    }
}

/// Assembles the redacted diagnostics report.
#[tauri::command]
pub async fn connection_diagnostics(
    manager: State<'_, TailscaleManager>,
    state: State<'_, AppState>,
) -> Result<DiagnosticsReport, String> {
    let status = manager.status().await;
    let workspace_count = workspace_repo::list_workspaces(&state.core.db)
        .map_err(err_string)?
        .len();
    Ok(DiagnosticsReport {
        app_version: env!("CARGO_PKG_VERSION"),
        connection_state: status.state.state_tag().to_string(),
        local_port: status.local_port,
        fqdn: safe_fqdn(&status.state),
        paused: status.paused,
        workspace_count,
        recent_sidecar_logs: manager.diagnostics_snapshot().await,
        mcp_diagnostics: state.mcp_diagnostics.snapshot(),
    })
}

#[tauri::command]
pub fn active_execution_tasks(state:State<'_,AppState>)->crate::execution::tasks::TaskSnapshot {
    state.mcp_diagnostics.tasks.snapshot()
}

#[tauri::command]
pub fn cancel_execution_task(state:State<'_,AppState>,id:String)->crate::execution::tasks::CancelResult {
    let result=state.mcp_diagnostics.tasks.cancel(&id);
    if result==crate::execution::tasks::CancelResult::Requested {
        audit_ui(&state.core.db,None,"cancel_execution_task",None,None,Some(serde_json::json!({"task_id":id})));
    }
    result
}

#[tauri::command]
pub async fn usage_snapshot(state: State<'_, AppState>, hours: u32) -> Result<crate::usage::Snapshot, String> {
    state.mcp_diagnostics.usage.snapshot(hours).await
}

#[tauri::command]
pub async fn monitor_snapshot(state: State<'_, AppState>, hours: u32) -> Result<crate::usage::monitor::MonitorSnapshot, String> {
    state.mcp_diagnostics.usage.monitor_snapshot(hours).await
}

#[tauri::command]
pub async fn session_detail(state: State<'_, AppState>, id: String, before: Option<u64>) -> Result<crate::usage::monitor::SessionDetail, String> {
    state.mcp_diagnostics.usage.session_detail(id, before).await
}

#[tauri::command]
pub fn get_app_settings(app: tauri::AppHandle) -> Result<settings::AppSettings, String> {
    app.state::<AppState>().agent_settings.read().map_err(|e| settings_err("SETTINGS_INVALID", e.message))
}

/// Validates then persists application settings; rejects an invalid
/// `tailscale_hostname` before touching disk. After saving, runtime behavior
/// that follows these settings is synced (launch-at-login registration,
/// close-to-tray flag).
#[tauri::command]
pub async fn update_app_settings(
    app: tauri::AppHandle,
    patch: settings::DesktopSettingsPatch,
) -> Result<settings::AppSettings, String> {
    if let Some(hostname)=&patch.tailscale_hostname { validate_hostname(hostname)?; }
    let state = app.state::<AppState>();
    let _operation=state.settings_operation.lock().await;
    let previous_scope=state.agent_policy.snapshot().capture_scope;
    let settings=state.agent_settings.patch_desktop(patch,|previous,next|{
        if previous.launch_on_startup!=next.launch_on_startup {
            sync_launch_on_startup(&app,next.launch_on_startup).map_err(|e|CoreError::new(lc_core::error::ErrorCode::IoError,e))?;
        }
        Ok(())
    }).map_err(|e|settings_err("SETTINGS_SAVE_FAILED",e.message))?;
    // Revocation must not wait for asynchronous browser cleanup.
    state.core.unrestricted.set(settings.unrestricted_access);
    if !settings.screen_capture_enabled || previous_scope != settings.capture_scope {state.mcp_diagnostics.computer.stop();}
    use std::sync::atomic::Ordering;
    app.state::<crate::UiFlags>().close_to_tray.store(settings.close_to_tray,Ordering::Relaxed);
    // Disabling Browser Automation stops the native HTTP service; enabling
    // is lazy and provisions nothing here.
    state
        .browser
        .apply_settings(crate::browser::types::BrowserRuntimeSettings::from(
            &settings,
        ))
        .await;

    // An MCP privacy patch may have landed while browser cleanup awaited.
    get_app_settings(app.clone())
}

/// Aligns the OS launch-at-login registration with the saved preference.
fn sync_launch_on_startup(app: &tauri::AppHandle, want: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt as _;
    let auto = app.autolaunch();
    let have = auto
        .is_enabled()
        .map_err(|e| settings_err("AUTOSTART_FAILED", e))?;
    if want && !have {
        auto.enable()
            .map_err(|e| settings_err("AUTOSTART_FAILED", e))
    } else if !want && have {
        auto.disable()
            .map_err(|e| settings_err("AUTOSTART_FAILED", e))
    } else {
        Ok(())
    }
}

/// Truthful capability flags for the Lightpanda runtime: the full native MCP
/// tool surface over private HTTP works; visual/rendering features fail
/// closed.
#[derive(Serialize)]
pub struct BrowserRuntimeCapabilities {
    pub native_mcp: bool,
    pub native_http_sessions: bool,
    pub full_native_tool_parity: bool,
    pub visual_rendering: bool,
    pub screenshots: bool,
}

/// Redacted browser runtime diagnostics for the Settings page (mirrors the
/// `BrowserRuntimeStatus` TypeScript type). Security invariants: never
/// contains the loopback port, session IDs, active URLs/titles, history,
/// cookies, PandaScript contents, or absolute host paths; only provision
/// state, the pinned Lightpanda version, native contract facts, and boolean
/// flags.
#[derive(Serialize)]
pub struct BrowserRuntimeStatus {
    pub enabled: bool,
    pub running: bool,
    pub backend: &'static str,
    pub transport: &'static str,
    pub runtime_state: RuntimeProvisionState,
    pub lightpanda_version: Option<String>,
    pub native_tool_count: usize,
    pub contract_verified: bool,
    pub wsl_installed: bool,
    pub distro_ready: bool,
    pub reboot_required: bool,
    pub repair_required: bool,
    pub capabilities: BrowserRuntimeCapabilities,
}

/// Boolean provision flags derived purely from the persisted runtime state.
/// Never spawns a process, so opening Settings stays side-effect free.
struct ProvisionFlags {
    wsl_installed: bool,
    distro_ready: bool,
    reboot_required: bool,
    repair_required: bool,
}

fn provision_flags(state: RuntimeProvisionState) -> ProvisionFlags {
    use RuntimeProvisionState as S;
    ProvisionFlags {
        wsl_installed: matches!(
            state,
            S::RebootRequired
                | S::DistroInstallRequired
                | S::InstallingDistro
                | S::LightpandaInstallRequired
                | S::InstallingLightpanda
                | S::VerifyingRuntime
                | S::Ready
                | S::RepairRequired
        ),
        distro_ready: state == S::Ready,
        reboot_required: state == S::RebootRequired,
        repair_required: state == S::RepairRequired,
    }
}

/// Assembles the redacted runtime status from the native service state and
/// the persisted provisioner state. Read-only: never starts the service, so
/// opening Settings stays side-effect free.
async fn build_browser_runtime_status(state: &AppState) -> BrowserRuntimeStatus {
    let session = state.browser.status().await;
    let snapshot = state.browser_runtime_manager.state_snapshot();
    let runtime_state = snapshot
        .as_ref()
        .map(|s| s.state)
        .unwrap_or(RuntimeProvisionState::Uninitialized);
    let lightpanda_version = snapshot
        .as_ref()
        .and_then(|s| s.lightpanda_version.clone())
        .unwrap_or_else(|| {
            state
                .browser_runtime_manager
                .manifest()
                .lightpanda_version
                .clone()
        });
    let flags = provision_flags(runtime_state);
    BrowserRuntimeStatus {
        enabled: session.enabled,
        running: session.running,
        backend: "lightpanda",
        transport: "private_http",
        runtime_state,
        lightpanda_version: Some(lightpanda_version),
        native_tool_count: session.native_tool_count,
        contract_verified: session.contract_verified,
        wsl_installed: flags.wsl_installed,
        distro_ready: flags.distro_ready,
        reboot_required: flags.reboot_required,
        repair_required: flags.repair_required,
        capabilities: BrowserRuntimeCapabilities {
            native_mcp: true,
            native_http_sessions: true,
            // Full parity is a fact only after the pinned contract has been
            // verified against the running server.
            full_native_tool_parity: session.contract_verified,
            visual_rendering: false,
            screenshots: false,
        },
    }
}

/// Redacted browser runtime diagnostics. Reads only in-memory and persisted
/// provisioner state; never starts downloads, provisioning, or a browser.
#[tauri::command]
pub async fn browser_runtime_status(
    state: State<'_, AppState>,
) -> Result<BrowserRuntimeStatus, String> {
    Ok(build_browser_runtime_status(&state).await)
}

/// Desktop-only runtime setup/resume: runs the idempotent provisioner and
/// returns fresh redacted status. Never exposed as an MCP tool.
#[tauri::command]
pub async fn setup_browser_runtime(
    state: State<'_, AppState>,
) -> Result<BrowserRuntimeStatus, String> {
    state
        .browser_runtime_manager
        .ensure_runtime()
        .await
        .map_err(err_string)?;
    audit_ui(
        &state.core.db,
        None,
        "setup_browser_runtime",
        None,
        None,
        None,
    );
    Ok(build_browser_runtime_status(&state).await)
}

/// Desktop-only runtime repair: revalidates and replaces only app-owned
/// runtime files, then returns fresh redacted status.
#[tauri::command]
pub async fn repair_browser_runtime(
    state: State<'_, AppState>,
) -> Result<BrowserRuntimeStatus, String> {
    repair_browser_runtime_inner(&state).await
}

/// Stops the native HTTP service first so repair never replaces runtime
/// files underneath an active Lightpanda process. Repair leaves the service
/// stopped; the next native browser call lazily starts a fresh verified
/// server.
async fn repair_browser_runtime_inner(state: &AppState) -> Result<BrowserRuntimeStatus, String> {
    state.browser.stop().await;
    state
        .browser_runtime_manager
        .repair_runtime()
        .await
        .map_err(err_string)?;
    audit_ui(
        &state.core.db,
        None,
        "repair_browser_runtime",
        None,
        None,
        None,
    );
    Ok(build_browser_runtime_status(state).await)
}

/// Desktop-only Reset Browser Data: stops the native HTTP service, then
/// removes only the owned WSL profile/cookies/cache/artifacts. Never removes
/// the distro or the Lightpanda binary.
#[tauri::command]
pub async fn reset_browser_data(
    state: State<'_, AppState>,
) -> Result<BrowserRuntimeStatus, String> {
    reset_browser_data_inner(&state).await
}

async fn reset_browser_data_inner(state: &AppState) -> Result<BrowserRuntimeStatus, String> {
    state.browser.stop().await;
    state
        .browser_runtime_manager
        .reset_browser_data()
        .await
        .map_err(err_string)?;
    audit_ui(&state.core.db, None, "reset_browser_data", None, None, None);
    Ok(build_browser_runtime_status(state).await)
}

/// Desktop-only Remove Browser Runtime: stops the native HTTP service, then
/// unregisters the owned distro and deletes app-owned runtime directories
/// only after full ownership verification. The Browser Automation toggle is
/// preserved; the next browser use provisions again.
#[tauri::command]
pub async fn remove_browser_runtime(
    state: State<'_, AppState>,
) -> Result<BrowserRuntimeStatus, String> {
    remove_browser_runtime_inner(&state).await
}

async fn remove_browser_runtime_inner(state: &AppState) -> Result<BrowserRuntimeStatus, String> {
    state.browser.stop().await;
    state
        .browser_runtime_manager
        .remove_runtime()
        .await
        .map_err(err_string)?;
    audit_ui(
        &state.core.db,
        None,
        "remove_browser_runtime",
        None,
        None,
        None,
    );
    Ok(build_browser_runtime_status(state).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_hostname_accepts_valid_labels() {
        for ok in [
            "local-workspace-mcp",
            "a",
            "0",
            "abc123",
            "a-b-c",
            "1machine2",
            &"x".repeat(63),
        ] {
            assert!(validate_hostname(ok).is_ok(), "'{ok}' should be valid");
        }
    }

    #[test]
    fn validate_hostname_rejects_empty() {
        let err = validate_hostname("").unwrap_err();
        assert!(err.contains("HOSTNAME_INVALID"));
        let parsed: serde_json::Value = serde_json::from_str(&err).unwrap();
        assert_eq!(parsed["code"], "HOSTNAME_INVALID");
    }

    #[test]
    fn validate_hostname_rejects_over_63_chars() {
        assert!(validate_hostname(&"x".repeat(64)).is_err());
    }

    #[test]
    fn validate_hostname_rejects_uppercase() {
        assert!(validate_hostname("Local-Workspace").is_err());
    }

    #[test]
    fn validate_hostname_rejects_leading_and_trailing_hyphen() {
        assert!(validate_hostname("-lead").is_err());
        assert!(validate_hostname("trail-").is_err());
    }

    #[test]
    fn validate_hostname_rejects_underscore() {
        assert!(validate_hostname("under_score").is_err());
    }

    #[test]
    fn validate_hostname_rejects_spaces() {
        assert!(validate_hostname("has space").is_err());
    }

    #[test]
    fn conn_error_serializes_to_stable_code_message_shape() {
        let e = ConnectionError {
            code: "SIDECAR_NOT_FOUND".into(),
            message: "sidecar binary missing".into(),
        };
        let parsed: serde_json::Value = serde_json::from_str(&conn_err_string(e)).unwrap();
        let obj = parsed.as_object().unwrap();
        assert_eq!(obj.len(), 2, "shape must be exactly {{code,message}}");
        assert_eq!(parsed["code"], "SIDECAR_NOT_FOUND");
        assert_eq!(parsed["message"], "sidecar binary missing");
    }

    #[test]
    fn provision_flags_track_persisted_state_without_side_effects() {
        let ready = provision_flags(RuntimeProvisionState::Ready);
        assert!(ready.wsl_installed);
        assert!(ready.distro_ready);
        assert!(!ready.reboot_required);
        assert!(!ready.repair_required);

        let reboot = provision_flags(RuntimeProvisionState::RebootRequired);
        assert!(reboot.wsl_installed);
        assert!(!reboot.distro_ready);
        assert!(reboot.reboot_required);

        let repair = provision_flags(RuntimeProvisionState::RepairRequired);
        assert!(repair.wsl_installed);
        assert!(!repair.distro_ready);
        assert!(repair.repair_required);

        for state in [
            RuntimeProvisionState::Uninitialized,
            RuntimeProvisionState::CheckingHost,
            RuntimeProvisionState::WslInstallRequired,
            RuntimeProvisionState::InstallingWsl,
            RuntimeProvisionState::UnsupportedHost,
        ] {
            let flags = provision_flags(state);
            assert!(!flags.wsl_installed, "{state:?}");
            assert!(!flags.distro_ready, "{state:?}");
            assert!(!flags.reboot_required, "{state:?}");
            assert!(!flags.repair_required, "{state:?}");
        }
    }

    #[test]
    fn runtime_status_serialization_is_redacted_and_fixed_shape() {
        let status = BrowserRuntimeStatus {
            enabled: true,
            running: true,
            backend: "lightpanda",
            transport: "private_http",
            runtime_state: RuntimeProvisionState::Ready,
            lightpanda_version: Some("0.3.7".into()),
            native_tool_count: 31,
            contract_verified: true,
            wsl_installed: true,
            distro_ready: true,
            reboot_required: false,
            repair_required: false,
            capabilities: BrowserRuntimeCapabilities {
                native_mcp: true,
                native_http_sessions: true,
                full_native_tool_parity: true,
                visual_rendering: false,
                screenshots: false,
            },
        };
        let json = serde_json::to_string(&status).unwrap();
        // Exact key whitelists prove no loopback port, URL, session ID,
        // cookie, PandaScript content/path, or absolute runtime path field
        // can ever be serialized.
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let keys: std::collections::BTreeSet<String> =
            parsed.as_object().unwrap().keys().cloned().collect();
        let expected: std::collections::BTreeSet<String> = [
            "backend",
            "capabilities",
            "contract_verified",
            "distro_ready",
            "enabled",
            "lightpanda_version",
            "native_tool_count",
            "reboot_required",
            "repair_required",
            "running",
            "runtime_state",
            "transport",
            "wsl_installed",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(keys, expected);
        let cap_keys: std::collections::BTreeSet<String> = parsed["capabilities"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let expected_caps: std::collections::BTreeSet<String> = [
            "full_native_tool_parity",
            "native_http_sessions",
            "native_mcp",
            "screenshots",
            "visual_rendering",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(cap_keys, expected_caps);
        assert_eq!(parsed["native_tool_count"], 31);
        assert_eq!(parsed["transport"], "private_http");
        for forbidden in [
            "127.0.0.1",
            "localhost",
            "http://",
            "cookie",
            "pandascript",
            "c:\\",
            "/home/",
        ] {
            assert!(
                !json.to_ascii_lowercase().contains(forbidden),
                "runtime status leaks '{forbidden}': {json}"
            );
        }
    }

    // ------------------------------------------------------------------
    // Native lifecycle harness: a real LightpandaNativeService with a
    // recording runtime gate, plus a runtime manager whose scripted WSL
    // runner records the first provisioning touch and then refuses it.
    // This makes the stop-before-mutate ordering observable without a
    // Windows host.
    // ------------------------------------------------------------------

    use crate::browser::{
        lightpanda::{
            LightpandaNativeService, NativeRuntimeGate, NativeServerLauncher, SpawnedNativeServer,
        },
        runtime::{
            BrowserRuntimeManager, RuntimeContractVerifier, RuntimeDownloader, RuntimeManifest,
            RuntimeStateFile, RUNTIME_STATE_FILE,
        },
        types::BrowserRuntimeSettings,
        wsl::{ManagedDistroIdentity, WslCommand, WslCommandOutput, WslCommandRunner},
    };
    use std::sync::Arc;

    #[derive(Default)]
    struct LifecycleEvents(std::sync::Mutex<Vec<&'static str>>);

    struct RecordingGate {
        events: Arc<LifecycleEvents>,
    }

    #[async_trait::async_trait]
    impl NativeRuntimeGate for RecordingGate {
        async fn ensure_ready(&self) -> Result<String, CoreError> {
            self.events.0.lock().unwrap().push("gate_ensure_ready");
            Ok("test-distro".to_string())
        }

        async fn stop_server(&self, _distro_name: &str) -> Result<(), CoreError> {
            self.events.0.lock().unwrap().push("service_stop");
            Ok(())
        }
    }

    struct RefusingLauncher;

    #[async_trait::async_trait]
    impl NativeServerLauncher for RefusingLauncher {
        async fn spawn(
            &self,
            _distro_name: &str,
            _port: u16,
        ) -> Result<SpawnedNativeServer, CoreError> {
            Err(CoreError::new(
                lc_core::error::ErrorCode::BrowserStartFailed,
                "test launcher never spawns",
            ))
        }
    }

    struct RecordingRunner {
        events: Arc<LifecycleEvents>,
    }

    #[async_trait::async_trait]
    impl WslCommandRunner for RecordingRunner {
        async fn run(&self, _request: WslCommand) -> Result<WslCommandOutput, CoreError> {
            self.events.0.lock().unwrap().push("runtime_op");
            Err(CoreError::new(
                lc_core::error::ErrorCode::BrowserWslUnavailable,
                "test runner refuses wsl calls",
            ))
        }

        fn launch_elevated_install(&self) -> Result<(), CoreError> {
            Err(CoreError::new(
                lc_core::error::ErrorCode::BrowserWslUnavailable,
                "test runner refuses elevated install",
            ))
        }
    }

    struct RefusingDownloader;

    #[async_trait::async_trait]
    impl RuntimeDownloader for RefusingDownloader {
        async fn download_verified(
            &self,
            _url: &str,
            _dest: &std::path::Path,
            _expected_sha256: &str,
        ) -> Result<(), CoreError> {
            Err(CoreError::new(
                lc_core::error::ErrorCode::BrowserRuntimeDownloadFailed,
                "test downloader never downloads",
            ))
        }
    }

    struct RefusingVerifier;

    #[async_trait::async_trait]
    impl RuntimeContractVerifier for RefusingVerifier {
        async fn verify(&self, _distro_name: &str) -> Result<(), CoreError> {
            Err(CoreError::new(
                lc_core::error::ErrorCode::BrowserProtocolError,
                "test verifier never verifies",
            ))
        }
    }

    struct LifecycleHarness {
        state: AppState,
        events: Arc<LifecycleEvents>,
        service: Arc<LightpandaNativeService>,
        _dir: tempfile::TempDir,
    }

    fn test_manifest() -> RuntimeManifest {
        RuntimeManifest::from_json_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/resources/lightpanda-runtime-manifest.json"
        )))
        .expect("bundled manifest parses")
    }

    fn seed_provisioned_state(root: &std::path::Path) {
        let wsl_dir = root.join("wsl");
        std::fs::create_dir_all(&wsl_dir).unwrap();
        let state = RuntimeStateFile {
            state: RuntimeProvisionState::Ready,
            install_id: "abcd1234".into(),
            distro: Some(ManagedDistroIdentity {
                distro_name: "test-distro".into(),
                install_id: "abcd1234".into(),
                install_dir: wsl_dir.join("test-distro"),
            }),
            distro_image_version: None,
            lightpanda_version: Some("0.3.7".into()),
            reason: None,
        };
        std::fs::write(
            wsl_dir.join(RUNTIME_STATE_FILE),
            serde_json::to_vec_pretty(&state).unwrap(),
        )
        .unwrap();
    }

    async fn lifecycle_harness(seed_distro: bool, running: bool) -> LifecycleHarness {
        let dir = tempfile::tempdir().unwrap();
        if seed_distro {
            seed_provisioned_state(dir.path());
        }
        let events = Arc::new(LifecycleEvents::default());
        let core = Arc::new(lc_core::CoreServices::open(&dir.path().join("test.db")).unwrap());
        let app_settings = settings::AppSettings {
            browser_automation_enabled: true,
            ..settings::AppSettings::default()
        };
        let agent_policy = Arc::new(settings::AgentPolicyState::from_settings(&app_settings));
        let agent_settings = Arc::new(settings::AgentSettingsController::new(
            dir.path().to_path_buf(),
            agent_policy.clone(),
        ));
        let runtime = BrowserRuntimeManager::new(
            Arc::new(RecordingRunner {
                events: events.clone(),
            }),
            Arc::new(RefusingDownloader),
            Arc::new(RefusingVerifier),
            test_manifest(),
            dir.path().to_path_buf(),
        );
        let service = LightpandaNativeService::new(
            Arc::new(RecordingGate {
                events: events.clone(),
            }),
            Arc::new(RefusingLauncher),
            BrowserRuntimeSettings::from(&app_settings),
        );
        if running {
            service.seed_test_instance("test-distro").await;
        }
        LifecycleHarness {
            state: AppState {
                core,
                pause_operation: tokio::sync::Mutex::new(()),
                settings_operation: tokio::sync::Mutex::new(()),
                update_operation: tokio::sync::Mutex::new(()),
                port: 0,
                agent_policy,
                agent_settings,
                mcp_diagnostics: Arc::new(crate::mcp_diagnostics::McpDiagnostics::new()),
                browser: service.clone(),
                browser_runtime_manager: runtime,
            },
            events,
            service,
            _dir: dir,
        }
    }

    fn assert_stopped_before_runtime_op(events: &LifecycleEvents) {
        let log = events.0.lock().unwrap();
        let stop = log
            .iter()
            .position(|e| *e == "service_stop")
            .expect("native service stop recorded");
        let op = log
            .iter()
            .position(|e| *e == "runtime_op")
            .expect("runtime mutation attempted");
        assert!(
            stop < op,
            "service must stop before runtime mutation: {log:?}"
        );
    }

    #[tokio::test]
    async fn repair_browser_runtime_stops_service_before_repair() {
        let h = lifecycle_harness(false, true).await;
        assert!(repair_browser_runtime_inner(&h.state).await.is_err());
        assert_stopped_before_runtime_op(&h.events);
    }

    #[tokio::test]
    async fn reset_browser_data_stops_service_before_reset() {
        let h = lifecycle_harness(true, true).await;
        assert!(reset_browser_data_inner(&h.state).await.is_err());
        assert_stopped_before_runtime_op(&h.events);
    }

    #[tokio::test]
    async fn remove_browser_runtime_stops_service_before_unregister() {
        let h = lifecycle_harness(true, true).await;
        assert!(remove_browser_runtime_inner(&h.state).await.is_err());
        assert_stopped_before_runtime_op(&h.events);
    }

    #[tokio::test]
    async fn browser_runtime_status_never_starts_service() {
        let h = lifecycle_harness(true, false).await;
        let status = build_browser_runtime_status(&h.state).await;
        assert!(!status.running);
        assert!(!status.contract_verified);
        assert_eq!(status.native_tool_count, 0);
        assert!(!h.service.status().await.running);
        assert!(
            h.events.0.lock().unwrap().is_empty(),
            "status must be side-effect free"
        );
    }

    #[tokio::test]
    async fn runtime_status_reflects_verified_native_service() {
        let h = lifecycle_harness(true, true).await;
        let status = build_browser_runtime_status(&h.state).await;
        assert!(status.enabled);
        assert!(status.running);
        assert_eq!(status.backend, "lightpanda");
        assert_eq!(status.transport, "private_http");
        assert_eq!(status.runtime_state, RuntimeProvisionState::Ready);
        assert_eq!(status.lightpanda_version.as_deref(), Some("0.3.7"));
        assert_eq!(status.native_tool_count, 31);
        assert!(status.contract_verified);
        assert!(status.wsl_installed);
        assert!(status.distro_ready);
        assert!(!status.reboot_required);
        assert!(!status.repair_required);
        assert!(status.capabilities.native_mcp);
        assert!(status.capabilities.native_http_sessions);
        assert!(status.capabilities.full_native_tool_parity);
        assert!(!status.capabilities.visual_rendering);
        assert!(!status.capabilities.screenshots);
        assert!(
            h.events.0.lock().unwrap().is_empty(),
            "building status must not touch the runtime"
        );
    }
}


// Computer control privileges are ephemeral and only desktop IPC can grant
// them. The all-windows sentinel enables standing permission, not global input.
// Never expose start/list/preview administrative operations as MCP tools.
#[tauri::command]
pub fn computer_status(state:State<'_,AppState>)->crate::computer_use::Status{
    if state.core.pause.is_paused()||!state.agent_policy.snapshot().screen_capture_enabled{state.mcp_diagnostics.computer.stop();}
    state.mcp_diagnostics.computer.status()
}
#[tauri::command]
pub async fn computer_list_windows(state:State<'_,AppState>)->Result<Vec<crate::screen_capture::CaptureTarget>,String>{
    let (d,c,p)=(state.mcp_diagnostics.clone(),state.core.clone(),state.agent_policy.clone());
    tokio::task::spawn_blocking(move||d.computer.list_windows(&c,&p)).await.map_err(|e|e.to_string())?.map_err(err_string)
}
#[tauri::command]
pub async fn computer_start_session(state:State<'_,AppState>,manager:State<'_,TailscaleManager>,target_id:String)->Result<crate::computer_use::Status,String>{
    let (d,c,p)=(state.mcp_diagnostics.clone(),state.core.clone(),state.agent_policy.clone());
    let generation=d.computer.generation();
    if !matches!(manager.status().await.state,ConnectionState::Online{..}){return Err(settings_err("COMPUTER_USE_DENIED","Connect MCP before approving a session"));}
    tokio::task::spawn_blocking(move||if target_id=="all-windows" {d.computer.enable_full(&c,&p,generation)}else{d.computer.start(&c,&p,&target_id,generation)}).await.map_err(|e|e.to_string())?.map_err(err_string)
}
// This is a desktop UI action, not an MCP tool. It never grants permission
// and activates only the still-current selection shown in Settings.
#[tauri::command]
pub async fn computer_activate_target(state:State<'_,AppState>,manager:State<'_,TailscaleManager>,activation_id:String)->Result<crate::computer_use::Status,String>{
    let (d,c,p)=(state.mcp_diagnostics.clone(),state.core.clone(),state.agent_policy.clone());
    if !matches!(manager.status().await.state,ConnectionState::Online{..}){return Err(settings_err("COMPUTER_USE_DENIED","Connect MCP before activating a target"));}
    tokio::task::spawn_blocking(move||d.computer.activate_local(&c,&p,&activation_id)).await.map_err(|e|e.to_string())?.map_err(err_string)
}
#[tauri::command]
pub fn computer_stop_session(state:State<'_,AppState>)->crate::computer_use::Status{
    state.mcp_diagnostics.computer.stop();
    audit_ui(&state.core.db,None,"computer_session_stop",None,None,None);
    state.mcp_diagnostics.computer.status()
}
#[tauri::command]
pub fn computer_preview(state:State<'_,AppState>,observation_id:String)->Option<String>{
    if state.core.pause.is_paused()||!state.agent_policy.snapshot().screen_capture_enabled{state.mcp_diagnostics.computer.stop();return None;}
    state.mcp_diagnostics.computer.preview(&observation_id)
}

#[tauri::command]
pub fn app_version() -> String {
    crate::updater::current_version().to_string()
}

#[tauri::command]
pub async fn check_for_update() -> Result<crate::updater::UpdateInfo, String> {
    crate::updater::check_for_update()
        .await
        .map_err(|e| e.to_ipc_string())
}

#[tauri::command]
pub async fn install_update(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    expected_tag: Option<String>,
) -> Result<crate::updater::InstallUpdateResult, String> {
    use tauri::Emitter;

    let _guard = state.update_operation.try_lock().map_err(|_| {
        crate::updater::UpdaterError::new(
            "UPDATE_IN_PROGRESS",
            "An app update download or installation is already in progress.",
        )
        .to_ipc_string()
    })?;

    let updates_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| {
            crate::updater::UpdaterError::new(
                "IO_ERROR",
                format!("Could not locate app data directory: {e}"),
            )
            .to_ipc_string()
        })?
        .join("updates");

    let emit_app = app.clone();
    let result = crate::updater::download_and_install_update(
        expected_tag,
        &updates_dir,
        move |progress| {
            let _ = emit_app.emit("update-progress", progress);
        },
    )
    .await
    .map_err(|e| e.to_ipc_string())?;

    audit_ui(
        &state.core.db,
        None,
        "app_update_install",
        None,
        Some(&result.installer_name),
        Some(serde_json::json!({
            "version": result.version,
            "release_tag": result.release_tag,
            "sha256_verified": result.sha256_verified,
        })),
    );

    // Give the IPC response a brief moment to settle in the frontend before
    // exiting cleanly (which triggers ExitRequested teardown so NSIS can
    // replace the running executable without file locks).
    let exit_app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        exit_app.exit(0);
    });

    Ok(result)
}
