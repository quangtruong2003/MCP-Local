import {useMemo,useState} from "react";
import {ChevronLeft,ChevronRight,RefreshCw,Search,ScrollText,X} from "lucide-react";
import {AuditTable,AuditCardList} from "./audit-table";
import {AuditDetailSheet} from "./audit-detail-sheet";
import {Button} from "@/components/ui/button";
import {Input} from "@/components/ui/input";
import {EmptyState} from "@/components/shared/empty-state";
import {useVisibleQuery} from "@/hooks/use-visible-query";
import {api,type AuditEvent} from "@/api";
import type {SettingsTab,ViewId,Workspace} from "@/lib/types";

const decisions=[{id:"",label:"All"},{id:"allow",label:"Allowed"},{id:"deny",label:"Blocked"},{id:"error",label:"Errors"}] as const;
export function AuditHistory({workspaces,onNavigate}:{workspaces:Workspace[];onNavigate?:(view:ViewId,settingsTab?:SettingsTab)=>void}) {
  const names=useMemo(()=>new Map(workspaces.map(w=>[w.id,w.name])),[workspaces]);
  const [draft,setDraft]=useState("");
  const [query,setQuery]=useState("");
  const [decision,setDecision]=useState("");
  const [cursors,setCursors]=useState<(number|null)[]>([null]);
  const [upper,setUpper]=useState<number|null>(null);
  const [generation,setGeneration]=useState(0);
  const [selected,setSelected]=useState<AuditEvent|null>(null);
  const before=cursors[cursors.length-1];
  const key=JSON.stringify([query,decision,upper,before,generation]);
  const {data,error,refreshing,refresh}=useVisibleQuery(key,()=>api.auditHistoryPage(upper,before,decision||null,query),null);
  const valid=draft.trim().split(/\s+/).filter(Boolean).length<=8;
  function reset(){setCursors([null]);setUpper(null);setGeneration(n=>n+1);}
  function clearSearch(){setDraft("");if(query){setQuery("");reset();}}
  function resetAllFilters(){setDraft("");setQuery("");setDecision("");reset();}
  function next(){
    if(!data?.next_before||refreshing)return;
    setUpper(data.upper_id);setCursors(c=>[...c,data.next_before]);
  }
  const page=cursors.length;
  return <div className="space-y-4">
    <form className="space-y-3 rounded-lg border bg-card p-3 sm:p-4" onSubmit={e=>{e.preventDefault();if(valid){setQuery(draft.trim());reset();}}}>
      <div role="group" aria-label="History decisions" className="flex flex-wrap gap-1">
        {decisions.map(d=><Button key={d.id} type="button" size="sm" variant={decision===d.id?"secondary":"ghost"} aria-pressed={decision===d.id} onClick={()=>{setDecision(d.id);reset();}}>{d.label}</Button>)}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-0 flex-1">
          <Search className="absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden="true"/>
          <Input type="search" className="pl-8 pr-9 [&::-webkit-search-cancel-button]:appearance-none" value={draft} maxLength={256} onChange={e=>setDraft(e.target.value)} placeholder="Tools, paths, workspaces…" aria-label="Search audit history"/>
          {draft?<button type="button" aria-label="Clear history search" onClick={clearSearch} className="absolute right-1 top-1/2 grid size-7 -translate-y-1/2 place-items-center rounded-md text-muted-foreground hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"><X aria-hidden="true" className="size-4"/></button>:null}
        </div>
        <Button type="submit" disabled={!valid}>Search</Button>
        <Button type="button" variant="outline" size="icon" aria-label="Refresh history snapshot" onClick={reset}><RefreshCw aria-hidden="true"/></Button>
      </div>
      <p className="text-xs text-muted-foreground">Search all retained audit metadata (up to 8 terms). Detail JSON is not searched. Case-insensitive for ASCII characters.</p>
      {!valid?<p role="alert" className="text-xs text-destructive">Use at most eight search terms.</p>:null}
    </form>
    {error?<div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-md border p-3 text-xs text-warning">{error}<Button size="sm" variant="outline" onClick={refresh} disabled={refreshing}>Retry</Button></div>:null}
    {!data&&!error?<div role="status" aria-label="Loading audit history" className="space-y-2"><span className="sr-only">Loading audit history…</span>{Array.from({length:4},(_,i)=><div key={i} aria-hidden="true" className="flex items-center justify-between gap-3 rounded-md border bg-card p-3"><div className="min-w-0 flex-1 space-y-1.5"><span className="block h-4 w-40 animate-pulse rounded bg-muted"/><span className="block h-3 w-64 max-w-full animate-pulse rounded bg-muted"/></div><span className="h-5 w-16 shrink-0 animate-pulse rounded bg-muted"/></div>)}</div>:null}
    {data?<><div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
      <p aria-live="polite">Page {page} · {data.events.length} decisions · newest first{query?" · "+query:""}</p>
      <div className="flex gap-1">
        <Button variant="outline" size="sm" disabled={page<=1||refreshing} onClick={()=>setCursors(c=>c.slice(0,-1))}><ChevronLeft aria-hidden="true"/>Previous</Button>
        <Button variant="outline" size="sm" disabled={data.next_before===null||refreshing} onClick={next}>Next<ChevronRight aria-hidden="true"/></Button>
      </div>
    </div>
    {data.events.length?<><div className="hidden min-[900px]:block"><AuditTable events={data.events} workspaceNames={names} onOpen={setSelected}/></div><div className="min-[900px]:hidden"><AuditCardList events={data.events} workspaceNames={names} onOpen={setSelected}/></div></>:<EmptyState icon={ScrollText} title="No matching history" message="Try a different search or decision filter." action={(query||decision)?<Button variant="outline" onClick={resetAllFilters}>Reset filters</Button>:undefined}/>}
    <p className="text-xs text-muted-foreground">While paging, results are anchored to the selected snapshot. Refresh to include newly recorded events.</p></>:null}
    <AuditDetailSheet event={selected} workspaceName={selected?.workspace_id?names.get(selected.workspace_id):undefined} onClose={()=>setSelected(null)} onNavigate={onNavigate}/>
  </div>;
}
