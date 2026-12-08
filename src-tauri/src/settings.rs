//! Non-secret connection settings persisted in `settings.json`.
//!
//! API keys deliberately do not live here. `load` understands the legacy
//! `{ tunnel_id, tunnel_api_key }` shape so the caller can migrate that key
//! into the Windows DPAPI-protected store before the file is saved again.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use lc_core::error::{CoreError, ErrorCode};
use serde::{Deserialize, Serialize};

fn default_tunnel_name() -> String {
    "Local Workspace MCP Manager".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectionSettings {
    #[serde(default)]
    pub tunnel_id: String,
    #[serde(default)]
    pub organization_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default = "default_tunnel_name")]
    pub tunnel_name: String,
    #[serde(default)]
    pub auto_start: bool,
}

impl Default for ConnectionSettings {
    fn default() -> Self {
        Self {
            tunnel_id: String::new(),
            organization_id: None,
            workspace_id: None,
            tunnel_name: default_tunnel_name(),
            auto_start: false,
        }
    }
}

impl ConnectionSettings {
    pub fn normalize(&mut self) {
        self.tunnel_id = self.tunnel_id.trim().to_string();
        self.tunnel_name = self.tunnel_name.trim().to_string();
        if self.tunnel_name.is_empty() {
            self.tunnel_name = default_tunnel_name();
        }
        self.organization_id = normalize_optional(self.organization_id.take());
        self.workspace_id = normalize_optional(self.workspace_id.take());
    }

    pub fn validate_scope(&self) -> Result<(), String> {
        if non_blank(self.organization_id.as_deref()) || non_blank(self.workspace_id.as_deref()) {
            Ok(())
        } else {
            Err("Set an Organization ID or Workspace ID before creating a tunnel.".into())
        }
    }
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value.and_then(|v| {
        let trimmed = v.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

fn non_blank(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| !v.is_empty())
}

#[derive(Debug, Clone)]
pub struct LoadedSettings {
    pub settings: ConnectionSettings,
    pub legacy_runtime_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    tunnel_id: String,
    #[serde(default)]
    tunnel_api_key: String,
    #[serde(default)]
    organization_id: Option<String>,
    #[serde(default)]
    workspace_id: Option<String>,
    #[serde(default = "default_tunnel_name")]
    tunnel_name: String,
    #[serde(default)]
    auto_start: bool,
}

impl From<SettingsFile> for LoadedSettings {
    fn from(raw: SettingsFile) -> Self {
        let mut settings = ConnectionSettings {
            tunnel_id: raw.tunnel_id,
            organization_id: raw.organization_id,
            workspace_id: raw.workspace_id,
            tunnel_name: raw.tunnel_name,
            auto_start: raw.auto_start,
        };
        settings.normalize();
        Self {
            settings,
            legacy_runtime_key: normalize_optional(Some(raw.tunnel_api_key)),
        }
    }
}

/// Loads `settings.json`; a missing file yields safe defaults.
pub fn load(dir: &Path) -> Result<LoadedSettings, String> {
    let path = dir.join("settings.json");
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<SettingsFile>(&text)
            .map(LoadedSettings::from)
            .map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LoadedSettings {
            settings: ConnectionSettings::default(),
            legacy_runtime_key: None,
        }),
        Err(e) => Err(e.to_string()),
    }
}

/// Persists only non-secret settings. Saving a legacy file therefore removes
/// any historical plaintext `tunnel_api_key` field.
pub fn save(dir: &Path, settings: &ConnectionSettings) -> Result<(), String> {
    let path = dir.join("settings.json");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut normalized = settings.clone();
    normalized.normalize();
    let text = serde_json::to_string_pretty(&normalized).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq,
)]
#[serde(rename_all = "snake_case")]
pub enum AgentMode {
    #[default]
    Autonomous,
    Conservative,
}

#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq,
)]
#[serde(rename_all = "snake_case")]
pub enum CaptureScope {
    #[default]
    WindowsAndDisplays,
    WindowsOnly,
}

/// Runtime copy of behavior/privacy preferences used by MCP handlers. This is
/// guidance/capture authorization state, not a replacement for the core
/// workspace capability pipeline.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct AgentPolicySnapshot {
    pub mode: AgentMode,
    pub screen_capture_enabled: bool,
    pub capture_scope: CaptureScope,
    pub visual_verification: bool,
}

impl Default for AgentPolicySnapshot {
    fn default() -> Self {
        Self {
            mode: AgentMode::Autonomous,
            screen_capture_enabled: false,
            capture_scope: CaptureScope::WindowsAndDisplays,
            visual_verification: true,
        }
    }
}

#[derive(Debug, Default)]
pub struct AgentPolicyState {
    inner: std::sync::RwLock<AgentPolicySnapshot>,
}

impl AgentPolicyState {
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            inner: std::sync::RwLock::new(AgentPolicySnapshot::from(settings)),
        }
    }

    pub fn snapshot(&self) -> AgentPolicySnapshot {
        *self
            .inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn apply(&self, settings: &AppSettings) {
        *self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            AgentPolicySnapshot::from(settings);
    }
}

/// The only application settings patch accepted from MCP. This deliberately
/// excludes unrestricted access, workspace capabilities, connection identity,
/// startup behavior, and every secret-bearing setting.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
pub struct AgentSettingsPatch {
    #[serde(default)]
    pub agent_mode: Option<AgentMode>,
    #[serde(default)]
    pub screen_capture_enabled: Option<bool>,
    #[serde(default)]
    pub capture_scope: Option<CaptureScope>,
    #[serde(default)]
    pub visual_verification: Option<bool>,
}

impl AgentSettingsPatch {
    pub fn is_empty(&self) -> bool {
        self.agent_mode.is_none()
            && self.screen_capture_enabled.is_none()
            && self.capture_scope.is_none()
            && self.visual_verification.is_none()
    }
}

#[derive(Debug, Clone)]
pub struct AgentSettingsChange {
    pub previous: AppSettings,
    pub current: AppSettings,
    pub changed_fields: Vec<&'static str>,
}

/// Serializes MCP-originated Agent setting updates and keeps disk state and the
/// live policy snapshot in sync. It reloads the complete settings file for
/// every patch so unrelated desktop preferences are preserved.
#[derive(Debug)]
pub struct AgentSettingsController {
    dir: PathBuf,
    policy: Arc<AgentPolicyState>,
    update_lock: Mutex<()>,
}

impl AgentSettingsController {
    pub fn new(dir: PathBuf, policy: Arc<AgentPolicyState>) -> Self {
        Self {
            dir,
            policy,
            update_lock: Mutex::new(()),
        }
    }

    /// Readers cannot observe a mutation between persistence and audit/rollback.
    pub fn read(&self) -> Result<AppSettings, CoreError> {
        let _guard = self
            .update_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        load_app_settings(&self.dir).map_err(|e| CoreError::new(ErrorCode::IoError, e))
    }

    /// Merge under the same lock as MCP privacy updates. A precommit hook
    /// can validate/apply OS-side preferences before persistence.
    pub fn patch_desktop(
        &self,
        patch: DesktopSettingsPatch,
        mut before_save: impl FnMut(&AppSettings, &AppSettings) -> Result<(), CoreError>,
    ) -> Result<AppSettings, CoreError> {
        let _guard = self
            .update_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous =
            load_app_settings(&self.dir).map_err(|e| CoreError::new(ErrorCode::IoError, e))?;
        let mut current = previous.clone();
        patch.apply(&mut current);
        current.normalize();
        before_save(&previous, &current)?;
        if current != previous {
            if let Err(error) = save_app_settings(&self.dir, &current) {
                if before_save(&current, &previous).is_err() {
                    eprintln!("Settings side-effect rollback failed");
                }
                return Err(CoreError::new(ErrorCode::IoError, error));
            }
        }
        self.policy.apply(&current);
        Ok(current)
    }

    pub fn update(&self, patch: AgentSettingsPatch) -> Result<AgentSettingsChange, CoreError> {
        self.update_audited(patch, |_| Ok(()))
    }

    /// Hold the settings lock until audit and rollback finish. The live
    /// policy is published only after the durable mutation and audit succeed.
    pub fn update_audited(
        &self,
        patch: AgentSettingsPatch,
        audit: impl FnOnce(&AgentSettingsChange) -> Result<(), CoreError>,
    ) -> Result<AgentSettingsChange, CoreError> {
        let _guard = self
            .update_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if patch.is_empty() {
            return Err(CoreError::new(
                ErrorCode::InvalidArgument,
                "update_agent_settings requires at least one field",
            ));
        }

        let previous = load_app_settings(&self.dir).map_err(|e| {
            CoreError::new(
                ErrorCode::IoError,
                format!("failed to load app settings: {e}"),
            )
        })?;
        let mut current = previous.clone();
        let mut changed_fields = Vec::new();

        if let Some(mode) = patch.agent_mode {
            if mode != current.agent_mode {
                current.agent_mode = mode;
                changed_fields.push("agent_mode");
            }
        }

        if let Some(enabled) = patch.screen_capture_enabled {
            if enabled && !current.screen_capture_enabled {
                return Err(CoreError::new(
                    ErrorCode::SettingsElevationRequiresUser,
                    "enabling screen capture requires the user to use desktop Settings",
                ));
            }
            if enabled != current.screen_capture_enabled {
                current.screen_capture_enabled = enabled;
                changed_fields.push("screen_capture_enabled");
            }
        }

        if let Some(scope) = patch.capture_scope {
            if current.capture_scope == CaptureScope::WindowsOnly
                && scope == CaptureScope::WindowsAndDisplays
            {
                return Err(CoreError::new(
                    ErrorCode::SettingsElevationRequiresUser,
                    "broadening capture scope requires the user to use desktop Settings",
                ));
            }
            if scope != current.capture_scope {
                current.capture_scope = scope;
                changed_fields.push("capture_scope");
            }
        }

        if let Some(visual) = patch.visual_verification {
            if visual != current.visual_verification {
                current.visual_verification = visual;
                changed_fields.push("visual_verification");
            }
        }

        if !changed_fields.is_empty() {
            save_app_settings(&self.dir, &current).map_err(|e| {
                CoreError::new(
                    ErrorCode::IoError,
                    format!("failed to save app settings: {e}"),
                )
            })?;
        }
        let change = AgentSettingsChange {
            previous,
            current,
            changed_fields,
        };
        if let Err(error) = audit(&change) {
            if !change.changed_fields.is_empty() {
                if let Err(rollback) = save_app_settings(&self.dir, &change.previous) {
                    // The mutation can only reduce capture privileges. Keep
                    // the restrictive persisted policy if rollback fails.
                    self.policy.apply(&change.current);
                    return Err(CoreError::new(
                        ErrorCode::IoError,
                        format!("settings audit and rollback failed: {rollback}"),
                    ));
                }
            }
            return Err(error);
        }
        self.policy.apply(&change.current);
        Ok(change)
    }
}

/// Desktop changes contain only explicitly edited fields. Missing fields are
/// never restored from a stale UI snapshot.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopSettingsPatch {
    pub start_on_launch: Option<bool>,
    pub tailscale_hostname: Option<String>,
    pub onboarding_complete: Option<bool>,
    pub theme: Option<String>,
    pub launch_on_startup: Option<bool>,
    pub close_to_tray: Option<bool>,
    pub start_minimized_to_tray: Option<bool>,
    pub unrestricted_access: Option<bool>,
    pub agent_mode: Option<AgentMode>,
    pub screen_capture_enabled: Option<bool>,
    pub capture_scope: Option<CaptureScope>,
    pub visual_verification: Option<bool>,
    pub browser_automation_enabled: Option<bool>,
}
impl DesktopSettingsPatch {
    fn apply(self, settings: &mut AppSettings) {
        if let Some(value) = self.start_on_launch {
            settings.start_on_launch = value;
        }
        if let Some(value) = self.tailscale_hostname {
            settings.tailscale_hostname = value;
        }
        if let Some(value) = self.onboarding_complete {
            settings.onboarding_complete = value;
        }
        if let Some(value) = self.theme {
            settings.theme = value;
        }
        if let Some(value) = self.launch_on_startup {
            settings.launch_on_startup = value;
        }
        if let Some(value) = self.close_to_tray {
            settings.close_to_tray = value;
        }
        if let Some(value) = self.start_minimized_to_tray {
            settings.start_minimized_to_tray = value;
        }
        if let Some(value) = self.unrestricted_access {
            settings.unrestricted_access = value;
        }
        if let Some(value) = self.agent_mode {
            settings.agent_mode = value;
        }
        if let Some(value) = self.screen_capture_enabled {
            settings.screen_capture_enabled = value;
        }
        if let Some(value) = self.capture_scope {
            settings.capture_scope = value;
        }
        if let Some(value) = self.visual_verification {
            settings.visual_verification = value;
        }
        if let Some(value) = self.browser_automation_enabled {
            settings.browser_automation_enabled = value;
        }
    }
}

/// Versioned application settings (`version: 6`). All non-version fields are
/// serde-defaulted so older files keep parsing after upgrades.
///
/// v6 removes the user-owned browser engine/run-mode choices: the browser
/// backend is fixed to Lightpanda (WSL2) running in the background, so only
/// the `browser_automation_enabled` toggle remains a user setting. Legacy v5
/// choice fields are ignored on load and dropped on the next save.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppSettings {
    pub version: u32,
    #[serde(default)]
    pub start_on_launch: bool,
    #[serde(default = "default_tailscale_hostname")]
    pub tailscale_hostname: String,
    #[serde(default)]
    pub onboarding_complete: bool,
    /// UI theme preference: "system" | "light" | "dark".
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Register the app to launch at Windows login.
    #[serde(default)]
    pub launch_on_startup: bool,
    /// Closing the window hides to tray instead of exiting.
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    /// Launch with the main window hidden (app lives in the tray).
    #[serde(default)]
    pub start_minimized_to_tray: bool,
    /// Opt-in unrestricted MCP access: capability gates, the sensitive-file
    /// deny list, the approved-command allowlist and the Full-PowerShell
    /// workspace gate are relaxed for every workspace. Pause and audit stay
    /// active. Default off; the UI gates enabling behind a typed confirm.
    #[serde(default)]
    pub unrestricted_access: bool,
    /// How assertively the Agent Skill should proceed when intent is clear.
    #[serde(default)]
    pub agent_mode: AgentMode,
    /// Explicit privacy capability. Independent from filesystem/execution
    /// unrestricted access and off by default.
    #[serde(default)]
    pub screen_capture_enabled: bool,
    /// Whether capture target discovery may include full displays.
    #[serde(default)]
    pub capture_scope: CaptureScope,
    /// Guidance preference for visually checking UI changes when useful.
    #[serde(default = "default_true")]
    pub visual_verification: bool,
    /// Broad browser automation/debugging capability. Desktop-owned setting.
    /// The backend is fixed to Lightpanda (WSL2) in the background; there is
    /// no engine or visible-debug choice.
    #[serde(default = "default_true")]
    pub browser_automation_enabled: bool,
}

impl From<&AppSettings> for AgentPolicySnapshot {
    fn from(settings: &AppSettings) -> Self {
        Self {
            mode: settings.agent_mode,
            screen_capture_enabled: settings.screen_capture_enabled,
            capture_scope: settings.capture_scope,
            visual_verification: settings.visual_verification,
        }
    }
}

fn default_tailscale_hostname() -> String {
    "local-workspace-mcp".into()
}

fn default_theme() -> String {
    "system".into()
}

fn default_true() -> bool {
    true
}

impl AppSettings {
    /// Normalizes free-form fields loaded from disk into their canonical set.
    pub fn normalize(&mut self) {
        if !matches!(self.theme.as_str(), "light" | "dark" | "system") {
            self.theme = default_theme();
        }
        self.tailscale_hostname = self.tailscale_hostname.trim().to_string();
        if self.tailscale_hostname.is_empty() {
            self.tailscale_hostname = default_tailscale_hostname();
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: 6,
            start_on_launch: false,
            tailscale_hostname: default_tailscale_hostname(),
            onboarding_complete: false,
            theme: default_theme(),
            launch_on_startup: false,
            close_to_tray: true,
            start_minimized_to_tray: false,
            unrestricted_access: false,
            agent_mode: AgentMode::Autonomous,
            screen_capture_enabled: false,
            capture_scope: CaptureScope::WindowsAndDisplays,
            visual_verification: true,
            browser_automation_enabled: true,
        }
    }
}

/// True when a parsed JSON object still carries the pre-v2 tunnel config.
fn is_legacy_shape(value: &serde_json::Value) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.contains_key("tunnel_id") || o.contains_key("tunnel_api_key"))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    lc_core::ops::write_file::atomic_write(path, bytes).map_err(|e| e.to_string())
}

/// Loads `<dir>/settings.json` as versioned [`AppSettings`].
///
/// - missing file -> v2 defaults
/// - legacy `{ tunnel_id, ... }` file -> migrate to v2 defaults and overwrite
///   the file atomically (dropping any plaintext `tunnel_api_key`)
/// - invalid JSON -> explicit `SETTINGS_INVALID` error; the file is never
///   silently replaced
pub fn load_app_settings(dir: &Path) -> Result<AppSettings, String> {
    let path = dir.join("settings.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(AppSettings::default()),
        Err(e) => return Err(e.to_string()),
    };
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("SETTINGS_INVALID: failed to parse settings.json: {e}"))?;
    let settings = if is_legacy_shape(&value) {
        // Migrate away from the legacy tunnel shape; this also drops any
        // historical plaintext `tunnel_api_key`.
        let migrated = AppSettings::default();
        let json =
            serde_json::to_vec_pretty(&migrated).map_err(|e| format!("serialize settings: {e}"))?;
        write_atomic(&path, &json)?;
        migrated
    } else {
        let mut settings: AppSettings = serde_json::from_value(value)
            .map_err(|e| format!("SETTINGS_INVALID: unsupported settings.json layout: {e}"))?;
        settings.normalize();
        // Older versioned files deserialize through serde defaults; once in
        // memory they use the current schema version and will be persisted as
        // v6 on the next settings update. Legacy v5 browser engine/run-mode
        // choice fields are unknown keys at that point and are dropped.
        settings.version = 6;
        settings
    };
    Ok(settings)
}

/// Persists [`AppSettings`] as pretty v3 JSON, written atomically.
pub fn save_app_settings(dir: &Path, settings: &AppSettings) -> Result<(), String> {
    let path = dir.join("settings.json");
    let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    write_atomic(&path, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_patch_preserves_live_privacy_changes() {
        let dir = tempfile::tempdir().unwrap();
        let original = AppSettings {
            screen_capture_enabled: true,
            ..AppSettings::default()
        };
        save_app_settings(dir.path(), &original).unwrap();
        let policy = Arc::new(AgentPolicyState::from_settings(&original));
        let controller = AgentSettingsController::new(dir.path().to_path_buf(), policy.clone());
        controller
            .update(AgentSettingsPatch {
                screen_capture_enabled: Some(false),
                capture_scope: Some(CaptureScope::WindowsOnly),
                ..Default::default()
            })
            .unwrap();
        let saved = controller
            .patch_desktop(
                DesktopSettingsPatch {
                    theme: Some("dark".into()),
                    ..Default::default()
                },
                |_, _| Ok(()),
            )
            .unwrap();
        assert_eq!(saved.theme, "dark");
        assert!(!saved.screen_capture_enabled);
        assert_eq!(saved.capture_scope, CaptureScope::WindowsOnly);
        assert!(!policy.snapshot().screen_capture_enabled);
        assert_eq!(load_app_settings(dir.path()).unwrap(), saved);
    }

    #[test]
    fn failed_precommit_does_not_persist() {
        let dir = tempfile::tempdir().unwrap();
        let original = AppSettings::default();
        save_app_settings(dir.path(), &original).unwrap();
        let policy = Arc::new(AgentPolicyState::from_settings(&original));
        let controller = AgentSettingsController::new(dir.path().to_path_buf(), policy);
        assert!(controller
            .patch_desktop(
                DesktopSettingsPatch {
                    launch_on_startup: Some(true),
                    ..Default::default()
                },
                |_, _| Err(CoreError::new(ErrorCode::IoError, "test failure"))
            )
            .is_err());
        assert_eq!(load_app_settings(dir.path()).unwrap(), original);
    }

    #[test]
    fn concurrent_desktop_patch_waits_for_agent_audit_rollback() {
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let original = AppSettings {
            screen_capture_enabled: true,
            ..AppSettings::default()
        };
        save_app_settings(dir.path(), &original).unwrap();
        let policy = Arc::new(AgentPolicyState::from_settings(&original));
        let controller = Arc::new(AgentSettingsController::new(
            dir.path().to_path_buf(),
            policy,
        ));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let agent = controller.clone();
        let task = std::thread::spawn(move || {
            agent.update_audited(
                AgentSettingsPatch {
                    screen_capture_enabled: Some(false),
                    ..Default::default()
                },
                |_| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Err(CoreError::new(ErrorCode::IoError, "audit failure"))
                },
            )
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let desktop = controller.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let save = std::thread::spawn(move || {
            let result = desktop.patch_desktop(
                DesktopSettingsPatch {
                    theme: Some("dark".into()),
                    ..Default::default()
                },
                |_, _| Ok(()),
            );
            done_tx.send(result).unwrap();
        });
        let blocked = done_rx
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_err();
        release_tx.send(()).unwrap();
        assert!(task.join().unwrap().is_err());
        assert!(blocked, "desktop change completed during audit");
        let result = done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .unwrap();
        save.join().unwrap();
        assert_eq!(result.theme, "dark");
        assert!(result.screen_capture_enabled);
        assert_eq!(controller.read().unwrap(), result);
    }

    #[test]
    fn failed_agent_audit_rolls_back_before_publishing() {
        let dir = tempfile::tempdir().unwrap();
        let original = AppSettings {
            screen_capture_enabled: true,
            ..AppSettings::default()
        };
        save_app_settings(dir.path(), &original).unwrap();
        let policy = Arc::new(AgentPolicyState::from_settings(&original));
        let controller = AgentSettingsController::new(dir.path().to_path_buf(), policy.clone());
        assert!(controller
            .update_audited(
                AgentSettingsPatch {
                    screen_capture_enabled: Some(false),
                    ..Default::default()
                },
                |_| {
                    assert!(policy.snapshot().screen_capture_enabled);
                    Err(CoreError::new(ErrorCode::IoError, "audit failure"))
                }
            )
            .is_err());
        assert_eq!(load_app_settings(dir.path()).unwrap(), original);
        assert!(policy.snapshot().screen_capture_enabled);
    }

    #[test]
    fn missing_file_yields_safe_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded.settings.tunnel_id, "");
        assert_eq!(loaded.settings.tunnel_name, "Local Workspace MCP Manager");
        assert!(!loaded.settings.auto_start);
        assert_eq!(loaded.legacy_runtime_key, None);
    }

    #[test]
    fn non_secret_settings_roundtrip_without_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let settings = ConnectionSettings {
            tunnel_id: "tunnel_123".into(),
            organization_id: Some("org_123".into()),
            workspace_id: Some("ws_123".into()),
            tunnel_name: "My local MCP".into(),
            auto_start: true,
        };
        save(dir.path(), &settings).unwrap();
        let text = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
        assert!(!text.contains("api_key"));
        assert!(!text.contains("secret"));
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded.settings.tunnel_id, "tunnel_123");
        assert_eq!(loaded.settings.organization_id.as_deref(), Some("org_123"));
        assert_eq!(loaded.settings.workspace_id.as_deref(), Some("ws_123"));
        assert!(loaded.settings.auto_start);
    }

    #[test]
    fn legacy_settings_extract_runtime_key_but_never_resave_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"tunnel_id":"tunnel_old","tunnel_api_key":"legacy-secret"}"#,
        )
        .unwrap();
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded.settings.tunnel_id, "tunnel_old");
        assert_eq!(loaded.legacy_runtime_key.as_deref(), Some("legacy-secret"));
        save(dir.path(), &loaded.settings).unwrap();
        let text = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
        assert!(!text.contains("legacy-secret"));
        assert!(!text.contains("tunnel_api_key"));
    }

    #[test]
    fn provisioning_scope_requires_org_or_workspace() {
        let mut settings = ConnectionSettings::default();
        assert!(settings.validate_scope().is_err());
        settings.organization_id = Some("org_123".into());
        assert!(settings.validate_scope().is_ok());
        settings.organization_id = None;
        settings.workspace_id = Some("ws_123".into());
        assert!(settings.validate_scope().is_ok());
    }

    #[test]
    fn blank_optional_ids_normalize_to_none() {
        let mut settings = ConnectionSettings {
            organization_id: Some("  ".into()),
            workspace_id: Some(" ws_123 ".into()),
            ..ConnectionSettings::default()
        };
        settings.normalize();
        assert_eq!(settings.organization_id, None);
        assert_eq!(settings.workspace_id.as_deref(), Some("ws_123"));
    }

    #[test]
    fn save_creates_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b");
        save(&nested, &ConnectionSettings::default()).unwrap();
        assert!(nested.join("settings.json").is_file());
    }

    #[test]
    fn app_settings_missing_file_yields_secure_v6_browser_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_app_settings(dir.path()).unwrap();
        assert_eq!(loaded, AppSettings::default());
        assert_eq!(loaded.version, 6);
        assert!(!loaded.start_on_launch);
        assert_eq!(loaded.tailscale_hostname, "local-workspace-mcp");
        assert!(!loaded.onboarding_complete);
        assert_eq!(loaded.theme, "system");
        assert!(!loaded.launch_on_startup);
        assert!(loaded.close_to_tray);
        assert!(!loaded.start_minimized_to_tray);
        assert!(!loaded.unrestricted_access);
        assert_eq!(loaded.agent_mode, AgentMode::Autonomous);
        assert!(!loaded.screen_capture_enabled);
        assert_eq!(loaded.capture_scope, CaptureScope::WindowsAndDisplays);
        assert!(loaded.visual_verification);
        assert!(loaded.browser_automation_enabled);
    }

    #[test]
    fn v4_file_upgrades_to_v6_browser_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"version":4,"agent_mode":"autonomous","screen_capture_enabled":false,"capture_scope":"windows_and_displays","visual_verification":true}"#,
        )
        .unwrap();

        let loaded = load_app_settings(dir.path()).unwrap();
        assert_eq!(loaded.version, 6);
        assert!(loaded.browser_automation_enabled);
    }

    #[test]
    fn browser_settings_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let settings = AppSettings {
            version: 6,
            browser_automation_enabled: false,
            ..AppSettings::default()
        };
        save_app_settings(dir.path(), &settings).unwrap();
        assert_eq!(load_app_settings(dir.path()).unwrap(), settings);
    }

    /// v5 files that carried user-selected engine/run-mode choices migrate
    /// deterministically: the toggle survives, the choice fields are dropped
    /// from the serialized form, and the backend is fixed to Lightpanda by the
    /// runtime rather than persisted as a user choice.
    #[test]
    fn v5_browser_choices_migrate_to_v6_fixed_lightpanda_backend() {
        for engine in ["bundled_chromium", "chrome", "edge", "firefox", "bogus"] {
            for run_mode in ["background", "visible_debug", "bogus"] {
                let dir = tempfile::tempdir().unwrap();
                std::fs::write(
                    dir.path().join("settings.json"),
                    format!(
                        r#"{{"version":5,"browser_automation_enabled":false,"browser_engine":"{engine}","browser_run_mode":"{run_mode}"}}"#
                    ),
                )
                .unwrap();
                let loaded = load_app_settings(dir.path()).unwrap();
                assert_eq!(loaded.version, 6, "engine={engine} run_mode={run_mode}");
                assert!(
                    !loaded.browser_automation_enabled,
                    "toggle must survive migration (engine={engine} run_mode={run_mode})"
                );
                save_app_settings(dir.path(), &loaded).unwrap();
                let text = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
                assert!(
                    !text.contains("browser_engine"),
                    "legacy engine field must not be re-serialized: {text}"
                );
                assert!(
                    !text.contains("browser_run_mode"),
                    "legacy run-mode field must not be re-serialized: {text}"
                );
                assert!(text.contains("\"browser_automation_enabled\": false"));
            }
        }
    }

    #[test]
    fn v3_file_upgrades_to_v6_agent_and_browser_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"version":3,"start_on_launch":true,"tailscale_hostname":"h","onboarding_complete":true,"theme":"dark","unrestricted_access":true}"#,
        )
        .unwrap();
        let loaded = load_app_settings(dir.path()).unwrap();
        assert_eq!(loaded.version, 6);
        assert_eq!(loaded.agent_mode, AgentMode::Autonomous);
        assert!(!loaded.screen_capture_enabled);
        assert_eq!(loaded.capture_scope, CaptureScope::WindowsAndDisplays);
        assert!(loaded.visual_verification);
        assert!(loaded.unrestricted_access);
    }

    /// A pre-v3 file (no theme/tray/startup keys) parses with the new
    /// defaults instead of failing SETTINGS_INVALID.
    #[test]
    fn v2_file_upgrades_to_v3_defaults_for_new_fields() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"version":2,"start_on_launch":true,"tailscale_hostname":"h","onboarding_complete":true}"#,
        )
        .unwrap();
        let loaded = load_app_settings(dir.path()).unwrap();
        assert!(loaded.start_on_launch);
        assert_eq!(loaded.theme, "system");
        assert!(loaded.close_to_tray);
        assert!(!loaded.launch_on_startup);
    }

    #[test]
    fn invalid_theme_and_blank_host_normalize_on_load() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"version":2,"tailscale_hostname":"  ","theme":"midnight"}"#,
        )
        .unwrap();
        let loaded = load_app_settings(dir.path()).unwrap();
        assert_eq!(loaded.theme, "system");
        assert_eq!(loaded.tailscale_hostname, "local-workspace-mcp");
    }

    #[test]
    fn legacy_settings_file_migrates_to_v2_and_is_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"tunnel_id":"legacy-id","tunnel_api_key":"legacy-secret"}"#,
        )
        .unwrap();
        let loaded = load_app_settings(dir.path()).unwrap();
        assert_eq!(loaded, AppSettings::default());
        let text = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
        assert!(!text.contains("legacy-id"));
        assert!(!text.contains("legacy-secret"));
        assert!(!text.contains("tunnel_api_key"));
        // The migrated file must itself be loadable v2 JSON.
        let reloaded = load_app_settings(dir.path()).unwrap();
        assert_eq!(reloaded, AppSettings::default());
    }

    #[test]
    fn app_settings_roundtrip_preserves_all_fields() {
        let dir = tempfile::tempdir().unwrap();
        let settings = AppSettings {
            version: 6,
            start_on_launch: true,
            tailscale_hostname: "my-machine.tailnet-name.ts.net".into(),
            onboarding_complete: true,
            theme: "dark".into(),
            launch_on_startup: true,
            close_to_tray: false,
            start_minimized_to_tray: true,
            unrestricted_access: false,
            agent_mode: AgentMode::Conservative,
            screen_capture_enabled: true,
            capture_scope: CaptureScope::WindowsOnly,
            visual_verification: false,
            browser_automation_enabled: false,
        };
        save_app_settings(dir.path(), &settings).unwrap();
        let loaded = load_app_settings(dir.path()).unwrap();
        assert_eq!(loaded, settings);
    }

    #[test]
    fn invalid_json_reports_settings_invalid_and_leaves_file_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let broken = "{not json";
        std::fs::write(dir.path().join("settings.json"), broken).unwrap();
        let err = load_app_settings(dir.path()).unwrap_err();
        assert!(err.contains("SETTINGS_INVALID"), "unexpected error: {err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings.json")).unwrap(),
            broken
        );
    }

    #[test]
    fn unknown_extra_fields_in_v2_file_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"version":2,"start_on_launch":false,"tailscale_hostname":"h","onboarding_complete":true,"future_field":{"a":1}}"#,
        )
        .unwrap();
        let loaded = load_app_settings(dir.path()).unwrap();
        assert_eq!(loaded.tailscale_hostname, "h");
        assert!(loaded.onboarding_complete);
    }
}
