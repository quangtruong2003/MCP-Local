mod agent_skills;
pub mod computer_use;
#[cfg(windows)] mod computer_native;
pub mod browser;
mod commands;
pub mod connection;
mod execution;
pub mod mcp_diagnostics;
pub use mcp_usage as usage;
mod process_job;
mod monitoring;
pub mod screen_capture;
pub mod secret_store;
pub mod server;
pub mod settings;
pub mod tray;
pub mod updater;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::Manager;

pub struct AppState {
    pub core: Arc<lc_core::CoreServices>,
    pub pause_operation: tokio::sync::Mutex<()>,
    pub settings_operation: tokio::sync::Mutex<()>,
    pub update_operation: tokio::sync::Mutex<()>,
    pub port: u16,
    pub agent_policy: Arc<settings::AgentPolicyState>,
    pub agent_settings: Arc<settings::AgentSettingsController>,
    pub mcp_diagnostics: Arc<mcp_diagnostics::McpDiagnostics>,
    pub browser: Arc<browser::lightpanda::LightpandaNativeService>,
    /// Typed WSL2/Lightpanda runtime provisioner. Construction is lazy and
    /// never downloads/installs; only session startup or explicit setup /
    /// repair commands drive provisioning.
    pub browser_runtime_manager: Arc<browser::runtime::BrowserRuntimeManager>,
}

/// Runtime UI behavior flags mirrored from [`settings::AppSettings`] so the
/// window-close handler can read them without touching disk.
pub struct UiFlags {
    pub close_to_tray: AtomicBool,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Single instance: a second launch focuses the running window instead
        // of failing to bind the same MCP port.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let core = Arc::new(
                lc_core::CoreServices::open(&dir.join("manager.db")).map_err(|e| e.to_string())?,
            );
            let audit_app = app.handle().clone();
            core.db
                .set_audit_listener(Arc::new(move |event: &lc_core::models::AuditEvent| {
                    use tauri::Emitter;
                    if let Err(error) = audit_app.emit("audit-recorded", event) {
                        eprintln!("audit event emit failed: {error}");
                    }
                }));
            // One-time migration from the MVP plaintext tunnel_api_key. Only
            // rewrite settings.json after the OS credential write succeeds.
            let loaded = settings::load(&dir).unwrap_or_else(|e| {
                eprintln!("settings load failed: {e}");
                settings::LoadedSettings {
                    settings: settings::ConnectionSettings::default(),
                    legacy_runtime_key: None,
                }
            });
            if let Some(legacy_key) = loaded.legacy_runtime_key.as_deref() {
                match secret_store::SecretStore::system().save(Some(legacy_key), None) {
                    Ok(()) => {
                        if let Err(e) = settings::save(&dir, &loaded.settings) {
                            eprintln!("failed to remove legacy plaintext key: {e}");
                        }
                    }
                    Err(e) => eprintln!("legacy key migration failed: {e}"),
                }
            }

            // Load the current application policy before exposing the MCP
            // endpoint so the very first request sees the persisted Agent and
            // Browser Automation settings rather than transient defaults.
            let app_settings = settings::load_app_settings(&dir).unwrap_or_else(|e| {
                eprintln!("app settings load failed: {e}");
                settings::AppSettings::default()
            });
            let agent_policy = Arc::new(settings::AgentPolicyState::from_settings(&app_settings));
            let agent_settings = Arc::new(settings::AgentSettingsController::new(
                dir.clone(),
                agent_policy.clone(),
            ));

            // Typed Lightpanda/WSL runtime provisioner. Reads the pinned,
            // immutable runtime manifest but does NOT provision here; that is
            // deferred to session startup / explicit setup commands so opening
            // Settings never triggers a download or install.
            let resource_manifest = app
                .path()
                .resource_dir()?
                .join("resources")
                .join("lightpanda-runtime-manifest.json");
            let development_manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .join("lightpanda-runtime-manifest.json");
            let manifest_path = if resource_manifest.is_file() {
                resource_manifest
            } else {
                development_manifest
            };
            let manifest_json =
                std::fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?;
            let browser_runtime_manager =
                browser::runtime::BrowserRuntimeManager::production(&manifest_json)
                    .map_err(|e| e.to_string())?;

            // Single native Lightpanda MCP service backing the public
            // browser_lightpanda_* tools and the desktop lifecycle commands.
            // The runtime gate reuses the provisioning manager; the launcher
            // owns the private HTTP server child inside the managed distro.
            let native_runtime_gate = Arc::new(browser::lightpanda::NativeRuntimeManagerGate::new(
                browser_runtime_manager.clone(),
            ));
            let native_launcher = Arc::new(browser::lightpanda::WslNativeServerLauncher::new(
                std::path::PathBuf::from("wsl.exe"),
            ));
            let browser = browser::lightpanda::LightpandaNativeService::new(
                native_runtime_gate,
                native_launcher,
                browser::types::BrowserRuntimeSettings::from(&app_settings),
            );

            let mcp_diagnostics = Arc::new(mcp_diagnostics::McpDiagnostics::new());
            // Preserve the legacy diagnostic file; only new v2 logs rotate.
            mcp_diagnostics.set_log_file(dir.join("mcp_diagnostics.v2.jsonl"));
            if let Err(error) = mcp_diagnostics.usage.start(dir.join("mcp_usage.sqlite3")) {
                eprintln!("Usage analytics unavailable: {error}");
            }
            let port = tauri::async_runtime::block_on(server::serve(
                core.clone(),
                agent_policy.clone(),
                agent_settings.clone(),
                browser.clone(),
                mcp_diagnostics.clone(),
            ))?;
            app.manage(AppState {
                core: core.clone(),
                pause_operation: tokio::sync::Mutex::new(()),
                settings_operation: tokio::sync::Mutex::new(()),
                update_operation: tokio::sync::Mutex::new(()),
                port,
                agent_policy: agent_policy.clone(),
                agent_settings,
                mcp_diagnostics: mcp_diagnostics.clone(),
                browser,
                browser_runtime_manager,
            });
            println!("MCP server: http://127.0.0.1:{port}/mcp");

            app.manage(UiFlags {
                close_to_tray: AtomicBool::new(app_settings.close_to_tray),
            });
            app.manage(tray::MainWindowHealth::default());
            // Mirror the persisted unrestricted-access preference into the
            // live pipeline flag (default off).
            core.unrestricted.set(app_settings.unrestricted_access);

            // Self-heal the autostart registration to match the persisted
            // preference (covers registry edits and setting races).
            sync_autostart(app.handle(), app_settings.launch_on_startup);

            let tailscale_manager = connection::manager::ConnectionManager::with_parts_and_pause(
                std::sync::Arc::new(connection::manager::ProcessSidecarDriver),
                std::sync::Arc::new(connection::manager::ReqwestHealthVerifier),
                monitoring::status_emitter(app.handle().clone(), mcp_diagnostics.clone()),
                connection::secrets::CapabilitySecretStore::new(dir.clone()),
                dir.join("tailscale"),
                app_settings.tailscale_hostname.clone(),
                port,
                core.pause.clone(),
            );
            app.manage(tailscale_manager);
            monitoring::start(app.handle().clone(), mcp_diagnostics);

            tray::build(app.handle()).map_err(|e| format!("tray init failed: {e}"))?;

            // The window is created hidden (config `visible: false`) so a
            // minimized-to-tray launch never flashes it. Attach WebView2
            // recovery and sync visibility/memory target with tray state.
            tray::init_main_window(app.handle(), app_settings.start_minimized_to_tray);

            if app_settings.start_on_launch {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let manager = handle.state::<connection::manager::ConnectionManager>();
                    let _ = manager.start().await;
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::add_workspace,
            commands::set_workspace_profile,
            commands::list_drives,
            commands::list_workspaces,
            commands::set_capabilities,
            commands::set_execution_access,
            commands::remove_workspace,
            commands::set_paused,
            commands::recent_audit,
            commands::audit_history_page,
            commands::usage_snapshot,
            commands::computer_status,
            commands::computer_list_windows,
            commands::computer_start_session,
            commands::computer_activate_target,
            commands::computer_stop_session,
            commands::computer_preview,
            commands::active_execution_tasks,
            commands::cancel_execution_task,
            commands::monitor_snapshot,
            commands::session_detail,
            commands::server_status,
            commands::connection_status,
            commands::start_connection,
            commands::stop_connection,
            commands::retry_connection,
            commands::rotate_connection_url,
            commands::reset_tailscale_identity,
            commands::tailscale_state_dir,
            commands::connection_diagnostics,
            commands::get_app_settings,
            commands::update_app_settings,
            commands::browser_runtime_status,
            commands::setup_browser_runtime,
            commands::repair_browser_runtime,
            commands::reset_browser_data,
            commands::remove_browser_runtime,
            commands::app_version,
            commands::check_for_update,
            commands::install_update,
        ])
        .build(tauri::generate_context!())
        .expect("build tauri app")
        .run(|app_handle, event| match event {
            // Close-to-tray: hide instead of exiting when the user closes the
            // main window and the setting allows it. Quit stays available via
            // the tray menu.
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::CloseRequested { api, .. },
                ..
            } if label == "main" => {
                let hide = app_handle
                    .state::<UiFlags>()
                    .close_to_tray
                    .load(Ordering::Relaxed);
                if hide {
                    api.prevent_close();
                    tray::hide_main_window(app_handle);
                }
            }
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::Destroyed,
                ..
            } if label == "main" => {
                tray::handle_main_window_destroyed(app_handle);
            }
            tauri::RunEvent::ExitRequested { api, code, .. } => {
                if code.is_none() && tray::is_recreating_main_window(app_handle) {
                    api.prevent_exit();
                    return;
                }
                // Gracefully stop both managed child-process trees. Their Job
                // Objects remain the orphan-safety net if teardown interrupts
                // either async stop.
                app_handle.state::<AppState>().mcp_diagnostics.computer.stop();
                let manager = app_handle.state::<connection::manager::ConnectionManager>();
                if let Err(e) = tauri::async_runtime::block_on(manager.stop()) {
                    eprintln!("graceful connection stop on exit failed: {}", e.message);
                }
                let browser = app_handle.state::<AppState>().browser.clone();
                tauri::async_runtime::block_on(browser.stop());
            }
            _ => {}
        });
}

/// Enables/disables the OS-level launch-at-login registration so it matches
/// `launch_on_startup`. Failures are logged, not fatal (the stored setting
/// remains the source of truth for the next attempt).
fn sync_autostart(app: &tauri::AppHandle, want: bool) {
    use tauri_plugin_autostart::ManagerExt as _;
    let auto = app.autolaunch();
    let have = auto.is_enabled().unwrap_or(false);
    let result = if want && !have {
        auto.enable()
    } else if !want && have {
        auto.disable()
    } else {
        return;
    };
    if let Err(e) = result {
        eprintln!("autostart sync failed: {e}");
    }
}
