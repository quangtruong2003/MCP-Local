import { useMemo, useState } from "react";
import { Loader2, RefreshCw, ScrollText, Search, X, Pause, Play } from "lucide-react";
import { AuditHistory } from "@/components/features/activity/audit-history";
import { AuditCardList, AuditTable } from "@/components/features/activity/audit-table";
import { AuditDetailSheet } from "@/components/features/activity/audit-detail-sheet";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { EmptyState } from "@/components/shared/empty-state";
import { sourceLabel, humanizeOp } from "@/components/features/activity/audit-table";
import { MAX_EVENTS, useAuditEvents } from "../hooks/use-audit";
import type { AuditEvent } from "../api";
import type { SettingsTab, ViewId, Workspace } from "@/lib/types";

type FilterTab = "all" | "allowed" | "blocked" | "errors";

const FILTER_TABS: ReadonlyArray<{ id: FilterTab; label: string }> = [
  { id: "all", label: "All" },
  { id: "allowed", label: "Allowed" },
  { id: "blocked", label: "Blocked" },
  { id: "errors", label: "Errors" },
];

export function matchesFilter(event: AuditEvent, tab: FilterTab): boolean {
  switch (tab) {
    case "all":
      return true;
    case "allowed":
      return event.decision === "allow";
    case "blocked":
      return event.decision === "deny";
    // Only decision "error" is an error; deny rows may carry an error_code
    // without being errors themselves.
    case "errors":
      return event.decision === "error";
  }
}

export function matchesWorkspace(event: AuditEvent, workspaceId: string): boolean {
  return !workspaceId || event.workspace_id === workspaceId;
}

/** Search only the visible audit metadata, never hidden payloads or credentials. */
export function matchesQuery(event: AuditEvent, query: string, workspaceName?: string): boolean {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const haystack = [event.op, humanizeOp(event.op), event.tool, event.path, event.error_code,
    event.source, sourceLabel(event.source), event.decision, workspaceName].filter(Boolean).join(" ").toLowerCase();
  return terms.every((term) => haystack.includes(term));
}

interface Props {
  auditEvents?: AuditEvent[];
  workspaces: Workspace[];
  /** Explicit, event-driven refresh of the audit trail (no polling). */
  onRefresh: () => Promise<void>;
  onNavigate?: (view: ViewId, settingsTab?: SettingsTab) => void;
  reportError: (message: string) => void;
}

export default function ActivityPage({ auditEvents: auditEventsProp, workspaces, onRefresh, onNavigate, reportError }: Props) {
  const storeEvents = useAuditEvents();
  const auditEvents = auditEventsProp ?? storeEvents;
  const [mode,setMode]=useState<"live"|"history">("live");
  const [tab, setTab] = useState<FilterTab>("all");
  const [workspaceFilter, setWorkspaceFilter] = useState("");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<AuditEvent | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [held,setHeld]=useState<AuditEvent[]|null>(null);

  const workspaceNames = useMemo(() => {
    const map = new Map<string, string>();
    for (const ws of workspaces) map.set(ws.id, ws.name);
    return map;
  }, [workspaces]);

  const effectiveWorkspaceFilter =
    workspaceFilter && workspaceNames.has(workspaceFilter) ? workspaceFilter : "";

  const liveRecent = useMemo(() => auditEvents.slice(0, MAX_EVENTS), [auditEvents]);
  const recent=held??liveRecent;
  const pendingCount=useMemo(()=>{if(!held)return 0;const ids=new Set(held.map(e=>e.id));return liveRecent.filter(e=>!ids.has(e.id)).length;},[held,liveRecent]);
  const searched = useMemo(() => recent.filter((event) =>
    matchesWorkspace(event, effectiveWorkspaceFilter) &&
    matchesQuery(event, query, event.workspace_id ? workspaceNames.get(event.workspace_id) : undefined)
  ), [recent, effectiveWorkspaceFilter, query, workspaceNames]);
  const counts = useMemo(() => ({ all: searched.length,
    allowed: searched.filter((event) => matchesFilter(event, "allowed")).length,
    blocked: searched.filter((event) => matchesFilter(event, "blocked")).length,
    errors: searched.filter((event) => matchesFilter(event, "errors")).length,
  }), [searched]);
  const visible = useMemo(() => searched.filter((event) => matchesFilter(event, tab)), [searched, tab]);
  const filtered = tab !== "all" || query.trim().length > 0 || effectiveWorkspaceFilter !== "";
  const clearFilters = () => { setTab("all"); setQuery(""); setWorkspaceFilter(""); };

  async function refresh() {
    setRefreshing(true);
    try {
      await onRefresh();
    } catch (err) {
      reportError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2"><div role="group" aria-label="Activity view" className="flex flex-wrap gap-0.5 rounded-lg border bg-card p-0.5"><Button size="sm" variant={mode==="live"?"secondary":"ghost"} aria-pressed={mode==="live"} onClick={()=>setMode("live")}>Live activity</Button><Button size="sm" variant={mode==="history"?"secondary":"ghost"} aria-pressed={mode==="history"} onClick={()=>setMode("history")}>Audit history</Button></div>{mode==="live"?<Button variant="outline" size="sm" onClick={()=>setHeld(held?null:liveRecent.slice())} aria-pressed={held!==null} aria-label={held?"Resume live activity view":"Hold live activity view"}>{held?<Play aria-hidden="true"/>:<Pause aria-hidden="true"/>}{held?"Resume view":"Hold view"}</Button>:null}</div>
      {mode==="history"?<AuditHistory workspaces={workspaces} onNavigate={onNavigate}/>:<>
      <div className="flex flex-wrap items-center gap-3 rounded-lg border bg-card p-3">
        <div className="flex flex-wrap items-center gap-1" role="group" aria-label="Filter activity">
          {FILTER_TABS.map(({ id, label }) => (
            <Button
              key={id}
              variant={tab === id ? "secondary" : "ghost"}
              size="sm"
              aria-pressed={tab === id}
              onClick={() => setTab(id)}
            >
              {label} <span className="text-xs tabular-nums text-muted-foreground">{counts[id]}</span>
            </Button>
          ))}
        </div>
        <select
          aria-label="Filter by workspace"
          value={effectiveWorkspaceFilter}
          onChange={(event) => setWorkspaceFilter(event.target.value)}
          className="h-9 min-w-0 max-w-full rounded-md border bg-background px-2 text-xs focus-visible:ring-2 focus-visible:ring-ring"
        >
          <option value="">All workspaces</option>
          {workspaces.map((ws) => (
            <option key={ws.id} value={ws.id}>{ws.name}</option>
          ))}
        </select>
        <div className="flex min-w-[min(220px,100%)] flex-1 items-center gap-2">
          <div className="relative min-w-0 flex-1">
            <Search
              aria-hidden="true"
              className="absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground"
            />
            <Input
              type="search"
              placeholder="Search tools, paths, workspaces…"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              className="w-full pl-8 pr-9 [&::-webkit-search-cancel-button]:appearance-none"
              aria-label="Search activity"
            />
            {query ? <button type="button" aria-label="Clear search" onClick={() => setQuery("")} className="absolute right-1 top-1/2 grid size-7 -translate-y-1/2 place-items-center rounded-md text-muted-foreground hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"><X aria-hidden="true" className="size-4" /></button> : null}
          </div>
          <Button variant="secondary" size="icon" onClick={() => void refresh()} disabled={refreshing} aria-label="Refresh activity">
            {refreshing ? <Loader2 aria-hidden="true" className="animate-spin" /> : <RefreshCw aria-hidden="true" />}
          </Button>
        </div>
      </div>

      {held?<div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-warning/30 bg-warning/5 px-3 py-2 text-xs text-warning"><span>View held · MCP and audit recording continue. {pendingCount?`${pendingCount} new record(s) in the current live buffer.`:"No new records in the live buffer."}</span><Button size="xs" variant="ghost" onClick={()=>setHeld(null)}>Resume live</Button></div>:null}
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
        <p aria-live="polite" className="tabular-nums">Showing {visible.length} of {recent.length} recent decisions · newest first · up to {MAX_EVENTS}</p>
        {filtered ? <Button size="xs" variant="ghost" onClick={clearFilters}>Reset filters</Button> : null}
      </div>

      {visible.length === 0 ? (
        <EmptyState
          icon={ScrollText}
          title={recent.length === 0 ? "No activity yet" : "Nothing matches"}
          message={
            recent.length === 0
              ? "Tool calls will appear here once ChatGPT connects."
              : "Try another filter or clear the search."
          }
          action={filtered ? <Button variant="outline" onClick={clearFilters}>Reset filters</Button> : undefined}
        />
      ) : (
        <>
          {/* Desktop/table: real table. Narrow: stacked cards from the same array. */}
          <div className="hidden min-[900px]:block">
            <AuditTable events={visible} workspaceNames={workspaceNames} onOpen={setSelected} />
          </div>
          <div className="min-[900px]:hidden">
            <AuditCardList events={visible} workspaceNames={workspaceNames} onOpen={setSelected} />
          </div>
        </>
      )}

      <AuditDetailSheet
        event={selected}
        workspaceName={selected?.workspace_id ? workspaceNames.get(selected.workspace_id) : undefined}
        onClose={() => setSelected(null)}
        onNavigate={onNavigate}
      />
      </>}
    </div>
  );
}
