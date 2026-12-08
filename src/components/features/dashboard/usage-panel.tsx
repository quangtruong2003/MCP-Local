import { memo, useCallback, useEffect, useMemo, useState } from "react";
import { Activity, ArrowDownLeft, ArrowUpRight, Download, FileJson, RefreshCw, Timer } from "lucide-react";
import { Card } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { useUsage } from "@/hooks/use-usage";
import { formatBytes, formatCompact, formatCount, formatMs, successRate, usageCsv, usageCoverage, usageJson, type UsageBreakdown, type UsageHours, type UsageSnapshot } from "@/lib/usage";
import type { SettingsTab, ViewId, Workspace } from "@/lib/types";

const time = (seconds: number) => new Date(seconds * 1000).toLocaleString();
function Metric({label,value,detail}: {label:string;value:string;detail:string}) {
  return <div className="flex min-w-0 flex-col rounded-lg border bg-background/35 p-2 sm:p-2.5"><p className="text-xs text-muted-foreground">{label}</p><p className="mt-auto break-words pt-1 text-xl font-semibold tracking-tight tabular-nums 2xl:text-2xl" title={value}>{value}</p><p className="mt-1 text-xs leading-tight text-muted-foreground">{detail}</p></div>;
}
function UsageSkeleton() {
  return (
    <div role="status" aria-label="Loading usage" className="space-y-2">
      <span className="sr-only">Loading usage…</span>
      <div className="flex gap-1 border-b pb-1" aria-hidden="true">
        <span className="h-7 w-20 animate-pulse rounded-md bg-muted" />
        <span className="h-7 w-32 animate-pulse rounded-md bg-muted" />
        <span className="h-7 w-24 animate-pulse rounded-md bg-muted" />
      </div>
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-4" aria-hidden="true">
        {Array.from({ length: 8 }, (_, i) => (
          <div key={i} className="flex min-w-0 flex-col gap-2 rounded-lg border bg-background/35 p-2 sm:p-2.5">
            <span className="h-3.5 w-2/3 animate-pulse rounded bg-muted" />
            <span className="mt-1 h-7 w-1/2 animate-pulse rounded bg-muted" />
            <span className="h-3.5 w-3/4 animate-pulse rounded bg-muted" />
          </div>
        ))}
      </div>
      <div className="grid min-w-0 gap-3 min-[1450px]:grid-cols-[minmax(0,1.6fr)_minmax(0,1fr)]" aria-hidden="true">
        <div className="space-y-2 border-t pt-2">
          <div className="flex items-center justify-between">
            <span className="h-4 w-28 animate-pulse rounded bg-muted" />
            <span className="h-6 w-28 animate-pulse rounded bg-muted" />
          </div>
          <div className="h-[88px] w-full animate-pulse rounded bg-muted/60 xl:h-28 2xl:h-32" />
          <span className="block h-4 w-48 animate-pulse rounded bg-muted" />
        </div>
        <div className="space-y-2 border-t pt-2">
          <span className="block h-4 w-24 animate-pulse rounded bg-muted" />
          <span className="block h-10 w-full animate-pulse rounded bg-muted/60" />
        </div>
      </div>
    </div>
  );
}
const Trend = memo(function Trend({data, tokens}: {data:UsageSnapshot;tokens:boolean}) {
  const { values, max, peak } = useMemo(() => {
    const vals = data.buckets.map((b) =>
      tokens ? [b.tokens_in, b.tokens_out] : [b.http_requests, b.tool_calls],
    );
    const flat = vals.flat();
    return {
      values: vals,
      max: Math.max(1, ...flat),
      peak: Math.max(0, ...flat),
    };
  }, [data, tokens]);
  const [selected,setSelected]=useState<number|null>(null);
  useEffect(()=>setSelected(null),[tokens,data.since,data.until]);
  const index=selected ?? values.length-1;
  const bucket=data.buckets[index];
  const unknown=(i:number)=>(data.buckets[i+1]?.start??data.until)<=data.collected_since;
  const partial=(i:number)=>!unknown(i)&&data.buckets[i].start<data.collected_since;
  return <div className="space-y-2">
    <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
      <span><span className="mr-1 inline-block size-2 rounded-sm bg-primary"/>{tokens?"In":"HTTP"}</span>
      <span><span className="mr-1 inline-block size-2 rounded-sm bg-teal-500"/>{tokens?"Out":"Tool calls"}</span>
      <span>Peak: {formatCompact(peak)}</span>
    </div>
    <div className="flex h-[88px] items-end xl:h-28 2xl:h-32 gap-[2px] border-b" role="group" aria-label={tokens?"Token history":"Request history"}>
      {values.map(([a,b],i)=><button key={i} type="button" onFocus={()=>setSelected(i)} onMouseEnter={()=>setSelected(i)} onClick={()=>setSelected(i)} aria-label={time(data.buckets[i].start)+": "+(unknown(i)?"Before collection":formatCount(a)+" / "+formatCount(b)+(partial(i)?" (partial interval)":""))} aria-pressed={selected===i} className={"flex h-full min-w-0 flex-1 items-end justify-center gap-px rounded-sm hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"+(selected===i?" bg-primary/10 ring-1 ring-inset ring-primary/40":unknown(i)?" bg-muted/60":"")}>
        {unknown(i)?<span className="h-1 w-full bg-muted-foreground/30"/>:<>
        <span className="w-[42%] rounded-t-sm bg-primary origin-bottom transition-[scale] duration-150" style={{height:"100%",scale:"1 "+a/max}}/>
        <span className="w-[42%] rounded-t-sm bg-teal-500 origin-bottom transition-[scale] duration-150" style={{height:"100%",scale:"1 "+b/max}}/></>}
      </button>)}
    </div>
    {bucket?<p className="min-h-4 text-xs tabular-nums text-muted-foreground">{time(bucket.start)} · {unknown(index)?"Before collection — unknown":formatCount(values[index][0])+" / "+formatCount(values[index][1])+(partial(index)?" · Partial interval":"")}</p>:null}
  </div>;
});
function Breakdown({title,rows,label}: {title:string;rows:UsageBreakdown[];label:(s:string)=>string}) {
  return <section className="min-w-0 space-y-3"><h3 className="text-sm font-semibold">{title}</h3>
    {!rows.length?<p className="text-xs text-muted-foreground">No calls in this range.</p>:<div className="space-y-3">{rows.slice(0,10).map(r=><div key={r.label} className="min-w-0 space-y-1">
      <div className="flex items-start justify-between gap-2 text-xs"><span className="min-w-0 break-all font-medium">{label(r.label)}</span><span className="shrink-0 tabular-nums text-muted-foreground">{formatCount(r.calls)} calls</span></div>
      <div className="h-1.5 rounded-full bg-muted"><div className="h-full rounded-full bg-primary" style={{width:Math.max(1,r.calls/Math.max(1,rows[0].calls)*100)+"%"}}/></div>
      <p className="text-xs tabular-nums text-muted-foreground">{formatCompact(r.tokens_in)} in · {formatCompact(r.tokens_out)} out · {formatMs(r.average_ms)} avg · {r.failed} unsuccessful</p>
    </div>)}</div>}
  </section>;
}
export function UsagePanel({hours,workspaces,onNavigate}:{hours:UsageHours;workspaces:Workspace[];onNavigate?:(view:ViewId,settingsTab?:SettingsTab)=>void}) {
  const [tokens,setTokens]=useState(false);
  const [view,setView]=useState<"overview"|"breakdown"|"recent">("overview");
  const {data,error,refresh,refreshing}=useUsage(hours);
  const workspaceNames=useMemo(()=>new Map(workspaces.map(w=>[w.id,w.name])),[workspaces]);
  const name=useCallback((id:string)=>id ? workspaceNames.get(id) ?? "Removed workspace" : "No workspace",[workspaceNames]);
  const t=data?.totals;
  const coverage=data?usageCoverage(data):null;
  const costly = data?.tools.reduce<UsageBreakdown | undefined>((best, row) => !best || row.tokens_out/Math.max(1,row.calls)>best.tokens_out/Math.max(1,best.calls)?row:best,undefined);
  const longest = data?.active.filter(a=>data.until-a.started_at>=60) ?? [];
  function download(format:"csv"|"json") {
    if(!data)return;
    const url=URL.createObjectURL(new Blob([format==="csv"?usageCsv(data):usageJson(data)],{type:format==="csv"?"text/csv;charset=utf-8":"application/json"}));
    const a=document.createElement("a");a.href=url;a.download="mcp-usage-"+hours+"h."+format;a.click();window.setTimeout(()=>URL.revokeObjectURL(url),1000);
  }
  return <Card className="min-w-0 gap-2 p-3">
    <div className="flex flex-wrap items-start justify-between gap-3">
      <div><h2 className="flex items-center gap-2 text-base font-semibold"><Activity className="size-4 text-primary" aria-hidden="true"/>Usage overview</h2><p className="mt-1 text-xs text-muted-foreground">Local MCP telemetry · {hours===1?"3s":hours===24?"5s":"15s"} refresh</p></div>
      <div className="flex items-center gap-1"><Button size="icon-sm" variant="ghost" onClick={refresh} disabled={refreshing} aria-label="Refresh usage"><RefreshCw aria-hidden="true"/></Button><Button size="icon-sm" variant="ghost" disabled={!data} onClick={()=>download("csv")} aria-label="Export usage CSV"><Download aria-hidden="true"/></Button><Button size="icon-sm" variant="ghost" disabled={!data} onClick={()=>download("json")} aria-label="Export usage JSON"><FileJson aria-hidden="true"/></Button></div>
    </div>
    {error?<div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-warning/40 p-3 text-xs text-warning"><span>Usage unavailable: {error}{data?" · Showing last available snapshot.":""}</span><Button size="xs" variant="outline" onClick={refresh} disabled={refreshing}>Retry</Button></div>:null}
    {!data && !error?<UsageSkeleton/>:null}
    {data&&t?<>
      <div role="group" aria-label="Usage detail view" className="flex flex-wrap gap-0.5 border-b pb-1">{([{id:"overview",label:"Overview"},{id:"breakdown",label:"Tools & workspaces"},{id:"recent",label:"Recent calls"}] as const).map(v=><Button key={v.id} size="xs" variant={view===v.id?"secondary":"ghost"} aria-pressed={view===v.id} onClick={()=>setView(v.id)}>{v.label}</Button>)}</div>
      {view==="overview"?<>
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
        <Metric label="HTTP requests" value={formatCount(t.http_requests)} detail={formatCount(t.http_errors)+" HTTP errors · "+(t.http_requests/Math.max(1,(data.until-data.since)/60)).toFixed(2)+"/min avg"}/>
        <Metric label="Completed / ended tool calls" value={formatCount(t.tool_calls)} detail={successRate(t)+" success"}/>
        <Metric label="Estimated tokens in" value={formatCount(t.tokens_in)} detail={formatBytes(t.bytes_in)+" JSON payload"}/>
        <Metric label="Estimated tokens out" value={formatCount(t.tokens_out)} detail={formatBytes(t.bytes_out)+" JSON payload"}/>
        <Metric label="Average latency" value={t.tool_calls?formatMs(t.average_ms):"—"} detail="Tool duration"/>
        <Metric label="P95 latency" value={t.tool_calls?formatMs(t.p95_ms):"—"} detail="95th percentile"/>
        <Metric label="Active calls" value={String(data.active_count)} detail={"Peak since launch: "+data.peak_active}/>
        <Metric label="Blocked / errors" value={formatCount(t.blocked+t.failed+t.timed_out)} detail={t.blocked+" blocked · "+t.timed_out+" timed out"}/>
      </div>


      {coverage?.partial?<p role="status" className="rounded-md bg-muted/50 px-2.5 py-1.5 text-xs text-muted-foreground">Collection started in range ({coverage.percent.toFixed(1)}% elapsed). Earlier periods are unknown.</p>:null}

      {data.dropped||data.retention_truncated?<p role="status" className="rounded-md border border-warning/40 p-2 text-xs text-warning">{data.dropped?formatCount(data.dropped)+" measurements lost since app start. ":""}{data.retention_truncated?"History was capped; totals may be incomplete.":""}</p>:null}

      <div className="grid min-w-0 gap-3 min-[1450px]:grid-cols-[minmax(0,1.6fr)_minmax(0,1fr)]">
        <section className="min-w-0 space-y-2">
      <div className="flex flex-wrap items-center justify-between gap-2 border-t pt-2"><h3 className="text-sm font-semibold">Traffic over time</h3><div role="group" aria-label="Traffic metric" className="flex gap-1"><Button size="xs" variant={!tokens?"secondary":"ghost"} aria-pressed={!tokens} onClick={()=>setTokens(false)}>Requests</Button><Button size="xs" variant={tokens?"secondary":"ghost"} aria-pressed={tokens} onClick={()=>setTokens(true)}>Tokens</Button></div></div>
      <Trend data={data} tokens={tokens}/>

        </section>
      <section className="min-w-0 space-y-2 border-t pt-2"><h3 className="flex items-center gap-2 text-sm font-semibold"><Timer className="size-4" aria-hidden="true"/>Live calls</h3>
        {data.active.length?<div className="max-h-40 space-y-1.5 overflow-y-auto overscroll-contain pr-1" aria-label="Currently running tool calls" tabIndex={0}>{data.active.map(a=><div key={a.id} className="flex min-w-0 items-start justify-between gap-2 rounded-md border p-2 text-xs"><div className="min-w-0"><p className="break-all font-medium">{a.tool}</p><p className="break-all text-muted-foreground">{name(a.workspace)}</p></div><span className="shrink-0 tabular-nums text-muted-foreground">{formatMs(Math.max(0,data.until-a.started_at)*1000)}</span></div>)}</div>:<p className="text-xs text-muted-foreground">No tool calls currently running.</p>}
        {data.active_count>data.active.length?<p className="text-xs text-muted-foreground">Showing first {data.active.length} of {data.active_count} active calls.</p>:null}
      </section>

      </div>
      <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground"><span>P50 {t.tool_calls?formatMs(t.p50_ms):"—"}</span><span>P99 {t.tool_calls?formatMs(t.p99_ms):"—"}</span><span>{t.cancelled} cancelled</span><span>{t.incomplete} incomplete</span></div>
      <details className="text-xs text-muted-foreground"><summary className="cursor-pointer py-1 font-medium">How token estimates are measured</summary>
      <p className="text-xs leading-relaxed text-muted-foreground">In = client to MCP; out = MCP to client. Counts serialized tool parameters/results using o200k_base; payloads over 64 KiB use bytes ÷ 4 ({formatCount(t.approximate_payloads)} fallback payloads). Not ChatGPT account, reasoning, image or billing tokens.</p>

      </details>
      </>:view==="breakdown"?<>
      <div className="grid gap-4 sm:grid-cols-2"><Breakdown title="Top tools" rows={data.tools} label={s=>s}/><Breakdown title="Top workspaces" rows={data.workspaces} label={name}/></div>
      <section className="space-y-2 border-t pt-4">
        <h3 className="text-sm font-semibold">Usage insights</h3>
        <div className="grid grid-cols-2 gap-2">
          <Metric label="Avg. tokens per ended call" value={t.tool_calls?formatCount(Math.round((t.tokens_in+t.tokens_out)/t.tool_calls)):"—"} detail="Input + output"/>
          <Metric label="Response / request tokens" value={t.tokens_in?(t.tokens_out/t.tokens_in).toFixed(1)+"×":"—"} detail="Payload expansion"/>
        </div>
        {costly && costly.tokens_out>0?<p className="rounded-md bg-muted p-3 text-xs leading-relaxed"><strong>{costly.label}</strong> has the largest average response among the top 20 tools ({formatCount(Math.round(costly.tokens_out/Math.max(1,costly.calls)))} tokens/call). Review output limits, pagination or targeted queries before reducing useful context.</p>:null}
        {longest.length?<p className="text-xs text-warning" role="status">{longest.length} displayed active call(s) running for at least 60 seconds. Long-running commands can be expected.</p>:null}
        {t.http_errors>0?<p className="text-xs text-warning">{t.http_errors} HTTP errors in the selected period.{onNavigate?<button type="button" onClick={()=>onNavigate("settings","diagnostics")} className="ml-1.5 rounded-sm font-medium underline underline-offset-2 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">Open Diagnostics →</button>:" Check connection diagnostics if unexpected."}</p>:null}
        {t.blocked>0?<p className="text-xs text-muted-foreground">{t.blocked} tool call(s) blocked by policy.{onNavigate?<button type="button" onClick={()=>onNavigate("activity")} className="ml-1.5 rounded-sm font-medium text-primary underline underline-offset-2 hover:text-primary/80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">Open Activity →</button>:" Review Activity for details."}</p>:null}
      </section>

      </>:<>
      <section className="space-y-2"><h3 className="text-sm font-semibold">Recent tool calls</h3>
        {data.recent.length?data.recent.slice(0,10).map((r,i)=><div key={r.ts+"-"+i} className="flex flex-wrap items-center justify-between gap-2 border-b pb-2 last:border-0 text-xs"><div className="min-w-0 flex-1"><p className="break-all font-medium">{r.tool}</p><p className="text-muted-foreground">{name(r.workspace)} · {time(r.ts)}</p></div><div className="flex flex-wrap items-center gap-2 tabular-nums"><span className="flex items-center gap-1"><ArrowDownLeft className="size-3" aria-hidden="true"/>{formatCompact(r.tokens_in)}</span><span className="flex items-center gap-1"><ArrowUpRight className="size-3" aria-hidden="true"/>{formatCompact(r.tokens_out)}</span><span>{formatMs(r.duration_ms)}</span><span className={r.outcome==="success"?"text-success":r.outcome==="incomplete"?"text-muted-foreground":"text-warning"}>{r.outcome}</span></div></div>):<p className="text-xs text-muted-foreground">No recorded tool calls yet.</p>}
      </section>

      </>}
      <p className="text-xs text-muted-foreground">Collecting since {time(data.collected_since)} · 30-day / 200,000-event retention · updated {time(data.until)}. No historical backfill.</p>
    </>:null}
  </Card>;
}
