import {useEffect,useRef,useState} from "react";
import {Monitor,ShieldAlert} from "lucide-react";
import {api,parseErrorMessage} from "@/api";
import {Button} from "@/components/ui/button";
import {Switch} from "@/components/ui/switch";
import {Card} from "@/components/ui/card";
import {useVisibleQuery} from "@/hooks/use-visible-query";

export function ComputerUsePanel({captureEnabled,paused,unrestricted,online}:{captureEnabled:boolean;paused:boolean;unrestricted:boolean;online:boolean}){
  const status=useVisibleQuery("computer-status",api.computerStatus,1000);
  const current=status.data;
  const [pending,setPending]=useState(false);
  const [error,setError]=useState("");
  const [preview,setPreview]=useState<{id:string;png:string}|null>(null);
  const [previewError,setPreviewError]=useState(false);
  const [retry,setRetry]=useState(0);
  const operation=useRef(false);
  const enabled=Boolean(current?.full_enabled||current?.active);
  const ready=captureEnabled&&!paused&&online;
  const frameId=enabled&&ready&&!pending?current?.observation_id:null;
  useEffect(()=>{
    let disposed=false;
    setPreview(null);setPreviewError(false);
    if(frameId)api.computerPreview(frameId).then(png=>{if(!disposed){if(png)setPreview({id:frameId,png});else setPreviewError(true);}}).catch(()=>{if(!disposed)setPreviewError(true);});
    return()=>{disposed=true;};
  },[frameId,retry]);
  async function toggle(on:boolean){
    if(operation.current)return;
    operation.current=true;setPending(true);setError("");setPreview(null);
    try{if(on)await api.computerStartSession("all-windows");else await api.computerStopSession();}
    catch(e){setError(parseErrorMessage(e));}
    finally{operation.current=false;setPending(false);status.refresh();}
  }
  async function activate(){
    if(!current?.activation_id||current.target_available===false||operation.current)return;
    operation.current=true;setPending(true);setError("");
    try{await api.computerActivateTarget(current.activation_id);}
    catch(e){setError(parseErrorMessage(e));}
    finally{operation.current=false;setPending(false);status.refresh();}
  }
  return <section aria-label="Computer Use" className="space-y-3">
    <Card className="gap-4 p-4 sm:p-5">
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0"><h2 className="flex items-center gap-2 text-base font-semibold"><Monitor className="size-4 text-primary"/>Computer Use</h2>
          <p className="mt-1 text-sm text-muted-foreground">Control eligible application windows across connected displays.</p></div>
        <Switch id="computer-use-enabled" aria-label="Enable Computer Use" checked={enabled} disabled={pending||(!enabled&&(!ready||!current||!!status.error))} onCheckedChange={v=>void toggle(v)}/>
      </div>
      <div role="status" className="rounded-lg border bg-muted/35 p-3 text-sm">
        {pending?"Updating control…":enabled?"Computer Use is on.":current?"Control is off.":"Reading control status…"}
        {enabled&&<p className="mt-1 text-xs text-muted-foreground">{current?.window_name?"Current window: "+current.window_name:"Ready for the agent to select a window."}{current?.busy?" · Processing…":""}</p>}
      </div>
      {enabled&&ready&&current?.target_foreground===false&&<div className="space-y-2 rounded-lg border border-warning/30 bg-warning/5 p-3 text-sm">{current.target_available===false?<p role="status">The selected window is no longer available. The agent must select or open a window again.</p>:<><p role="status">Waiting for the selected window to be active. Activate it here or click its taskbar button.</p><Button size="sm" variant="outline" disabled={pending||current.busy||!current.activation_id} onClick={()=>void activate()}>Activate selected window</Button></>}</div>}
      {!ready&&<p className="text-sm text-muted-foreground">{paused?"Resume MCP access first.":!captureEnabled?"Enable Screen Capture in Agent settings first.":"Connect MCP first."}</p>}
      {status.error&&<p role="alert" className="text-sm text-destructive">{status.error} <Button size="sm" variant="outline" onClick={status.refresh}>Retry</Button> <Button size="sm" variant="destructive" onClick={()=>void toggle(false)}>Stop control</Button></p>}
      {error&&<p role="alert" className="text-sm text-destructive">{error}</p>}
      <div className="flex items-start gap-2 rounded-lg border border-warning/30 bg-warning/5 p-3 text-xs leading-relaxed">
        <ShieldAlert className="mt-0.5 size-4 shrink-0 text-warning"/>
        <div>When on, authorized MCP clients can select and control eligible windows without further window approval. Input is real. Turn off, Pause or disconnect to revoke control. Permission does not survive restart. {unrestricted?"Full Access is also on; other execution tools are not a sandbox.":""}</div>
      </div>
    </Card>
    {enabled&&ready&&<Card className="gap-3 p-4">
      <div><h3 className="text-sm font-semibold">Latest observation</h3><p className="text-xs text-muted-foreground">One captured frame, not live video.</p></div>
      {preview&&preview.id===frameId?<img className="max-h-[440px] w-full rounded-md border bg-background object-contain" src={"data:image/png;base64,"+preview.png} alt="Latest window observation"/>:<p className="rounded-md border border-dashed p-5 text-center text-sm text-muted-foreground">{frameId?(previewError?"Observation preview unavailable.":"Loading observation…"):"Ready for the connected agent."}{frameId&&previewError&&<Button variant="outline" size="sm" className="ml-2" onClick={()=>setRetry(n=>n+1)}>Retry preview</Button>}</p>}
    </Card>}
    <Card className="gap-2 p-4"><h3 className="text-sm font-semibold">Recent actions</h3><p className="text-xs text-muted-foreground">Text, keystrokes and screenshots are not stored in the audit log.</p>
      {current?.history.length?<ul className="divide-y">{[...current.history].reverse().map((a,i)=><li key={i} className="flex flex-wrap justify-between gap-2 py-2 text-sm"><span>{a.action.replaceAll("_"," ")}</span><span className="text-muted-foreground">{a.outcome}</span></li>)}</ul>:<p className="text-sm text-muted-foreground">No session activity.</p>}
    </Card>
  </section>;
}
