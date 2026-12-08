import {useMemo,useRef,useState} from "react";
import {Terminal,RefreshCw,ChevronDown} from "lucide-react";
import {Button} from "@/components/ui/button";
import {Card} from "@/components/ui/card";
import {Dialog,DialogContent,DialogTitle,DialogDescription,DialogFooter} from "@/components/ui/dialog";
import {useVisibleQuery} from "@/hooks/use-visible-query";
import {api,parseErrorMessage,type ExecutionTask,type FinishedExecutionTask} from "@/api";
import type {Workspace} from "@/lib/types";

function duration(ms:number){
  const s=Math.floor(ms/1000);
  if(s<60)return s+"s";
  if(s<3600)return Math.floor(s/60)+"m "+s%60+"s";
  return Math.floor(s/3600)+"h "+Math.floor(s%3600/60)+"m";
}
const outcomes:Record<FinishedExecutionTask["outcome"],string>={success:"Completed",failed:"Failed",timeout:"Timed out",cancelled:"Cancelled",interrupted:"Interrupted"};
const kind=(value:string)=>value==="run_powershell"?"PowerShell":"Command";
export function ExecutionTasks({workspaces}:{workspaces:Workspace[]}){
  const {data,error,refresh,refreshing}=useVisibleQuery("execution-tasks",api.activeExecutionTasks,3000);
  const [target,setTarget]=useState<ExecutionTask|null>(null);
  const [pending,setPending]=useState(false),[notice,setNotice]=useState<{id:string;message:string;requested:boolean}|null>(null),[failure,setFailure]=useState("");
  const [showRecent,setShowRecent]=useState(false);
  const busy=useRef(false);
  const names=useMemo(()=>new Map(workspaces.map(w=>[w.id,w.name])),[workspaces]);
  const recent=data?.recent??[];
  const admitted=data?.admitted??data?.tasks.length??0;
  const result=notice?recent.find(t=>t.id===notice.id):undefined;
  const noticeText=result?kind(result.kind)+" #"+result.id+": "+outcomes[result.outcome]+".":notice?.requested&&data&&!error&&!data.tasks.some(t=>t.id===notice.id)?"Command #"+notice.id+" is no longer active. Final outcome unavailable.":notice?.message;
  async function cancel(){
    if(!target||busy.current)return;
    busy.current=true;setPending(true);setFailure("");
    try{
      const outcome=await api.cancelExecutionTask(target.id);
      const requested=outcome==="requested"||outcome==="already_requested";
      setNotice({id:target.id,requested,message:requested?"Cancellation requested. Waiting for runner cleanup.":outcome==="finishing"?"The task is already finishing.":"The task is no longer active."});
      setTarget(null);refresh();
    }catch(e){setFailure(parseErrorMessage(e));}
    finally{busy.current=false;setPending(false);}
  }
  return <Card className="gap-3 p-4">
    <div className="flex items-start justify-between gap-2"><div className="min-w-0"><h2 className="flex items-center gap-2 text-sm font-semibold"><Terminal className="size-4" aria-hidden="true"/>Active commands</h2><p className="text-xs text-muted-foreground">Command &amp; PowerShell tasks</p></div><div className="flex shrink-0 items-center gap-1"><span className="text-xs tabular-nums text-muted-foreground" aria-label="Admitted command workers">{data?admitted+" / "+data.limit:"—"}</span><Button size="icon-sm" variant="ghost" disabled={refreshing} onClick={refresh} aria-label="Refresh active commands"><RefreshCw aria-hidden="true"/></Button></div></div>
    {error?<div role="status" className="flex flex-wrap items-center justify-between gap-2 text-xs text-warning break-words"><span>Could not refresh active commands: {error}. {data?"Showing last received state.":""}</span><Button size="xs" variant="outline" onClick={refresh} disabled={refreshing}>Retry</Button></div>:null}
    {!data&&!error?<div role="status" aria-label="Loading active commands" className="flex items-center justify-between gap-2 rounded-md border p-2.5"><span className="sr-only">Loading active commands…</span><div className="min-w-0 flex-1 space-y-1.5" aria-hidden="true"><span className="block h-3.5 w-28 animate-pulse rounded bg-muted"/><span className="block h-3 w-40 animate-pulse rounded bg-muted"/></div><span className="h-7 w-14 shrink-0 animate-pulse rounded bg-muted" aria-hidden="true"/></div>:null}
    {data&&admitted>=data.limit?<p className="text-xs text-warning">Execution capacity reached. New commands are rejected until a worker finishes.</p>:null}
    {data?.tasks.length===0?<p className="text-xs text-muted-foreground">{admitted?"Workers are preparing or returning results.":"No managed commands running."}</p>:null}
    {data?.tasks.map(t=><div key={t.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border p-2.5"><div className="min-w-0 flex-1"><div className="text-sm font-medium">{kind(t.kind)} #{t.id}</div><p className="break-words text-xs text-muted-foreground">{names.get(t.workspace)??"Workspace"} · {duration(t.elapsed_ms)} · {t.status==="cancelling"?"Cancellation requested":t.status==="finishing"?"Finishing":"Running"}</p>{t.matching_active>0?<p className="mt-1 text-xs text-warning">{t.matching_active} matching active {t.matching_active===1?"command":"commands"} · review before cancelling</p>:null}</div><Button size="sm" variant="outline" disabled={!!error||t.status!=="running"} onClick={()=>{setFailure("");setTarget(t);}} aria-label={"Cancel command "+t.id}>Cancel</Button></div>)}
    {noticeText?<p role="status" className="text-xs text-muted-foreground">{noticeText}</p>:null}
    {data&&recent.length>0?<div className="border-t pt-2"><Button size="sm" variant="ghost" className="w-full justify-between px-1" aria-expanded={showRecent} aria-controls="recent-command-results" onClick={()=>setShowRecent(v=>!v)}>Recent command results ({recent.length})<ChevronDown aria-hidden="true" className={showRecent?"rotate-180 transition-transform motion-reduce:transition-none":"transition-transform motion-reduce:transition-none"}/></Button><div id="recent-command-results" hidden={!showRecent} className="space-y-2 pt-2"><p className="text-xs text-muted-foreground">Last 20 runner results since app start. Not an audit log.</p>{recent.map(t=><div key={t.id} className="flex flex-wrap items-center justify-between gap-1 border-b pb-2 text-xs last:border-0"><div className="min-w-0"><p className="font-medium">{kind(t.kind)} #{t.id}</p><p className="break-words text-muted-foreground">{names.get(t.workspace)??"Workspace"} · {duration(t.elapsed_ms)}</p></div><span className={t.outcome==="success"?"text-success":"text-warning"}>{outcomes[t.outcome]}</span></div>)}</div></div>:null}
    <Dialog open={target!==null} onOpenChange={open=>{if(!open&&!pending)setTarget(null);}}>
      <DialogContent className="max-h-[85dvh] overflow-y-auto gap-3 p-4 sm:p-5" showCloseButton={!pending}>
        <DialogTitle>Cancel this command?</DialogTitle>
        <DialogDescription>Stop managed command #{target?.id} and its attached process tree. Files already changed and external side effects will not be undone. Other tasks and the MCP connection are unaffected.</DialogDescription>
        {failure?<p role="alert" className="break-words text-xs text-destructive">{failure}</p>:null}
        <DialogFooter><Button variant="outline" disabled={pending} onClick={()=>setTarget(null)}>Keep running</Button><Button variant="destructive" disabled={pending} onClick={()=>void cancel()}>{pending?"Requesting…":"Cancel command"}</Button></DialogFooter>
      </DialogContent>
    </Dialog>
  </Card>;
}
