import { useRef, useState } from "react";
import { Activity, Gauge } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { UsageHours } from "@/lib/usage";
import { ExecutionTasks } from "@/components/features/dashboard/execution-tasks";
import { UsagePanel } from "@/components/features/dashboard/usage-panel";
import { MonitoringPanel } from "@/components/features/dashboard/monitoring-panel";
import { ConnectionCard } from "@/components/features/dashboard/connection-card";
import { RestrictedSwitch } from "@/components/shared/restricted-switch";
import { EmptyState } from "@/components/shared/empty-state";
import { api, parseErrorMessage } from "../api";
import type { AppSettings, ConnectionStatus, SettingsTab, ViewId, Workspace } from "@/lib/types";

const UNRESTRICTED_BODY =
  "ChatGPT will be able to read, create and edit ANY file in your workspaces — including credentials (.env, *.pem, *.key) — run ANY installed program, and run full PowerShell in every workspace. Execution bounds are lifted too: timeouts up to 24 hours and 32 MiB of output per stream. File tools still check approved roots, but launched programs and PowerShell are not a filesystem sandbox and may reach other files available to your Windows account. Pause blocks new calls; the audit log stays in force. Only enable this if you fully trust the conversations you use it in.";
const UNRESTRICTED_KEYWORD = "UNRESTRICTED";

interface Props {
  connection: ConnectionStatus | null;
  settings: AppSettings | null;
  workspaces: Workspace[];
  /** Persists settings via api.updateAppSettings; App applies the returned value. */
  onSaveSettings: (settings: Partial<Omit<AppSettings,"version">>) => Promise<void>;
  pausePending:boolean;
  onPause:(next:boolean)=>Promise<void>;
  onNavigate?: (view: ViewId, settingsTab?: SettingsTab) => void;
  reportError: (message: string) => void;
}

export default function DashboardPage({
  connection,
  settings,
  workspaces,
  onSaveSettings,
  onPause,
  pausePending,
  onNavigate,
  reportError,
}: Props) {
  // One in-flight lifecycle request at a time; buttons disable while true.
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const [analytics,setAnalytics]=useState<"usage"|"monitoring">("usage");
  const [hours,setHours]=useState<UsageHours>(24);

  async function runLifecycle(action: () => Promise<unknown>) {
    if (busy.current) return;
    busy.current=true;
    setPending(true);
    try {
      await action();
      // The live `connection-status` event drives the UI from here.
    } catch (err) {
      reportError(parseErrorMessage(err));
    } finally {
      busy.current=false;
      setPending(false);
    }
  }

  async function setUnrestricted(next: boolean) {
    if (!settings || busy.current) return;
    busy.current=true;
    setPending(true);
    try {
      await onSaveSettings({ unrestricted_access: next });
    } catch (err) {
      reportError(parseErrorMessage(err));
    } finally {
      busy.current=false;
      setPending(false);
    }
  }

  const paused = connection?.paused === true;
  const unrestrictedOn = settings?.unrestricted_access === true;

  return (
    <div className="grid items-start gap-3 min-[900px]:grid-cols-[minmax(0,1fr)_minmax(260px,320px)] min-[900px]:grid-rows-[auto_auto_1fr] xl:grid-cols-[minmax(0,1fr)_360px]">
      <div className="min-w-0 min-[900px]:col-start-2 min-[900px]:row-start-2">
      {/* The controls that matter day to day. */}
      <div className="grid grid-cols-2 gap-2 min-[900px]:grid-cols-1">
        <RestrictedSwitch
          compact
          id="dash-pause"
          checked={paused}
          disabled={!connection}
          pending={pausePending}
          confirmEnable={false}
          label="Pause MCP access"
          description="Block new calls; keep connection."
          onNote="New calls are blocked; work already running may finish."
          confirmTitle="Pause MCP access?"
          confirmBody="New ChatGPT tool calls will be blocked until you resume. Calls already running may finish. The connection stays online."
          confirmKeyword="PAUSE"
          confirmLabel="Pause access"
          onToggle={onPause}
        />
        <RestrictedSwitch
          compact
          id="dash-unrestricted"
          checked={unrestrictedOn}
          disabled={!settings}
          pending={pending}
          label="Full access"
          description="Bypass workspace and execution safeguards."
          onNote="Guards bypassed. Pause blocks new calls."
          confirmTitle="Enable full access?"
          confirmBody={UNRESTRICTED_BODY}
          confirmKeyword={UNRESTRICTED_KEYWORD}
          confirmLabel="Enable full access"
          onToggle={setUnrestricted}
        />
      </div>
      </div>
      <section aria-label="Analytics" className="min-w-0 space-y-2 min-[900px]:col-start-1 min-[900px]:row-start-1 min-[900px]:row-span-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="sr-only">Analytics</h2>
          <div role="group" aria-label="Analytics section" className="flex gap-0.5 rounded-lg border p-0.5">
            <Button size="sm" variant={analytics==="usage"?"secondary":"ghost"} aria-pressed={analytics==="usage"} onClick={()=>setAnalytics("usage")}><Activity aria-hidden="true" className="size-4"/>Usage</Button>
            <Button size="sm" variant={analytics==="monitoring"?"secondary":"ghost"} aria-pressed={analytics==="monitoring"} onClick={()=>setAnalytics("monitoring")}><Gauge aria-hidden="true" className="size-4"/>Monitoring</Button>
          </div>
        <div role="group" aria-label="Analytics time range" className="flex flex-wrap gap-0.5">
          {([{hours:1,label:"1h"},{hours:24,label:"24h"},{hours:168,label:"7d"},{hours:720,label:"30d"}] as const).map(p=><Button key={p.hours} size="xs" variant={hours===p.hours?"secondary":"ghost"} aria-pressed={hours===p.hours} onClick={()=>setHours(p.hours)}>{p.label}</Button>)}
        </div>
        </div>
        {analytics==="usage"?<UsagePanel hours={hours} workspaces={workspaces} onNavigate={onNavigate}/>:<MonitoringPanel hours={hours} workspaces={workspaces}/>}
      </section>
      <aside aria-label="Connection" className="min-w-0 min-[900px]:col-start-2 min-[900px]:row-start-1">
      {!connection ? (
        <EmptyState title="No connection data" message="Waiting for the local backend…" />
      ) : (
        <ConnectionCard
          compact
          state={connection.state}
          paused={paused}
          unrestricted={unrestrictedOn}
          pending={pending}
          onStart={() => void runLifecycle(api.startConnection)}
          onStop={() => void runLifecycle(api.stopConnection)}
          onRetry={() => void runLifecycle(api.retryConnection)}
          onSignIn={() => {
            if (connection.state.state !== "needs_login") return;
            void api
              .openExternalUrl(connection.state.login_url)
              .catch((err) => reportError(parseErrorMessage(err)));
          }}
          onOpenAdmin={(url) => {
            void api.openExternalUrl(url).catch((err) => reportError(parseErrorMessage(err)));
          }}
        />
      )}

      </aside>
      <aside aria-label="Managed execution" className="min-w-0 min-[900px]:col-start-2 min-[900px]:row-start-3">
      <ExecutionTasks workspaces={workspaces}/>
      </aside>
    </div>
  );
}
