export type ViewId = "dashboard" | "workspaces" | "activity" | "settings";

/** Sub-sections of the Settings tab. */
export type SettingsTab = "general" | "connection" | "browser" | "agent" | "computer" | "diagnostics";

export type ThemePreference = "system" | "light" | "dark";
export type AgentMode = "autonomous" | "conservative";
export type CaptureScope = "windows_and_displays" | "windows_only";
/**
 * Provisioning state of the managed WSL2 Lightpanda runtime, mirrored from
 * `RuntimeProvisionState` in src-tauri/src/browser/runtime.rs.
 */
export type BrowserRuntimeProvisionState =
  | "uninitialized"
  | "checking_host"
  | "wsl_install_required"
  | "installing_wsl"
  | "reboot_required"
  | "distro_install_required"
  | "installing_distro"
  | "lightpanda_install_required"
  | "installing_lightpanda"
  | "verifying_runtime"
  | "ready"
  | "repair_required"
  | "unsupported_host";

/** Truthful capability flags for the Lightpanda backend. */
export interface BrowserRuntimeCapabilities {
  native_mcp: boolean;
  native_http_sessions: boolean;
  full_native_tool_parity: boolean;
  visual_rendering: boolean;
  screenshots: boolean;
}

/**
 * Redacted browser runtime diagnostics from `browser_runtime_status`.
 * Never contains the loopback port, session IDs, active URLs, history,
 * cookies, PandaScript contents, or absolute host paths.
 */
export interface BrowserRuntimeStatus {
  enabled: boolean;
  running: boolean;
  backend: "lightpanda";
  transport: "private_http";
  runtime_state: BrowserRuntimeProvisionState;
  lightpanda_version: string | null;
  native_tool_count: number;
  contract_verified: boolean;
  wsl_installed: boolean;
  distro_ready: boolean;
  reboot_required: boolean;
  repair_required: boolean;
  capabilities: BrowserRuntimeCapabilities;
}

/** Versioned app settings persisted by the backend (`version: 6`). */
export interface AppSettings {
  version: number;
  start_on_launch: boolean;
  tailscale_hostname: string;
  onboarding_complete: boolean;
  theme: ThemePreference;
  launch_on_startup: boolean;
  close_to_tray: boolean;
  start_minimized_to_tray: boolean;
  unrestricted_access: boolean;
  agent_mode: AgentMode;
  screen_capture_enabled: boolean;
  capture_scope: CaptureScope;
  visual_verification: boolean;
  browser_automation_enabled: boolean;
}

// --- Backend contracts (mirror crates/core/src/models.rs serde output) ---

export type ExecutionMode = "approved_commands" | "full_powershell";

export interface Workspace {
  id: string;
  name: string;
  root_path: string;
  can_read: boolean;
  can_write: boolean;
  can_execute: boolean;
  execution_mode: ExecutionMode;
  created_at: string;
  updated_at: string;
}

/**
 * Mirrors src-tauri/src/connection/state.rs `ConnectionState`
 * (serde tag = "state", snake_case variants).
 */
export type ConnectionState =
  | { state: "stopped" }
  | { state: "starting_server" }
  | { state: "starting_tunnel" }
  | { state: "needs_login"; login_url: string }
  | { state: "needs_funnel_permission"; message: string }
  | { state: "needs_https_setup"; message: string }
  | { state: "verifying"; fqdn: string }
  | { state: "online"; fqdn: string; endpoint: string }
  | { state: "degraded"; fqdn?: string | null; message: string }
  | { state: "stopping" }
  | { state: "error"; code: string; message: string };

/** Snapshot pushed on the `connection-status` event and returned by commands. */
export interface ConnectionStatus {
  state: ConnectionState;
  local_port: number;
  paused: boolean;
}

/** Structured shape backend errors are serialized into ({code,message,detail}). */
export interface AppError {
  code?: string;
  message: string;
  detail?: unknown;
}

/** Redacted MCP lifecycle event. Session ids and tool schemas are fingerprints only. */
export interface McpDiagnosticEvent {
  seq: number;
  ts_unix_ms: number;
  kind: string;
  handler_instance_id?: number;
  protocol_version?: string;
  tool_name?: string;
  tool_count?: number;
  schema_sha256?: string;
  schema_matches_baseline?: boolean;
  http_method?: string;
  http_path?: string;
  request_session_fingerprint?: string;
  response_session_fingerprint?: string;
  http_status?: number;
  duration_ms?: number;
  resource_label?: string;
  resource_ok?: boolean;
}

export interface McpDiagnosticsSnapshot {
  baseline_tool_count: number;
  baseline_schema_sha256: string;
  schema_change_count: number;
  handler_instance_count: number;
  log_dropped?: number;
  recent_events: McpDiagnosticEvent[];
}

/** Redacted diagnostics report from `connection_diagnostics`. */
export interface DiagnosticsReport {
  app_version: string;
  connection_state: string;
  local_port: number;
  fqdn: string | null;
  paused: boolean;
  workspace_count: number;
  recent_sidecar_logs: string[];
  mcp_diagnostics: McpDiagnosticsSnapshot;
}

/** GitHub Releases check snapshot from `check_for_update`. */
export interface UpdateInfo {
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  release_tag: string | null;
  release_name: string | null;
  release_notes: string | null;
  release_url: string | null;
  published_at: string | null;
  installer_name: string | null;
  installer_size: number | null;
  has_sha256: boolean;
  can_install_in_app: boolean;
}

/** Live progress pushed on the `update-progress` event while installing. */
export interface UpdateProgress {
  stage: "checking" | "downloading" | "verifying" | "launching" | "done" | string;
  downloaded_bytes: number;
  total_bytes: number | null;
}

/** Returned by `install_update` once the verified installer has been launched. */
export interface InstallUpdateResult {
  version: string;
  release_tag: string;
  installer_name: string;
  sha256: string;
  sha256_verified: boolean;
  installer_launched: boolean;
}

export const VIEW_META: Record<ViewId, { title: string; subtitle: string }> = {
  dashboard: {
    title: "Dashboard",
    subtitle: "Your connection and the controls that matter.",
  },
  workspaces: {
    title: "Workspaces",
    subtitle: "Folders ChatGPT can reach, and what it may do inside them.",
  },
  activity: {
    title: "Activity",
    subtitle: "Recent tool calls and decisions.",
  },
  settings: {
    title: "Settings",
    subtitle: "App, connection, browser and agent options.",
  },
};
