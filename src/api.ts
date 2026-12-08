import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { openExternalLink } from "@/lib/external-links";

import type {
  AppError,
  AppSettings,
  BrowserRuntimeStatus,
  ConnectionStatus,
  DiagnosticsReport,
  ExecutionMode,
  InstallUpdateResult,
  UpdateInfo,
  Workspace,
} from "@/lib/types";

export type {
  AppError,
  AppSettings,
  BrowserRuntimeCapabilities,
  BrowserRuntimeProvisionState,
  BrowserRuntimeStatus,
  ConnectionStatus,
  ConnectionState,
  DiagnosticsReport,
  ExecutionMode,
  InstallUpdateResult,
  ThemePreference,
  UpdateInfo,
  UpdateProgress,
  ViewId,
  Workspace,
} from "@/lib/types";

export interface ExecutionTask { id:string; kind:string; workspace:string; elapsed_ms:number; status:"running"|"cancelling"|"finishing"; matching_active:number }
export interface FinishedExecutionTask {id:string;kind:string;workspace:string;elapsed_ms:number;outcome:"success"|"failed"|"timeout"|"cancelled"|"interrupted"}
export interface ExecutionTasks {limit:number; admitted:number; tasks:ExecutionTask[]; recent:FinishedExecutionTask[]}
export type CancelExecutionResult="requested"|"already_requested"|"finishing"|"not_found";

export interface AuditHistoryPage { events: AuditEvent[]; upper_id: number; next_before: number | null }

export interface AuditEvent {
  id: number;
  ts: string;
  source: string;
  tool?: string | null;
  workspace_id?: string | null;
  op: string;
  decision: string;
  error_code?: string | null;
  path?: string | null;
  detail?: unknown;
}

/**
 * Parses a backend error (a JSON string shaped `{code?, message, detail?}`,
 * or any thrown value) into a structured {@link AppError} with stable codes.
 */
export function parseError(err: unknown): AppError {
  if (typeof err === "string") {
    try {
      const parsed = JSON.parse(err) as Partial<AppError>;
      if (parsed && typeof parsed === "object" && typeof parsed.message === "string") {
        return { code: parsed.code, message: parsed.message, detail: parsed.detail };
      }
    } catch {
      // plain string error
    }
    return { message: err };
  }
  if (err instanceof Error) return { message: err.message };
  return { message: String(err) };
}

/** Convenience for UI messages that only need the human-readable text. */
export function parseErrorMessage(err: unknown): string {
  return parseError(err).message;
}

export const api = {
  computerStatus:()=>invoke<import('@/lib/computer-use').ComputerStatus>('computer_status'),
  computerListWindows:()=>invoke<import('@/lib/computer-use').ComputerWindow[]>('computer_list_windows'),
  computerStartSession:(targetId:string)=>invoke<import('@/lib/computer-use').ComputerStatus>('computer_start_session',{targetId}),
  computerActivateTarget:(activationId:string)=>invoke<import('@/lib/computer-use').ComputerStatus>('computer_activate_target',{activationId}),
  computerStopSession:()=>invoke<import('@/lib/computer-use').ComputerStatus>('computer_stop_session'),
  computerPreview:(observationId:string)=>invoke<string|null>('computer_preview',{observationId}),
  activeExecutionTasks:()=>invoke<ExecutionTasks>("active_execution_tasks"),
  cancelExecutionTask:(id:string)=>invoke<CancelExecutionResult>("cancel_execution_task",{id}),
  monitorSnapshot: (hours: import("@/lib/usage").UsageHours) => invoke<import("@/lib/monitoring").MonitorSnapshot>("monitor_snapshot", { hours }),
  sessionDetail: (id: string, before?: number) => invoke<import("@/lib/monitoring").SessionDetail>("session_detail", { id, before: before ?? null }),
  usageSnapshot: (hours: import("@/lib/usage").UsageHours) => invoke<import("@/lib/usage").UsageSnapshot>("usage_snapshot", { hours }),
  // Workspaces & audit
  addWorkspace: (rootPath: string, name?: string, profile: import("@/lib/permission-profiles").PermissionProfile = "read_only") =>
    invoke<Workspace>("add_workspace", { rootPath, name: name ?? null, profile }),
  setWorkspaceProfile: (id: string, profile: import("@/lib/permission-profiles").PermissionProfile) =>
    invoke<void>("set_workspace_profile", { id, profile }),
  listDrives: () => invoke<string[]>("list_drives"),
  listWorkspaces: () => invoke<Workspace[]>("list_workspaces"),
  setCapabilities: (id: string, canRead: boolean, canWrite: boolean) =>
    invoke<void>("set_capabilities", { id, canRead, canWrite }),
  setExecutionAccess: (id: string, canExecute: boolean, executionMode: ExecutionMode) =>
    invoke<void>("set_execution_access", { id, canExecute, executionMode }),
  removeWorkspace: (id: string) => invoke<void>("remove_workspace", { id }),
  setPaused: (paused: boolean) => invoke<void>("set_paused", { paused }),
  recentAudit: () => invoke<AuditEvent[]>("recent_audit"),
  auditHistoryPage: (upperId:number|null,before:number|null,decision:string|null,query:string) => invoke<AuditHistoryPage>("audit_history_page",{upperId,before,decision,query}),

  // Connection lifecycle
  connectionStatus: () => invoke<ConnectionStatus>("connection_status"),
  startConnection: () => invoke<ConnectionStatus>("start_connection"),
  stopConnection: () => invoke<ConnectionStatus>("stop_connection"),
  retryConnection: () => invoke<ConnectionStatus>("retry_connection"),
  rotateConnectionUrl: () => invoke<ConnectionStatus>("rotate_connection_url"),
  resetTailscaleIdentity: (removeStateDir: boolean, restart: boolean) =>
    invoke<ConnectionStatus>("reset_tailscale_identity", { removeStateDir, restart }),
  connectionDiagnostics: () => invoke<DiagnosticsReport>("connection_diagnostics"),
  tailscaleStateDir: () => invoke<string>("tailscale_state_dir"),

  // Settings
  getAppSettings: () => invoke<AppSettings>("get_app_settings"),
  updateAppSettings: (patch: Partial<Omit<AppSettings,"version">>) =>
    invoke<AppSettings>("update_app_settings", { patch }),

  // Browser automation diagnostics & maintenance (desktop-only; never exposed
  // as MCP tools). Status reads are side-effect free: opening Settings never
  // starts a download or provisioning.
  browserRuntimeStatus: () => invoke<BrowserRuntimeStatus>("browser_runtime_status"),
  setupBrowserRuntime: () => invoke<BrowserRuntimeStatus>("setup_browser_runtime"),
  repairBrowserRuntime: () => invoke<BrowserRuntimeStatus>("repair_browser_runtime"),
  resetBrowserData: () => invoke<BrowserRuntimeStatus>("reset_browser_data"),
  removeBrowserRuntime: () => invoke<BrowserRuntimeStatus>("remove_browser_runtime"),

  // App updates (GitHub Releases)
  appVersion: () => invoke<string>("app_version"),
  checkForUpdate: () => invoke<UpdateInfo>("check_for_update"),
  installUpdate: (expectedTag?: string | null) =>
    invoke<InstallUpdateResult>("install_update", { expectedTag: expectedTag ?? null }),

  /**
   * Opens a validated `http(s)` URL in the system browser (or `window.open`
   * when running outside Tauri IPC). Rejects unsafe schemes and surfaces
   * opener errors cleanly.
   */
  openExternalUrl: async (url: string): Promise<void> => {
    const hasTauri =
      typeof window !== "undefined" &&
      Boolean((window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__);
    await openExternalLink(url, hasTauri ? openUrl : undefined);
  },
};
