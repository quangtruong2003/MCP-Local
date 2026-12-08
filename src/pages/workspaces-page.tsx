import { useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { FolderPlus, HardDrive, Loader2, Search, ShieldAlert, FolderOpen, ShieldCheck, Terminal } from "lucide-react";
import { Dialog, DialogContent, DialogTitle, DialogDescription, DialogFooter } from "@/components/ui/dialog";
import { permissionProfiles, profileFor, profileLabel, type PermissionProfile } from "@/lib/permission-profiles";
import { WorkspaceCard } from "@/components/features/workspaces/workspace-card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ConfirmDialog } from "@/components/shared/confirm-dialog";
import { CopyButton } from "@/components/shared/copy-button";
import { EmptyState } from "@/components/shared/empty-state";
import { api, parseErrorMessage } from "../api";
import type { AppSettings, ExecutionMode, Workspace } from "@/lib/types";

/**
 * Workspaces permission management:
 * one card per workspace exposing exactly three top-level capabilities
 * (Read / Write / Execute), with the execution mode nested under Execute.
 * Backend remains authoritative; the UI merely keeps its own toggles coherent.
 * New folders and drives use an explicit permission profile.
 */

const FULL_POWERSHELL_TITLE = "Enable Full PowerShell?";
const FULL_POWERSHELL_BODY =
  "PowerShell will start in this workspace, but the working directory is not a security sandbox. Scripts may access files, processes, the network, and other resources allowed to your Windows account. Enable this only for workspaces you trust.";
const FULL_COMPUTER_TITLE = "Give ChatGPT full access to this computer?";
const FULL_COMPUTER_BODY =
  "Missing detected drives are registered with Read, Write and Full PowerShell. Existing stored profiles are preserved but overridden while unrestricted mode is active. Unrestricted mode disables sensitive-file filtering and approved-command checks, and raises execution limits across workspaces. Pause and audit stay active. File tools honor workspace boundaries, but PowerShell scripts can access anything allowed by your Windows account.";
const REMOVE_TITLE = "Remove workspace?";
const REMOVE_BODY = "ChatGPT will lose access to this workspace. Files on disk will not be deleted.";

type PendingConfirm =
  | { kind: "full-powershell"; workspace: Workspace }
  | { kind: "full-computer" }
  | { kind: "remove"; workspace: Workspace }
  | null;

interface Props {
  workspaces: Workspace[];
  workspacesLoading?: boolean;
  settings: AppSettings | null;
  /** Refreshes the workspace list from the backend after any mutation. */
  onWorkspacesChanged: () => Promise<void>;
  /** Persists settings; used when granting full computer access. */
  onSaveSettings: (next: Partial<Omit<AppSettings,"version">>) => Promise<void>;
  reportError: (message: string) => void;
}

/** Case-insensitive root comparison so `C:\` matches the stored workspace root. */
function normalizeRoot(path: string) {
  return path.replace(/[\\/]+$/, "").toLowerCase();
}

export default function WorkspacesPage({
  workspaces,
  workspacesLoading = false,
  settings,
  onWorkspacesChanged,
  onSaveSettings,
  reportError,
}: Props) {
  const [query, setQuery] = useState("");
  const [profileFilter,setProfileFilter]=useState<"all"|PermissionProfile|"custom">("all");
  const [order,setOrder]=useState<"name"|"recent">("name");
  const [profileTarget,setProfileTarget]=useState<{path:string;workspace?:Workspace}|null>(null);
  const [profile,setProfile]=useState<PermissionProfile>("read_only");
  const profileBusy=useRef(false);
  const [profileError,setProfileError]=useState<string|null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [fullBusy, setFullBusy] = useState(false);
  const [drives, setDrives] = useState<string[] | null>(null);
  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirm>(null);
  const lastAddedRef = useRef<HTMLElement | null>(null);
  const lastAddedId = useRef<string | null>(null);

  const existingRoots = useMemo(
    () => new Set(workspaces.map((ws) => normalizeRoot(ws.root_path))),
    [workspaces],
  );
  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return workspaces
      .filter(
        (ws) =>
          `${ws.name} ${ws.root_path}`.toLowerCase().includes(needle) &&
          (profileFilter === "all" || profileFor(ws) === profileFilter),
      )
      .sort((a, b) =>
        order === "recent"
          ? b.updated_at.localeCompare(a.updated_at) || a.name.localeCompare(b.name)
          : a.name.localeCompare(b.name),
      );
  }, [workspaces, query, profileFilter, order]);

  // Focus/scroll to the freshly added workspace once it appears in the list.
  useEffect(() => {
    if (!lastAddedId.current) return;
    lastAddedRef.current?.scrollIntoView({ block: "nearest", behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth" });
    lastAddedRef.current?.focus();
    lastAddedId.current = null;
  }, [workspaces]);

  async function addWorkspace() {
    if(adding || fullBusy || busyId) return;
    setAdding(true);
    try {
      const dir = await open({ directory: true, multiple: false, title: "Choose a workspace folder" });
      if (typeof dir === "string") {
        setProfileError(null);
        setProfile("read_only");
        setProfileTarget({path:dir});
      }
    } catch (err) {
      reportError(parseErrorMessage(err));
    } finally {
      setAdding(false);
    }
  }

  function addDrive(drive: string) {
    if (adding || fullBusy || busyId) return;
    setProfileError(null);
    setProfile("read_only");
    setProfileTarget({path:drive});
  }

  async function saveProfile() {
    if (!profileTarget || profileBusy.current || busyId || fullBusy) return;
    profileBusy.current=true;
    setProfileError(null);
    const target=profileTarget;
    setAdding(true);
    try {
      if(target.workspace) await api.setWorkspaceProfile(target.workspace.id,profile);
      else {
        const created=await api.addWorkspace(target.path,undefined,profile);
        setQuery("");setProfileFilter("all");lastAddedId.current=created.id;
      }
      setProfileTarget(null);
      await onWorkspacesChanged();
    } catch(err) {setProfileError(parseErrorMessage(err));}
    finally {profileBusy.current=false;setAdding(false);}
  }

  async function loadDrives() {
    try {
      setDrives(await api.listDrives());
    } catch (err) {
      reportError(parseErrorMessage(err));
    }
  }

  async function grantFullComputerAccess() {
    if (fullBusy || !settings) return;
    setFullBusy(true);
    try {
      const allDrives = await api.listDrives();
      const known = new Set(workspaces.map((ws) => normalizeRoot(ws.root_path)));
      for (const drive of allDrives) {
        if (!known.has(normalizeRoot(drive))) await api.addWorkspace(drive,undefined,"full_powershell");
      }
      if (!settings.unrestricted_access) {
        await onSaveSettings({ unrestricted_access: true });
      }
      await onWorkspacesChanged();
    } catch (err) {
      reportError(parseErrorMessage(err));
      await onWorkspacesChanged();
    } finally {
      setFullBusy(false);
    }
  }

  async function setCapabilities(id: string, canRead: boolean, canWrite: boolean) {
    setBusyId(id);
    try {
      await api.setCapabilities(id, canRead, canWrite);
      await onWorkspacesChanged();
    } catch (err) {
      reportError(parseErrorMessage(err));
    } finally {
      setBusyId(null);
    }
  }

  /**
   * Coherent Read/Write toggle rules:
   * - disabling Read also disables Write,
   * - enabling Write while Read is off also enables Read.
   */
  function toggleCapability(ws: Workspace, cap: "read" | "write") {
    if (busyId) return;
    if (cap === "read") {
      if (ws.can_read) {
        void setCapabilities(ws.id, false, false);
      } else {
        void setCapabilities(ws.id, true, ws.can_write);
      }
    } else {
      const nextWrite = !ws.can_write;
      if (nextWrite && !ws.can_read) {
        void setCapabilities(ws.id, true, true);
      } else {
        void setCapabilities(ws.id, ws.can_read, nextWrite);
      }
    }
  }

  async function applyExecutionAccess(ws: Workspace, canExecute: boolean, mode: ExecutionMode) {
    setBusyId(ws.id);
    try {
      await api.setExecutionAccess(ws.id, canExecute, mode);
      await onWorkspacesChanged();
    } catch (err) {
      reportError(parseErrorMessage(err));
    } finally {
      setBusyId(null);
    }
  }

  function toggleExecute(ws: Workspace) {
    if (busyId) return;
    if (ws.can_execute) {
      // Turning Execute off keeps the stored mode so re-enabling is explicit.
      void applyExecutionAccess(ws, false, ws.execution_mode);
    } else if (ws.execution_mode === "full_powershell") {
      // Re-enabling straight into Full PowerShell still requires confirmation.
      setPendingConfirm({ kind: "full-powershell", workspace: ws });
    } else {
      void applyExecutionAccess(ws, true, "approved_commands");
    }
  }

  function changeMode(ws: Workspace, mode: ExecutionMode) {
    if (busyId || !ws.can_execute || mode === ws.execution_mode) return;
    if (mode === "full_powershell") {
      setPendingConfirm({ kind: "full-powershell", workspace: ws });
    } else {
      void applyExecutionAccess(ws, true, mode);
    }
  }

  function confirmPending() {
    if (!pendingConfirm) return;
    const pending = pendingConfirm;
    setPendingConfirm(null);
    if (pending.kind === "full-powershell") {
      void applyExecutionAccess(pending.workspace, true, "full_powershell");
    } else if (pending.kind === "full-computer") {
      void grantFullComputerAccess();
    } else {
      setBusyId(pending.workspace.id);
      void (async () => {
        try {
          await api.removeWorkspace(pending.workspace.id);
          await onWorkspacesChanged();
        } catch (err) {
          reportError(parseErrorMessage(err));
        } finally {
          setBusyId(null);
        }
      })();
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h2 className="text-sm font-semibold">Approved folders</h2>
          <p className="text-[13px] text-muted-foreground">
            Choose a permission profile when adding a root. New folders default to Read only.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            onClick={() => setPendingConfirm({ kind: "full-computer" })}
            disabled={fullBusy || adding || !!busyId || !settings}
          >
            {fullBusy ? <Loader2 aria-hidden="true" className="animate-spin" /> : <ShieldAlert aria-hidden="true" />}
            Full computer access
          </Button>
          <DropdownMenu
            onOpenChange={(isOpen) => {
              if (isOpen) void loadDrives();
            }}
          >
            <DropdownMenuTrigger asChild>
              <Button variant="outline" disabled={adding || fullBusy || !!busyId}>
                <HardDrive aria-hidden="true" />
                Add drive…
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              {drives === null ? (
                <DropdownMenuItem disabled>Loading drives…</DropdownMenuItem>
              ) : drives.length === 0 ? (
                <DropdownMenuItem disabled>No drives found</DropdownMenuItem>
              ) : (
                drives.map((drive) => {
                  const added = existingRoots.has(normalizeRoot(drive));
                  return (
                    <DropdownMenuItem
                      key={drive}
                      disabled={added || adding}
                      onSelect={() => void addDrive(drive)}
                    >
                      <HardDrive aria-hidden="true" />
                      {drive}
                      {added ? <span className="text-muted-foreground">· added</span> : null}
                    </DropdownMenuItem>
                  );
                })
              )}
            </DropdownMenuContent>
          </DropdownMenu>
          <Button onClick={() => void addWorkspace()} disabled={adding || fullBusy || !!busyId}>
            {adding ? <Loader2 aria-hidden="true" className="animate-spin" /> : <FolderPlus aria-hidden="true" />}
            Add folder…
          </Button>
        </div>
      </div>

      <div className="grid grid-cols-3 gap-1.5 sm:gap-2" aria-label="Workspace summary">
        {([{label:"Approved roots",value:workspaces.length,Icon:FolderOpen},{label:"Stored write access",value:workspaces.filter(w=>w.can_write).length,Icon:ShieldCheck},{label:"Stored execute access",value:workspaces.filter(w=>w.can_execute).length,Icon:Terminal}]).map(({label,value,Icon})=><div key={label} className="min-w-0 rounded-lg border bg-card p-2.5 sm:p-3"><Icon aria-hidden="true" className="mb-1 size-4 text-muted-foreground"/><p className="text-[11px] leading-tight text-muted-foreground sm:text-xs">{label}</p><p className="mt-0.5 text-lg font-semibold tabular-nums sm:text-xl">{value}</p></div>)}
      </div>
      {workspaces.length > 0 ? (
        <div className="flex flex-wrap items-center gap-2 rounded-lg border bg-card p-3">
          <div className="relative min-w-[160px] flex-1">
            <Search aria-hidden="true" className="absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input type="search" value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Find a folder or drive…" aria-label="Search workspaces" className="pl-8" />
          </div>
          <select aria-label="Filter stored permission profile" value={profileFilter} onChange={e=>setProfileFilter(e.target.value as typeof profileFilter)} className="h-9 min-w-0 max-w-full rounded-md border bg-background px-2 text-xs focus-visible:ring-2 focus-visible:ring-ring"><option value="all">All profiles</option>{permissionProfiles.map(p=><option key={p.id} value={p.id}>{p.label}</option>)}<option value="custom">Custom</option></select>
          <select aria-label="Sort workspaces" value={order} onChange={e=>setOrder(e.target.value as typeof order)} className="h-9 min-w-0 max-w-full rounded-md border bg-background px-2 text-xs focus-visible:ring-2 focus-visible:ring-ring"><option value="name">Name A–Z</option><option value="recent">Recently updated</option></select>
          <p aria-live="polite" className="w-full text-xs tabular-nums text-muted-foreground">Showing {visible.length} of {workspaces.length} approved roots</p>
        </div>
      ) : null}
      {workspacesLoading && workspaces.length === 0 ? (
        <div role="status" aria-label="Loading workspaces" className="grid items-start gap-3 min-[850px]:grid-cols-2">
          <span className="sr-only">Loading workspaces…</span>
          {Array.from({ length: 2 }, (_, i) => (
            <div key={i} aria-hidden="true" className="flex flex-col gap-3 rounded-xl border bg-card p-4 sm:p-5">
              <div className="space-y-1.5">
                <span className="block h-4 w-36 animate-pulse rounded bg-muted" />
                <span className="block h-3 w-56 animate-pulse rounded bg-muted" />
              </div>
              <div className="space-y-2 rounded-md border p-3">
                <span className="block h-8 w-full animate-pulse rounded bg-muted/60" />
                <span className="block h-8 w-full animate-pulse rounded bg-muted/60" />
                <span className="block h-8 w-full animate-pulse rounded bg-muted/60" />
              </div>
            </div>
          ))}
        </div>
      ) : settings?.unrestricted_access ? (
        <div className="space-y-3 rounded-lg border bg-card/30 p-4">
          <p className="text-sm font-medium">Approved roots · Full access active</p>
          <p className="text-xs text-muted-foreground">Workspace boundaries still apply to file tools. PowerShell is not confined to these folders. Per-workspace controls are unavailable while full access is enabled.</p>
          {visible.length ? <ul className={"grid gap-2 sm:grid-cols-2 "+(visible.length>2?"xl:grid-cols-3":"")}>{visible.map((ws) => <li key={ws.id} className="min-w-0 rounded-lg border bg-card p-4"><div className="flex items-start justify-between gap-2"><div className="flex min-w-0 items-start gap-2"><FolderOpen aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-primary"/><p className="min-w-0 break-words text-sm font-medium">{ws.name}</p></div><CopyButton value={ws.root_path} label="Copy path" /></div><code className="mt-1 block break-all text-xs text-muted-foreground">{ws.root_path}</code><p className="mt-2 text-xs text-muted-foreground">Stored profile · {profileLabel(ws)}</p></li>)}</ul> : <div className="flex flex-wrap items-center gap-2"><p className="text-sm text-muted-foreground">{workspaces.length ? "No matching roots." : "No approved roots."}</p>{workspaces.length?<Button size="sm" variant="outline" onClick={()=>{setQuery("");setProfileFilter("all");}}>Clear filters</Button>:null}</div>}
        </div>
      ) : workspaces.length === 0 ? (
        <EmptyState
          icon={FolderPlus}
          title="No workspaces yet"
          message="Add a folder or drive to let ChatGPT work with files inside that boundary."
        />
      ) : visible.length === 0 ? (
        <EmptyState icon={Search} title="No matching workspaces" message="Try another folder name, path or stored profile." action={<Button variant="outline" onClick={() => {setQuery("");setProfileFilter("all");}}>Clear filters</Button>} />
      ) : (
        <div className={"grid items-start gap-3 min-[850px]:grid-cols-2 "+(visible.length>2?"min-[1600px]:grid-cols-3":"")}>
          {visible.map((ws) => (
            <WorkspaceCard
              key={ws.id}
              ws={ws}
              busy={!!busyId || adding || fullBusy}
              onProfile={(target)=>{setProfileError(null);const current=profileFor(target);setProfile(current==="custom"?"read_only":current);setProfileTarget({path:target.root_path,workspace:target});}}
              registerRef={
                lastAddedId.current === ws.id ? (node) => (lastAddedRef.current = node) : undefined
              }
              onToggleCapability={toggleCapability}
              onToggleExecute={toggleExecute}
              onChangeMode={changeMode}
              onRemove={(target) => setPendingConfirm({ kind: "remove", workspace: target })}
            />
          ))}
        </div>
      )}

      <Dialog open={!!profileTarget} onOpenChange={o=>{if(!o&&!adding)setProfileTarget(null);}}>
        <DialogContent className="max-h-[85dvh] overflow-y-auto gap-3 p-4 sm:p-5" showCloseButton={!adding}>
          <DialogTitle>{profileTarget?.workspace?"Change permission profile":"Add approved root"}</DialogTitle>
          <DialogDescription className="break-all">{profileTarget?.path}</DialogDescription>
          <fieldset className="space-y-2" disabled={adding}>
            <legend className="mb-2 text-xs text-muted-foreground">Choose the minimum permissions required.</legend>
            {permissionProfiles.map(p=><label key={p.id} className={"flex cursor-pointer items-start gap-3 rounded-md border p-3 text-sm transition-colors "+(profile===p.id?"border-primary bg-muted":"hover:bg-muted/50")}><input type="radio" name="permission-profile" value={p.id} checked={profile===p.id} onChange={()=>setProfile(p.id)} className="mt-1 accent-primary"/><span className="min-w-0"><span className="block font-medium">{p.label}</span><span className="block text-xs text-muted-foreground">{p.description}</span></span></label>)}
          </fieldset>
          {settings?.unrestricted_access?<p role="status" className="text-xs text-warning">Global unrestricted access overrides stored workspace permissions until disabled.</p>:null}
          {profile==="developer"||profile==="full_powershell"?<p className="text-xs text-warning">Programs are not filesystem sandboxed and may reach other resources allowed by your Windows account.</p>:null}
          {profileError?<p role="alert" className="rounded-md border border-destructive/40 p-2 text-xs text-destructive break-words">{profileError}</p>:null}
          <DialogFooter><Button variant="outline" disabled={adding} onClick={()=>setProfileTarget(null)}>Cancel</Button><Button disabled={adding} onClick={()=>void saveProfile()}>{adding?"Saving…":profileTarget?.workspace?"Apply profile":"Add workspace"}</Button></DialogFooter>
        </DialogContent>
      </Dialog>

      <ConfirmDialog
        open={pendingConfirm?.kind === "full-powershell"}
        title={FULL_POWERSHELL_TITLE}
        message={FULL_POWERSHELL_BODY}
        tone="warning"
        confirmLabel="Enable Full PowerShell"
        onCancel={() => setPendingConfirm(null)}
        onConfirm={confirmPending}
      />

      <ConfirmDialog
        open={pendingConfirm?.kind === "full-computer"}
        title={FULL_COMPUTER_TITLE}
        message={FULL_COMPUTER_BODY}
        tone="danger"
        confirmLabel="Give full access"
        onCancel={() => setPendingConfirm(null)}
        onConfirm={confirmPending}
      />

      <ConfirmDialog
        open={pendingConfirm?.kind === "remove"}
        title={REMOVE_TITLE}
        message={REMOVE_BODY}
        tone="danger"
        confirmLabel="Remove"
        onCancel={() => setPendingConfirm(null)}
        onConfirm={confirmPending}
      />
    </div>
  );
}
