import { memo, useCallback, useMemo, useState } from "react";
import { Activity, Cpu, HeartPulse, History, RefreshCw, ChevronLeft, ChevronRight, ChevronDown, Search, CircleDot } from "lucide-react";
import { Card } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useMonitoring,useSessionDetail } from "@/hooks/use-monitoring";
import { formatBytes,formatCount,formatCompact,formatMs,type UsageHours } from "@/lib/usage";
import { duration,isStale,pct,percent,resourceValues,sampleSlots,statusLabel,type HealthBucket,type MonitorSnapshot,type ResourceMetric,type SessionSummary } from "@/lib/monitoring";
import type { Workspace } from "@/lib/types";

const tabs=[{id:"system",label:"System resources",Icon:Cpu},{id:"health",label:"Connection health",Icon:HeartPulse},{id:"sessions",label:"Session timeline",Icon:History}] as const;
type Tab=typeof tabs[number]["id"];
const localTime=(ts:number)=>new Date(ts*1000).toLocaleString();
const bytes=(n:number|null|undefined)=>n==null?"—":formatBytes(n);
const rate=(n:number|null|undefined)=>n==null?"—":formatBytes(n)+"/s";
const stateTone=(s:string)=>s==="online"?"text-success":s==="error"||s==="degraded"?"text-warning":"text-muted-foreground";
function Stat({label,value,detail}:{label:string;value:string;detail?:string}){
  return <div className="flex min-w-0 flex-col rounded-lg border bg-background/35 p-2.5"><p className="text-xs text-muted-foreground">{label}</p><p className="mt-auto break-words pt-1 text-lg font-semibold tabular-nums sm:text-xl" title={value}>{value}</p>{detail?<p className="mt-1 break-words text-xs text-muted-foreground">{detail}</p>:null}</div>;
}
function MonitoringSkeleton(){
  return (
    <div role="status" aria-label="Loading monitoring" className="space-y-3">
      <span className="sr-only">Loading monitoring…</span>
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 2xl:grid-cols-4" aria-hidden="true">
        {Array.from({ length: 7 }, (_, i) => (
          <div key={i} className="flex min-w-0 flex-col gap-2 rounded-lg border bg-background/35 p-2.5">
            <span className="h-3.5 w-2/3 animate-pulse rounded bg-muted" />
            <span className="h-6 w-1/2 animate-pulse rounded bg-muted" />
            <span className="h-3 w-3/4 animate-pulse rounded bg-muted" />
          </div>
        ))}
      </div>
      <div className="space-y-2" aria-hidden="true">
        <span className="block h-4 w-32 animate-pulse rounded bg-muted" />
        <div className="h-28 w-full animate-pulse rounded bg-muted/60" />
      </div>
    </div>
  );
}
const ResourceHistory = memo(function ResourceHistory({data}:{data:MonitorSnapshot}){
  const [metric,setMetric]=useState<ResourceMetric>("cpu");const [selected,setSelected]=useState<number|null>(null);
  const labels=metric==="cpu"||metric==="memory"?["Host","Manager tree"]:metric==="io"?["Read","Write"]:["Receive","Send"];
  const percentage=metric==="cpu"||metric==="memory";
  const slots=useMemo(()=>sampleSlots(data.resources,data.since,data.until),[data.resources,data.since,data.until]);
  const { values, max, peak } = useMemo(() => {
    const vals = slots.map((s) => (s ? resourceValues(s, metric) : [null, null]));
    const flatMax = Math.max(0, ...vals.flat().map((v) => v ?? 0));
    return {
      values: vals,
      max: percentage ? 100 : Math.max(1, flatMax),
      peak: flatMax,
    };
  }, [slots, metric, percentage]);
  const display=(v:number|null)=>percentage?pct(v):rate(v);
  const index=selected??slots.reduce((last,s,i)=>s===null?last:i,-1);
  return <section className="space-y-3">
    <div className="flex flex-wrap items-center justify-between gap-2"><h3 className="text-sm font-semibold">Resource history</h3>
      <div role="group" aria-label="Resource metric" className="flex flex-wrap gap-1">{(["cpu","memory","io","network"] as const).map(m=><Button key={m} size="xs" variant={m===metric?"secondary":"ghost"} aria-pressed={m===metric} onClick={()=>{setMetric(m);setSelected(null);}}>{m==="cpu"?"CPU":m==="io"?"Process I/O":statusLabel(m)}</Button>)}</div>
    </div>
    <div className="flex flex-wrap items-center gap-3 text-xs text-muted-foreground"><span><span className="mr-1 inline-block size-2 rounded-sm bg-primary"/>{labels[0]}</span><span><span className="mr-1 inline-block size-2 rounded-sm bg-teal-500"/>{labels[1]}</span><span className="ml-auto">{percentage?"0–100%":"Peak "+rate(peak)}</span></div>
    <div className="flex h-28 items-end gap-px border-b" role="group" aria-label="Resource history chart">
      {slots.map((s,i)=><button key={i} type="button" disabled={!s} onFocus={()=>setSelected(i)} onMouseEnter={()=>setSelected(i)} onClick={()=>setSelected(i)} aria-label={s?localTime(s.ts)+": "+labels[0]+" "+display(values[i][0])+", "+labels[1]+" "+display(values[i][1]):"No sample"} aria-pressed={selected===i} className={"flex h-full min-w-0 flex-1 items-end justify-center gap-px rounded-sm hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default disabled:hover:bg-transparent"+(selected===i?" bg-primary/10 ring-1 ring-inset ring-primary/40":"")}>
        {values[i].map((v,j)=>v==null?null:<span key={j} className={"w-[44%] origin-bottom rounded-t-sm transition-[scale] duration-150 "+(j===0?"bg-primary":"bg-teal-500")} style={{height:"100%",scale:"1 "+Math.min(1,Math.max(v>0?.01:0,v/max))}}/>)}
      </button>)}
    </div>
    <p className="text-xs text-muted-foreground tabular-nums">{index>=0&&slots[index]?localTime(slots[index]!.ts)+" · "+labels[0]+" "+display(values[index][0])+" · "+labels[1]+" "+display(values[index][1]):"No samples in this range yet."} · Latest sample per interval; gaps are not zero.</p>
  </section>;
});
function SystemPanel({data}:{data:MonitorSnapshot}){
  const r=data.latest_resource;
  const stale=isStale(r?.ts,data.until);
  return <section className="space-y-3" aria-label="System resource monitor">
    {stale?<p role="status" className="rounded-md border p-3 text-xs text-muted-foreground">{r?"Last resource sample is stale; showing last recorded values.":"Collecting the first resource sample…"}</p>:null}
    <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 2xl:grid-cols-4">
      <Stat label="Host CPU" value={pct(r?.host_cpu??null)} detail="All logical processors"/>
      <Stat label="Host RAM" value={r?pct(percent(r.host_ram,r.host_ram_total)):"—"} detail={r?bytes(r.host_ram)+" / "+bytes(r.host_ram_total):undefined}/>
      <Stat label="Manager tree CPU" value={pct(r?.tree_cpu??null)} detail="Normalized to host capacity"/>
      <Stat label="Manager tree RAM" value={bytes(r?.tree_ram)} detail={r?formatCount(r.tree_processes)+" processes · summed RSS":undefined}/>
      <Stat label="Process read / write" value={rate(r?.tree_read_bps)} detail={"Write: "+rate(r?.tree_write_bps)}/>
      <Stat label="Host network receive" value={rate(r?.host_rx_bps)} detail={"Send: "+rate(r?.host_tx_bps)}/>
      <Stat label="Data volume free" value={bytes(r?.disk_available)} detail={r?.disk_total!=null?"of "+bytes(r.disk_total):"Volume unavailable"}/>
    </div>
    <ResourceHistory data={data}/>
    <p className="text-xs leading-relaxed text-muted-foreground">Samples every ~15 seconds, even when the window is hidden. Manager tree includes observed descendants; shared RAM may be counted more than once, short-lived or detached processes may be missed. Process I/O is OS-reported; network sums host interfaces (including virtual ones), not MCP-only traffic.</p>
  </section>;
}
const HealthHistoryChart = memo(function HealthHistoryChart({
  buckets,
  since,
  until,
}: {
  buckets: HealthBucket[];
  since: number;
  until: number;
}) {
  const [selected, setSelected] = useState<number | null>(null);
  const bars = useMemo(() => {
    const span = Math.max(1, (until - since) / 24);
    return buckets.map((b) => {
      const up = Math.min(100, (b.online / span) * 100);
      const other = Math.min(100 - up, Math.max(0, ((b.observed - b.online) / span) * 100));
      return { up, other };
    });
  }, [buckets, since, until]);
  const bucket = selected === null ? undefined : buckets[selected];
  return (
    <section className="space-y-2">
      <h3 className="text-sm font-semibold">Connection history</h3>
      <div className="flex flex-wrap gap-3 text-xs text-muted-foreground">
        <span><span className="mr-1 inline-block size-2 rounded-sm bg-teal-500"/>Online</span>
        <span><span className="mr-1 inline-block size-2 rounded-sm bg-amber-500"/>Other states</span>
        <span><span className="mr-1 inline-block size-2 rounded-sm bg-muted"/>Unknown</span>
      </div>
      <div className="flex h-12 gap-px" role="group" aria-label="Connection history chart">
        {buckets.map((b, i) => (
          <button
            key={i}
            type="button"
            onClick={() => setSelected(i)}
            onFocus={() => setSelected(i)}
            onMouseEnter={() => setSelected(i)}
            aria-pressed={selected === i}
            aria-label={localTime(b.start) + ", online " + duration(b.online) + ", observed " + duration(b.observed)}
            className="flex h-full min-w-0 flex-1 flex-col justify-end overflow-hidden rounded-sm bg-muted focus-visible:ring-2 focus-visible:ring-ring"
          >
            <span className="w-full bg-amber-500" style={{ height: bars[i].other + "%" }} />
            <span className="w-full bg-teal-500" style={{ height: bars[i].up + "%" }} />
          </button>
        ))}
      </div>
      {bucket ? (
        <p className="text-xs text-muted-foreground">
          {localTime(bucket.start)} · {duration(bucket.online)} online / {duration(bucket.observed)} observed · {bucket.successful}/{bucket.probes} successful probes · Avg. {bucket.average_probe_ms == null ? "—" : formatMs(bucket.average_probe_ms)}
        </p>
      ) : (
        <p className="text-xs text-muted-foreground">Select an interval to inspect coverage and probe results.</p>
      )}
    </section>
  );
});
function HealthPanel({data}:{data:MonitorSnapshot}){
  const h=data.health;const stale=isStale(h.latest_state?.ts,data.until);
  const last=h.latest_probe;const probeStale=isStale(last?.ts,data.until,90);
  const coverage=percent(h.observed_seconds,data.until-data.since);
  const online=percent(h.online_seconds,h.observed_seconds);
  return <section className="space-y-3" aria-label="Connection health history">
    <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border p-3">
      <div className="min-w-0"><p className="text-xs text-muted-foreground">Manager state</p><p className={"flex items-center gap-2 font-semibold "+(stale?"text-muted-foreground":stateTone(h.latest_state?.state??""))}><CircleDot className="size-4 shrink-0" aria-hidden="true"/>{stale?"Unknown / stale":statusLabel(h.latest_state!.state)}{!stale&&h.latest_state?.paused?" · Access paused":""}</p></div>
      <div className="min-w-0 text-right"><p className="text-xs text-muted-foreground">Last HTTPS health probe</p><p className={"text-sm font-medium "+(!last||probeStale?"text-muted-foreground":last.outcome==="ok"?"text-success":"text-warning")}>{last?statusLabel(last.outcome)+" · "+formatMs(last.duration_ms):"Not measured"}{last&&probeStale?" · Stale":""}</p>{last?<p className="text-xs text-muted-foreground">{localTime(last.ts)}</p>:null}</div>
    </div>
    <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 2xl:grid-cols-4">
      <Stat label="Observed online share" value={pct(online)} detail={duration(h.online_seconds)+" online"}/>
      <Stat label="Observation coverage" value={pct(coverage)} detail={duration(h.unknown_seconds)+" unknown"}/>
      <Stat label="HTTPS probe success" value={pct(percent(h.successful_probes,h.probes))} detail={h.successful_probes+" / "+h.probes+" attempts"}/>
      <Stat label="Avg. successful probe" value={h.average_probe_ms==null?"—":formatMs(h.average_probe_ms)} detail="Direct public HTTPS"/>
      <Stat label="Recorded state changes" value={formatCount(h.state_changes)} detail="Includes app startup state"/>
      <Stat label="Online with access paused" value={duration(h.paused_seconds)} detail="Within observed intervals"/>
    </div>
    <HealthHistoryChart buckets={h.buckets} since={data.since} until={data.until} />
    <section className="space-y-2"><h3 className="text-sm font-semibold">Recent state changes</h3>
      {!h.transitions.length?<p className="text-xs text-muted-foreground">No recorded transitions in this range.</p>:<div className="max-h-64 space-y-1 overflow-y-auto overscroll-contain">{h.transitions.map((e,i)=><div key={e.ts+"-"+i} className="flex flex-wrap items-center justify-between gap-2 rounded-md border px-3 py-2 text-xs"><span className={"font-medium "+stateTone(e.state)}>{statusLabel(e.state)}{e.paused?" · Paused":""}</span><span className="text-muted-foreground">{localTime(e.ts)}</span></div>)}</div>}
    </section>
    <section className="space-y-2"><h3 className="text-sm font-semibold">Recent HTTPS probes</h3>
      {!h.recent_probes.length?<p className="text-xs text-muted-foreground">No public health probes in this range.</p>:<div className="max-h-56 space-y-1 overflow-y-auto overscroll-contain">{h.recent_probes.map((p,i)=><div key={p.ts+"-"+i} className="flex flex-wrap items-center justify-between gap-2 rounded-md border px-3 py-2 text-xs"><span className={p.outcome==="ok"?"font-medium text-success":"font-medium text-warning"}>{statusLabel(p.outcome)} · {formatMs(p.duration_ms)}</span><span className="text-muted-foreground">{localTime(p.ts)}</span></div>)}</div>}
    </section>
    <p className="text-xs leading-relaxed text-muted-foreground">State transitions plus 15-second heartbeats; gaps longer than 45 seconds and app restarts remain unknown. Direct HTTPS probe every minute while online, without retries or changing connection state. Observed online share is not an external uptime SLA.</p>
  </section>;
}
function SessionDetails({session}:{session:SessionSummary}){
  const [cursors,setCursors]=useState<(number|undefined)[]>([undefined]);
  const before=cursors[cursors.length-1];const result=useSessionDetail(session.id,before);const detail=result?.data;
  return <div className="space-y-3 border-t bg-muted/25 p-3">
    {result?.error?<div role="status" className="flex flex-wrap items-center justify-between gap-2 text-xs text-warning"><span>{result.error}{detail?" · Showing last available page.":""}</span><Button size="xs" variant="outline" onClick={result.refresh} disabled={result.refreshing}>Retry</Button></div>:null}
    {!detail&&!result?.error?<div role="status" aria-label="Loading timeline" className="space-y-2"><span className="sr-only">Loading timeline…</span><span className="block h-12 animate-pulse rounded-md bg-muted/60"/><span className="block h-12 animate-pulse rounded-md bg-muted/60"/></div>:null}
    {detail?<><div className="flex flex-wrap items-center justify-between gap-2"><p className="text-xs font-medium">Call timeline · page {cursors.length}</p><div className="flex gap-1"><Button size="icon-sm" variant="outline" aria-label="Newer timeline page" disabled={cursors.length===1} onClick={()=>setCursors(c=>c.slice(0,-1))}><ChevronLeft aria-hidden="true"/></Button><Button size="icon-sm" variant="outline" aria-label="Older timeline page" disabled={detail.next_before===null} onClick={()=>{if(detail.next_before!==null)setCursors(c=>[...c,detail.next_before!]);}}><ChevronRight aria-hidden="true"/></Button></div></div>
      {before===undefined?detail.active.map(a=><div key={"active-"+a.id} className="min-w-0 rounded-md border bg-card p-2 text-xs"><span className="break-all font-medium">{a.tool}</span> <span className="text-success">Running</span><p className="text-muted-foreground">Started {localTime(a.started_at)}</p></div>):null}
      {!detail.events.length&&!detail.active.length?<p className="text-xs text-muted-foreground">No retained calls for this session.</p>:null}
      <div className="max-h-96 space-y-2 overflow-y-auto overscroll-contain">{detail.events.map(e=><div key={e.id} className="min-w-0 rounded-md border bg-card p-2 text-xs"><div className="flex flex-wrap justify-between gap-2"><span className="min-w-0 break-all font-medium">{e.tool}</span><span className={e.outcome==="success"?"text-success":e.outcome==="incomplete"?"text-muted-foreground":"text-warning"}>{statusLabel(e.outcome)}</span></div><p className="mt-1 text-muted-foreground">{localTime(e.started_at)} → {localTime(e.ended_at)}</p><p className="mt-1 tabular-nums text-muted-foreground">{formatMs(e.duration_ms)} · {formatCount(e.tokens_in)} in · {formatCount(e.tokens_out)} out</p></div>)}</div>
    </>:null}
  </div>;
}
function SessionsPanel({data,workspaces}:{data:MonitorSnapshot;workspaces:Workspace[]}){
  const [query,setQuery]=useState("");const [activeOnly,setActiveOnly]=useState(false);const [expanded,setExpanded]=useState<string|null>(null);
  const workspaceNames=useMemo(()=>new Map(workspaces.map(w=>[w.id,w.name])),[workspaces]);
  const name=useCallback((id:string)=>id?workspaceNames.get(id)??"Removed / unknown workspace":"General activity",[workspaceNames]);
  const sessions=data.sessions.filter(s=>(!activeOnly||s.active>0)&&[name(s.workspace),s.workspace,s.id].some(v=>v.toLowerCase().includes(query.trim().toLowerCase())));
  return <section className="space-y-3" aria-label="Session timeline">
    <p className="text-xs leading-relaxed text-muted-foreground">Activity sessions are grouped by workspace until 15 minutes of inactivity, or app restart. Stateless MCP does not expose actual ChatGPT conversation IDs. Counts include retained calls for the entire matching session.</p>
    <div className="flex flex-wrap items-center gap-2"><div className="relative min-w-0 flex-1"><Search aria-hidden="true" className="absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground"/><Input aria-label="Search activity sessions" placeholder="Search workspace or session…" className="pl-8" value={query} onChange={e=>setQuery(e.target.value)}/></div><Button size="sm" variant={activeOnly?"secondary":"outline"} aria-pressed={activeOnly} onClick={()=>setActiveOnly(v=>!v)}>Active only</Button></div>
    <p aria-live="polite" className="text-xs text-muted-foreground">{sessions.length} displayed session(s){data.sessions_truncated?" · Latest 50 retained groups; narrow the time range for more.":""}</p>
    {!sessions.length?<p className="rounded-md border p-4 text-sm text-muted-foreground">{data.sessions.length?"No sessions match your filters.":"No activity sessions recorded yet."}</p>:sessions.map(s=><article key={s.id} className="min-w-0 overflow-hidden rounded-lg border">
      <button type="button" aria-expanded={expanded===s.id} onClick={()=>setExpanded(old=>old===s.id?null:s.id)} className="w-full space-y-2 p-3 text-left hover:bg-muted/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring">
        <div className="flex items-start justify-between gap-2"><div className="min-w-0"><p className="break-all text-sm font-semibold">{name(s.workspace)}</p><p className="text-xs text-muted-foreground">{localTime(s.started_at)} · {duration(Math.max(0,(s.active?data.until:s.ended_at)-s.started_at))}</p></div><div className="flex shrink-0 items-center gap-2"><span className={"text-xs "+(s.active?"text-success":"text-muted-foreground")}>{s.active?s.active+" running":"Idle / ended"}</span><ChevronDown aria-hidden="true" className={"size-4 transition-transform "+(expanded===s.id?"rotate-180":"")}/></div></div>
        <p className="flex flex-wrap gap-x-3 gap-y-1 text-xs tabular-nums text-muted-foreground"><span>{formatCount(s.calls)} ended calls</span><span>{formatCompact(s.tokens_in)} in</span><span>{formatCompact(s.tokens_out)} out</span><span>{formatCount(s.unsuccessful)} unsuccessful</span></p>
      </button>
      {expanded===s.id?<SessionDetails key={s.id} session={s}/>:null}
    </article>)}
  </section>;
}
export function MonitoringPanel({hours,workspaces}:{hours:UsageHours;workspaces:Workspace[]}){
  const [tab,setTab]=useState<Tab>("system");
  const {data,error,refresh,refreshing}=useMonitoring(hours);
  return <Card className="min-w-0 gap-3 p-3 sm:p-4">
    <div className="flex flex-wrap items-start justify-between gap-2"><div><h2 className="flex items-center gap-2 text-base font-semibold"><Activity aria-hidden="true" className="size-4 text-primary"/>System &amp; activity monitoring</h2><p className="mt-1 text-xs text-muted-foreground">Local operational history · updated every 15 seconds</p></div><Button size="icon-sm" variant="ghost" onClick={refresh} disabled={refreshing} aria-label="Refresh monitoring"><RefreshCw aria-hidden="true"/></Button></div>
    <div className="grid grid-cols-3 gap-1 rounded-lg border p-1" role="group" aria-label="Monitoring section">{tabs.map(({id,label,Icon})=><button key={id} type="button" aria-pressed={tab===id} onClick={()=>setTab(id)} className={"flex min-w-0 flex-col items-center justify-center gap-1 rounded-md px-1 py-2 text-center text-xs font-medium transition-colors focus-visible:ring-2 focus-visible:ring-ring sm:flex-row sm:gap-2 "+(tab===id?"bg-secondary text-secondary-foreground":"text-muted-foreground hover:bg-muted")}><Icon className="size-4 shrink-0" aria-hidden="true"/><span>{label}</span></button>)}</div>
    {error?<div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-md border p-3 text-xs text-warning"><span>Monitoring unavailable: {error}{data?" · Showing last available snapshot.":""}</span><Button size="xs" variant="outline" onClick={refresh} disabled={refreshing}>Retry</Button></div>:null}
    {!data&&!error?<MonitoringSkeleton/>:null}
    {data?<>{data.dropped>0?<p role="status" className="text-xs text-warning">{formatCount(data.dropped)} analytics measurements lost since launch; history may be incomplete.</p>:null}{tab==="system"?<SystemPanel data={data}/>:tab==="health"?<HealthPanel data={data}/>:<SessionsPanel data={data} workspaces={workspaces}/>}<p className="text-xs text-muted-foreground">Local retention: 30 days / bounded history · updated {localTime(data.until)}</p></>:null}
  </Card>;
}
