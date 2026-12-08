import { useMemo,useState } from "react";
import { RefreshCw,Download,Search,AlertTriangle } from "lucide-react";
import { Card } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { CopyButton } from "@/components/shared/copy-button";
import { api } from "@/api";
import { useVisibleQuery } from "@/hooks/use-visible-query";
import { formatCount,formatMs } from "@/lib/usage";

export function DiagnosticsPanel() {
  const {data,error,refreshing,refresh}=useVisibleQuery("diagnostics",api.connectionDiagnostics,15000);
  const [query,setQuery]=useState("");
  const [issuesOnly,setIssuesOnly]=useState(false);
  const d=data?.mcp_diagnostics;
  const events=useMemo(()=>[...(d?.recent_events??[])].reverse().filter(e=>{
    const issue=(e.http_status??0)>=400||e.schema_matches_baseline===false||e.resource_ok===false;
    return (!issuesOnly||issue)&&[e.kind,e.tool_name,e.resource_label,e.http_method,e.http_path,e.protocol_version,String(e.http_status??"")].some(v=>v?.toLowerCase().includes(query.trim().toLowerCase()));
  }),[d,query,issuesOnly]);
  // Exclude host identifiers, local port and free-form sidecar logs from the
  // shareable report. Diagnostic labels are sanitized by the v2 backend.
  const report=data?JSON.stringify({app_version:data.app_version,connection_state:data.connection_state,paused:data.paused,workspace_count:data.workspace_count,mcp_diagnostics:data.mcp_diagnostics},null,2):"";
  function download(){
    if(!report)return;
    const url=URL.createObjectURL(new Blob([report],{type:"application/json"}));
    const a=document.createElement("a");a.href=url;a.download="mcp-diagnostics.json";a.click();setTimeout(()=>URL.revokeObjectURL(url),1000);
  }
  return <Card className="min-w-0 gap-4 p-4 sm:p-5">
    <div className="flex flex-wrap items-start justify-between gap-2"><div><h2 className="text-sm font-semibold">Protocol diagnostics</h2><p className="mt-1 text-xs text-muted-foreground">Investigate connector discovery, tool registry stability and HTTP errors.</p></div><Button size="icon-sm" variant="ghost" disabled={refreshing} onClick={refresh} aria-label="Refresh diagnostics"><RefreshCw aria-hidden="true"/></Button></div>
    {error?<div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-warning/40 p-3 text-xs text-warning"><span>{error}{data?" · Showing previous report.":""}</span><Button size="xs" variant="outline" onClick={refresh} disabled={refreshing}>Retry</Button></div>:null}
    {!data&&!error?<div role="status" aria-label="Loading diagnostics" className="space-y-3"><span className="sr-only">Loading diagnostics…</span><div className="grid grid-cols-2 gap-2 sm:grid-cols-4" aria-hidden="true">{Array.from({length:4},(_,i)=><div key={i} className="space-y-2 rounded-md border p-3"><span className="block h-3.5 w-20 animate-pulse rounded bg-muted"/><span className="block h-5 w-14 animate-pulse rounded bg-muted"/></div>)}</div><div className="space-y-2" aria-hidden="true"><span className="block h-12 animate-pulse rounded-md bg-muted/60"/><span className="block h-12 animate-pulse rounded-md bg-muted/60"/></div></div>:null}
    {data&&d?<><div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
      {[["Connection",data.connection_state],["Tool registry",formatCount(d.baseline_tool_count)],["Schema changes",formatCount(d.schema_change_count)],["Log events lost",d.log_dropped==null?"—":formatCount(d.log_dropped)]].map(([label,value])=><div key={label} className="min-w-0 rounded-md border p-3"><p className="text-xs text-muted-foreground">{label}</p><p className="mt-1 break-words font-semibold tabular-nums">{value}</p></div>)}
    </div>
    {d.schema_change_count>0||(d.log_dropped??0)>0?<p role="status" className="flex gap-2 rounded-md border p-3 text-xs text-warning"><AlertTriangle className="size-4 shrink-0" aria-hidden="true"/>Schema drift or lost diagnostic events detected. The request audit log is independent of diagnostic logging.</p>:null}
    <div className="flex flex-wrap items-center gap-2"><div className="relative min-w-0 flex-1"><Search className="absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden="true"/><Input aria-label="Search diagnostics" className="pl-8" placeholder="Search event, tool or status…" value={query} onChange={e=>setQuery(e.target.value)}/></div><Button size="sm" variant={issuesOnly?"secondary":"outline"} aria-pressed={issuesOnly} onClick={()=>setIssuesOnly(v=>!v)}>Issues only</Button></div>
    <p className="text-xs text-muted-foreground">{events.length} of {d.recent_events.length} recent events · {formatCount(d.handler_instance_count)} handler instances</p>
    <div className="max-h-80 space-y-2 overflow-y-auto overscroll-contain" aria-label="Diagnostic events">{events.length?events.map(e=><div className="min-w-0 rounded-md border p-2 text-xs" key={e.seq}><div className="flex flex-wrap justify-between gap-1"><span className="break-all font-medium">{e.kind.replaceAll("_"," ")}{e.tool_name?" · "+e.tool_name:""}</span><span className="text-muted-foreground">#{e.seq} · {new Date(e.ts_unix_ms).toLocaleTimeString()}</span></div><div className="mt-1 flex flex-wrap gap-x-2 text-muted-foreground">{e.http_status!=null?<span className={e.http_status>=400?"text-warning":""}>{e.http_method} {e.http_path} · HTTP {e.http_status}</span>:null}{e.duration_ms!=null?<span>{formatMs(e.duration_ms)}</span>:null}{e.protocol_version?<span>{e.protocol_version}</span>:null}{e.resource_label?<span className={e.resource_ok===false?"text-warning":""}>{e.resource_label} · {e.resource_ok?"Served":"Not found"}</span>:null}{e.schema_matches_baseline===false?<span className="text-warning">Schema changed</span>:null}</div></div>):<p className="p-3 text-xs text-muted-foreground">No matching diagnostic events.</p>}</div>
    <details className="rounded-md border px-3 py-2 text-xs text-muted-foreground">
      <summary className="cursor-pointer py-0.5 font-medium text-foreground">Sidecar logs ({data.recent_sidecar_logs.length})</summary>
      {data.recent_sidecar_logs.length?<pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-sm bg-muted/50 p-2 font-mono text-[11px] text-foreground">{data.recent_sidecar_logs.join("\n")}</pre>:<p className="mt-2 text-xs text-muted-foreground">No recent sidecar log lines.</p>}
    </details>
    <div className="flex flex-wrap items-center gap-2"><CopyButton value={report} label="Copy report"/><Button size="sm" variant="outline" onClick={download}><Download className="size-4" aria-hidden="true"/>Export JSON</Button></div>
    <p className="text-xs leading-relaxed text-muted-foreground">Shareable report excludes the hostname, port and free-form sidecar logs. Review before sharing. It contains tool names, timestamps and protocol metadata.</p>
    </>:null}
  </Card>;
}
