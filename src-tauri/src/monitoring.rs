//! Independent monitoring; never changes tunnel state, credentials or access.
use crate::{
    connection::{
        health::monitor_public_health,
        manager::{ConnectionManager, StatusEmitter},
        ConnectionState, ConnectionStatus,
    },
    mcp_diagnostics::McpDiagnostics,
    usage::monitor::HealthState,
};
use std::{sync::Arc, time::Duration};
use tauri::Manager;
fn tag(state: &ConnectionState) -> HealthState {
    match state {
        ConnectionState::Stopped => HealthState::Stopped,
        ConnectionState::StartingServer => HealthState::StartingServer,
        ConnectionState::StartingTunnel => HealthState::StartingTunnel,
        ConnectionState::NeedsLogin { .. } => HealthState::NeedsLogin,
        ConnectionState::NeedsFunnelPermission { .. } => HealthState::NeedsFunnelPermission,
        ConnectionState::NeedsHttpsSetup { .. } => HealthState::NeedsHttpsSetup,
        ConnectionState::Verifying { .. } => HealthState::Verifying,
        ConnectionState::Online { .. } => HealthState::Online,
        ConnectionState::Degraded { .. } => HealthState::Degraded,
        ConnectionState::Stopping => HealthState::Stopping,
        ConnectionState::Error { .. } => HealthState::Error,
    }
}
fn observe(diag: &McpDiagnostics, s: &ConnectionStatus) {
    diag.usage.observe_connection(tag(&s.state), s.paused);
    diag.computer.expire();
    if s.paused || !matches!(s.state,ConnectionState::Online{..}) {diag.computer.stop();}
}
pub fn status_emitter(app: tauri::AppHandle, diag: Arc<McpDiagnostics>) -> StatusEmitter {
    let original = ConnectionManager::tauri_emitter(app);
    Arc::new(move |s| {
        observe(&diag, s);
        original(s);
    })
}
pub fn start(app: tauri::AppHandle, diag: Arc<McpDiagnostics>) {
    // Session expiry/revocation is independent of optional usage analytics.
    // Keep the state heartbeat independent from network probe timeouts.
    let heartbeat_app = app.clone();
    let heartbeat_diag = diag.clone();
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let status = heartbeat_app.state::<ConnectionManager>().status().await;
            observe(&heartbeat_diag, &status);
        }
    });
    if !diag.usage.is_enabled() { return; }
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let status = app.state::<ConnectionManager>().status().await;
            if let ConnectionState::Online { fqdn, endpoint } = status.state {
                let (outcome, ms) = monitor_public_health(&fqdn, &endpoint).await;
                // A rotation or stop during the probe must not be attributed to
                // the new connection. No raw URL or FQDN reaches the database.
                let latest = app.state::<ConnectionManager>().status().await;
                if matches!(latest.state,ConnectionState::Online{endpoint:ref e,..} if e==&endpoint)
                {
                    diag.usage.observe_probe(outcome, ms);
                }
            }
        }
    });
}
