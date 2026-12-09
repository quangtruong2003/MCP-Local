//! System tray: keeps the app reachable while the main window is hidden.
//!
//! The menu mirrors live state: a disabled status line (● Online / ● Offline
//! …), Start/Stop tunnel enabled only when meaningful, and a Pause/Resume
//! label that stays in sync no matter which surface toggled it. Updates
//! arrive from the connection-status emitter and the pause command and are
//! always applied on the main thread.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::{Duration, Instant};

use tauri::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent},
    Manager,
};

use crate::{
    commands, connection::manager::ConnectionManager as TailscaleManager,
    connection::state::ConnectionState, AppState,
};

/// Handles of the live menu items plus the tray icon, so status changes can
/// rewrite labels without rebuilding the menu.
#[derive(Default)]
pub struct TrayMenuItems {
    pub status: Mutex<Option<MenuItem<tauri::Wry>>>,
    pub start: Mutex<Option<MenuItem<tauri::Wry>>>,
    pub stop: Mutex<Option<MenuItem<tauri::Wry>>>,
    pub toggle_pause: Mutex<Option<MenuItem<tauri::Wry>>>,
    pub tray_icon: Mutex<Option<TrayIcon<tauri::Wry>>>,
    /// Cached short connection label for recomposing the status line when
    /// only the pause flag changed.
    pub state_label: Mutex<String>,
    /// Cached hostname shown next to Online.
    pub fqdn: Mutex<String>,
}

/// Builds the tray icon + menu. Call once from setup.
pub fn build(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let status = MenuItem::with_id(app, "status", "● Offline", false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let start_tunnel = MenuItem::with_id(app, "start_tunnel", "Start tunnel", true, None::<&str>)?;
    let stop_tunnel = MenuItem::with_id(app, "stop_tunnel", "Stop tunnel", false, None::<&str>)?;
    let toggle_pause =
        MenuItem::with_id(app, "toggle_pause", "Pause MCP access", true, None::<&str>)?;
    let stop_computer=MenuItem::with_id(app,"stop_computer","Stop Computer Use session",true,None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &open,
            &PredefinedMenuItem::separator(app)?,
            &start_tunnel,
            &stop_tunnel,
            &toggle_pause,
            &stop_computer,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or("app has no default window icon")?;

    let tray = TrayIconBuilder::with_id("main-tray")
        .icon(icon)
        .tooltip("Local Workspace MCP Manager — Offline")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_tray_icon_event(|tray, event| {
            // Double-click restores the window; single left-click opens this
            // menu via show_menu_on_left_click.
            if let TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .on_menu_event(handle_menu)
        .build(app)?;

    app.manage(TrayMenuItems {
        status: Mutex::new(Some(status)),
        start: Mutex::new(Some(start_tunnel)),
        stop: Mutex::new(Some(stop_tunnel)),
        toggle_pause: Mutex::new(Some(toggle_pause)),
        tray_icon: Mutex::new(Some(tray)),
        state_label: Mutex::new("Offline".into()),
        fqdn: Mutex::new(String::new()),
    });
    Ok(())
}

/// Tracks main-window visibility and WebView2 crash-recovery state.
///
/// Tauri's `WebviewWindow::show`/`hide` only toggles the outer OS window; it
/// does not call `ICoreWebView2Controller::SetIsVisible` on Windows. Tracking
/// visibility here lets us keep WebView2 paused in low-memory mode while hidden
/// in the tray and recover cleanly if a renderer/GPU/browser process crashes.
#[derive(Default)]
pub struct MainWindowHealth {
    visible: AtomicBool,
    needs_reload: AtomicBool,
    recreating: AtomicBool,
    recovery_guard: Mutex<ProcessRecoveryGuard>,
}

#[derive(Default)]
struct ProcessRecoveryGuard {
    window_start: Option<Instant>,
    last_attempt: Option<Instant>,
    attempts: u32,
}

const RECOVERY_COOLDOWN: Duration = Duration::from_secs(2);
const RECOVERY_WINDOW: Duration = Duration::from_secs(60);
const MAX_RECOVERIES_PER_WINDOW: u32 = 5;

impl ProcessRecoveryGuard {
    #[cfg_attr(not(windows), allow(dead_code))]
    fn allow(&mut self, now: Instant) -> bool {
        if let Some(start) = self.window_start {
            if now.saturating_duration_since(start) >= RECOVERY_WINDOW {
                self.window_start = None;
                self.attempts = 0;
            }
        }
        if let Some(last) = self.last_attempt {
            if now.saturating_duration_since(last) < RECOVERY_COOLDOWN {
                return false;
            }
        }
        if self.attempts >= MAX_RECOVERIES_PER_WINDOW {
            return false;
        }
        if self.window_start.is_none() {
            self.window_start = Some(now);
        }
        self.last_attempt = Some(now);
        self.attempts += 1;
        true
    }
}

impl MainWindowHealth {
    #[cfg_attr(not(windows), allow(dead_code))]
    fn allow_recovery(&self, now: Instant) -> bool {
        self.recovery_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .allow(now)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum ProcessFailureRecovery {
    Ignore,
    Reload,
    RecreateWindow,
}

#[cfg_attr(not(windows), allow(dead_code))]
fn classify_process_failure(kind_code: i32) -> ProcessFailureRecovery {
    match kind_code {
        // COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
        0 => ProcessFailureRecovery::RecreateWindow,
        // RENDER_PROCESS_EXITED (1), RENDER_PROCESS_UNRESPONSIVE (2),
        // FRAME_RENDER_PROCESS_EXITED (3), GPU_PROCESS_EXITED (6)
        1 | 2 | 3 | 6 => ProcessFailureRecovery::Reload,
        _ => ProcessFailureRecovery::Ignore,
    }
}

/// Initializes main-window crash recovery and initial tray/visible state.
pub fn init_main_window(app: &tauri::AppHandle, start_minimized_to_tray: bool) {
    #[cfg(windows)]
    if let Some(window) = app.get_webview_window("main") {
        attach_webview_recovery(app, &window);
    }
    if start_minimized_to_tray {
        hide_main_window(app);
    } else {
        show_main_window(app);
    }
}

/// Shows and focuses the main window; used by tray open and by the
/// single-instance handler when a second launch is attempted.
pub fn show_main_window(app: &tauri::AppHandle) {
    if let Some(health) = app.try_state::<MainWindowHealth>() {
        health.visible.store(true, Ordering::Release);
    }
    let Some(window) = app.get_webview_window("main") else {
        recreate_main_window_now(app);
        return;
    };
    let reload = app
        .try_state::<MainWindowHealth>()
        .map(|h| h.needs_reload.swap(false, Ordering::AcqRel))
        .unwrap_or(false);
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    #[cfg(windows)]
    sync_webview_visibility(&window, true, reload);
    #[cfg(not(windows))]
    if reload {
        let _ = window.reload();
    }
}

/// Hides the main window to the system tray and pauses WebView2 rendering.
pub fn hide_main_window(app: &tauri::AppHandle) {
    if let Some(health) = app.try_state::<MainWindowHealth>() {
        health.visible.store(false, Ordering::Release);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
        #[cfg(windows)]
        sync_webview_visibility(&window, false, false);
    }
}

/// Returns true while the main window is being rebuilt after a fatal WebView2
/// browser-process exit so `ExitRequested` keeps the tray app alive.
pub fn is_recreating_main_window(app: &tauri::AppHandle) -> bool {
    app.try_state::<MainWindowHealth>()
        .map(|h| h.recreating.load(Ordering::Acquire))
        .unwrap_or(false)
}

/// Rebuilds the main window after its dead WebView2 instance is destroyed.
pub fn handle_main_window_destroyed(app: &tauri::AppHandle) {
    if !is_recreating_main_window(app) {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || recreate_main_window_now(&handle));
}

fn recreate_main_window_now(app: &tauri::AppHandle) {
    let want_visible = app
        .try_state::<MainWindowHealth>()
        .map(|h| h.visible.load(Ordering::Acquire))
        .unwrap_or(false);
    if app.get_webview_window("main").is_some() {
        if let Some(health) = app.try_state::<MainWindowHealth>() {
            health.recreating.store(false, Ordering::Release);
        }
        return;
    }
    let Some(config) = app.config().app.windows.first() else {
        if let Some(health) = app.try_state::<MainWindowHealth>() {
            health.recreating.store(false, Ordering::Release);
        }
        return;
    };
    match tauri::WebviewWindowBuilder::from_config(app, config).and_then(|b| b.build()) {
        Ok(window) => {
            #[cfg(windows)]
            attach_webview_recovery(app, &window);
            let _ = window;
            if let Some(health) = app.try_state::<MainWindowHealth>() {
                health.recreating.store(false, Ordering::Release);
            }
            if want_visible {
                show_main_window(app);
            } else {
                hide_main_window(app);
            }
        }
        Err(err) => {
            if let Some(health) = app.try_state::<MainWindowHealth>() {
                health.recreating.store(false, Ordering::Release);
            }
            eprintln!("failed to recreate main window: {err}");
        }
    }
}

#[cfg(windows)]
fn sync_webview_visibility(window: &tauri::WebviewWindow, visible: bool, reload: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
    };
    use windows_core::Interface as _;

    let _ = window.with_webview(move |wv| {
        let controller = wv.controller();
        unsafe {
            if let Ok(core) = controller.CoreWebView2() {
                if let Ok(wv19) = core.cast::<ICoreWebView2_19>() {
                    let level = if visible {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    };
                    let _ = wv19.SetMemoryUsageTargetLevel(level);
                }
                let _ = controller.SetIsVisible(visible);
                if visible {
                    let _ = controller.NotifyParentWindowPositionChanged();
                    let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                    if reload {
                        let _ = core.Reload();
                    }
                }
            } else {
                let _ = controller.SetIsVisible(visible);
            }
        }
    });
}

#[cfg(windows)]
fn attach_webview_recovery(app: &tauri::AppHandle, window: &tauri::WebviewWindow) {
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::COREWEBVIEW2_PROCESS_FAILED_KIND,
        ProcessFailedEventHandler,
    };

    let app_handle = app.clone();
    let _ = window.with_webview(move |wv| {
        let controller = wv.controller();
        unsafe {
            let Ok(core) = controller.CoreWebView2() else {
                return;
            };
            let mut token = 0i64;
            let handler = ProcessFailedEventHandler::create(Box::new(move |webview, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                if let Some(args) = args {
                    unsafe {
                        let _ = args.ProcessFailedKind(&mut kind);
                    }
                }
                let recovery = classify_process_failure(kind.0);
                eprintln!(
                    "webview2 process failed: kind={} action={recovery:?}",
                    kind.0
                );

                let Some(health) = app_handle.try_state::<MainWindowHealth>() else {
                    return Ok(());
                };
                match recovery {
                    ProcessFailureRecovery::Ignore => {}
                    ProcessFailureRecovery::Reload => {
                        if !health.visible.load(Ordering::Acquire) {
                            // Defer reload until shown so a hidden tray window
                            // does not churn GPU/RAM under memory pressure.
                            health.needs_reload.store(true, Ordering::Release);
                            return Ok(());
                        }
                        if health.allow_recovery(Instant::now()) {
                            if let Some(wv) = webview {
                                if let Err(err) = unsafe { wv.Reload() } {
                                    eprintln!(
                                        "webview2 reload after process failure failed: {err}"
                                    );
                                }
                            }
                        } else {
                            eprintln!(
                                "webview2 auto-recovery throttled after repeated failures"
                            );
                        }
                    }
                    ProcessFailureRecovery::RecreateWindow => {
                        if health.allow_recovery(Instant::now())
                            && !health.recreating.swap(true, Ordering::AcqRel)
                        {
                            let handle = app_handle.clone();
                            let _ = app_handle.run_on_main_thread(move || {
                                if let Some(win) = handle.get_webview_window("main") {
                                    if win.destroy().is_err() {
                                        recreate_main_window_now(&handle);
                                    }
                                } else {
                                    recreate_main_window_now(&handle);
                                }
                            });
                        }
                    }
                }
                Ok(())
            }));
            if let Err(err) = core.add_ProcessFailed(&handler, &mut token) {
                eprintln!("failed to register WebView2 ProcessFailed handler: {err}");
            }
        }
    });
}

/// Short status-line label for a connection state.
fn short_label(state: &ConnectionState) -> &'static str {
    match state {
        ConnectionState::Stopped => "Offline",
        ConnectionState::StartingServer | ConnectionState::StartingTunnel => "Connecting…",
        ConnectionState::NeedsLogin { .. } => "Sign-in needed",
        ConnectionState::NeedsFunnelPermission { .. } | ConnectionState::NeedsHttpsSetup { .. } => {
            "Setup needed"
        }
        ConnectionState::Verifying { .. } => "Verifying…",
        ConnectionState::Online { .. } => "Online",
        ConnectionState::Degraded { .. } => "Degraded",
        ConnectionState::Stopping => "Stopping…",
        ConnectionState::Error { .. } => "Error",
    }
}

/// Hostname for states that carry one.
fn fqdn_of(state: &ConnectionState) -> Option<String> {
    match state {
        ConnectionState::Online { fqdn, .. } | ConnectionState::Verifying { fqdn } => {
            Some(fqdn.clone())
        }
        ConnectionState::Degraded { fqdn, .. } => fqdn.clone(),
        _ => None,
    }
}

/// Called on every connection-status emission (any thread): caches the new
/// state and schedules the menu rewrite on the main thread.
pub fn update_status<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    status: &crate::connection::state::ConnectionStatus,
) {
    let label = short_label(&status.state).to_string();
    let fqdn = fqdn_of(&status.state).unwrap_or_default();
    let app_for_menu = app.clone();
    let _ = app.run_on_main_thread(move || {
        let items = app_for_menu.state::<TrayMenuItems>();
        *items.state_label.lock().unwrap() = label;
        *items.fqdn.lock().unwrap() = fqdn;
        refresh(&app_for_menu);
    });
}

/// Called when the pause flag changes from any surface (UI command, tray).
pub fn update_paused<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    let app_for_menu = app.clone();
    let _ = app.run_on_main_thread(move || {
        refresh(&app_for_menu);
    });
}

/// Rewrites the live menu items + tray tooltip from the cached state. Must
/// run on the main thread.
fn refresh<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    let items = app.state::<TrayMenuItems>();
    let label = items.state_label.lock().unwrap().clone();
    let fqdn = items.fqdn.lock().unwrap().clone();
    let paused = app.state::<AppState>().core.pause.is_paused();

    let running = !matches!(label.as_str(), "Offline" | "Stopping…");
    let status_text = if paused {
        "⏸ MCP paused".to_string()
    } else if label == "Online" && !fqdn.is_empty() {
        format!("● Online · {fqdn}")
    } else {
        format!("● {label}")
    };

    if let Some(item) = items.status.lock().unwrap().as_ref() {
        let _ = item.set_text(&status_text);
    }
    if let Some(item) = items.start.lock().unwrap().as_ref() {
        let _ = item.set_enabled(!running);
    }
    if let Some(item) = items.stop.lock().unwrap().as_ref() {
        let _ = item.set_enabled(running);
    }
    if let Some(item) = items.toggle_pause.lock().unwrap().as_ref() {
        let _ = item.set_text(if paused {
            "Resume MCP access"
        } else {
            "Pause MCP access"
        });
    }
    let tray_guard = items.tray_icon.lock().unwrap();
    if let Some(tray) = tray_guard.as_ref() {
        let tooltip = if paused {
            "Local Workspace MCP Manager — MCP paused".to_string()
        } else if label == "Online" && !fqdn.is_empty() {
            format!("Local Workspace MCP Manager — Online ({fqdn})")
        } else {
            format!("Local Workspace MCP Manager — {label}")
        };
        let _ = tray.set_tooltip(Some(tooltip));
    }
}

fn handle_menu(app: &tauri::AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "open" => show_main_window(app),
        "start_tunnel" | "stop_tunnel" => {
            let start = event.id().as_ref() == "start_tunnel";
            let manager = app.state::<TailscaleManager>().inner().clone();
            if !start { app.state::<AppState>().mcp_diagnostics.computer.stop(); }
            tauri::async_runtime::spawn(async move {
                let result = if start {
                    manager.start().await
                } else {
                    manager.stop().await
                };
                if let Err(e) = result {
                    eprintln!(
                        "tray tunnel {} failed: {}",
                        if start { "start" } else { "stop" },
                        e.message
                    );
                }
            });
        }
        "stop_computer" => {
            let state=app.state::<AppState>();
            commands::computer_stop_session(state);
        }
        "toggle_pause" => {
            let next = !app.state::<AppState>().core.pause.is_paused();
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                if let Err(e) = commands::set_paused(handle.clone(), state, next).await {
                    eprintln!("tray pause toggle failed: {e}");
                }
            });
            // set_paused emits access-paused and calls update_paused, which
            // rewrites the label — no direct menu edit here.
        }
        "quit" => app.exit(0),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::state::ConnectionState;

    #[test]
    fn short_labels_cover_representative_states() {
        assert_eq!(short_label(&ConnectionState::Stopped), "Offline");
        assert_eq!(short_label(&ConnectionState::StartingTunnel), "Connecting…");
        assert_eq!(
            short_label(&ConnectionState::NeedsLogin {
                login_url: "https://login.tailscale.com/a".into()
            }),
            "Sign-in needed"
        );
        assert_eq!(
            short_label(&ConnectionState::Online {
                fqdn: "x.ts.net".into(),
                endpoint: "https://x.ts.net/mcp".into()
            }),
            "Online"
        );
        assert_eq!(
            short_label(&ConnectionState::Error {
                code: "X".into(),
                message: "m".into()
            }),
            "Error"
        );
    }

    #[test]
    fn fqdn_only_for_states_that_carry_one() {
        assert_eq!(
            fqdn_of(&ConnectionState::Online {
                fqdn: "x.ts.net".into(),
                endpoint: "u".into()
            }),
            Some("x.ts.net".into())
        );
        assert_eq!(fqdn_of(&ConnectionState::Stopped), None);
    }

    #[test]
    fn process_failure_classification_matches_webview2_recovery_policy() {
        assert_eq!(
            classify_process_failure(0),
            ProcessFailureRecovery::RecreateWindow
        );
        for kind in [1, 2, 3, 6] {
            assert_eq!(
                classify_process_failure(kind),
                ProcessFailureRecovery::Reload
            );
        }
        for kind in [4, 5, 7, 8, 9, 99] {
            assert_eq!(
                classify_process_failure(kind),
                ProcessFailureRecovery::Ignore
            );
        }
    }

    #[test]
    fn process_recovery_guard_enforces_cooldown_window_and_reset() {
        let mut guard = ProcessRecoveryGuard::default();
        let t0 = Instant::now();
        assert!(guard.allow(t0));
        // Cooldown blocks rapid duplicate callbacks.
        assert!(!guard.allow(t0 + Duration::from_secs(1)));

        let mut t = t0;
        for _ in 1..MAX_RECOVERIES_PER_WINDOW {
            t += RECOVERY_COOLDOWN;
            assert!(guard.allow(t));
        }
        // Further failures within the same window are throttled.
        assert!(!guard.allow(t + RECOVERY_COOLDOWN));
        // Once the window expires, recovery is allowed again.
        assert!(guard.allow(t0 + RECOVERY_WINDOW + Duration::from_secs(1)));
    }
}
