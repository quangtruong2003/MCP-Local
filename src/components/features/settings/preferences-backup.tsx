import {useRef,useState} from "react";
import {Download,Upload} from "lucide-react";
import {Button} from "@/components/ui/button";
import {Card} from "@/components/ui/card";
import {Dialog,DialogContent,DialogTitle,DialogDescription,DialogFooter} from "@/components/ui/dialog";
import {createPreferencesBackup,parsePreferencesBackup,MAX_BACKUP_BYTES,type PortablePreferences} from "@/lib/preferences-backup";
import type {AppSettings} from "@/lib/types";
import {parseErrorMessage} from "@/api";
const labels:Record<keyof PortablePreferences,string>={theme:"Theme",close_to_tray:"Keep running in tray",start_minimized_to_tray:"Start minimized",agent_mode:"Agent mode",visual_verification:"Visual verification"};
function display(v:unknown){return typeof v==="boolean"?(v?"On":"Off"):String(v);}
export function PreferencesBackup({settings,onSave}:{settings:AppSettings;onSave:(patch:PortablePreferences)=>Promise<void>}){
  const input=useRef<HTMLInputElement>(null),busyRef=useRef(false);
  const [preview,setPreview]=useState<PortablePreferences|null>(null);
  const [busy,setBusy]=useState(false),[error,setError]=useState<string|null>(null),[notice,setNotice]=useState("");
  function download(){
    const url=URL.createObjectURL(new Blob([createPreferencesBackup(settings)],{type:"application/json"}));
    const a=document.createElement("a");a.href=url;a.download="mcp-preferences.json";a.click();setTimeout(()=>URL.revokeObjectURL(url),1000);
  }
  async function load(file:File|undefined){
    if(!file||busyRef.current)return;
    busyRef.current=true;setBusy(true);setError(null);setNotice("");
    try{if(file.size>MAX_BACKUP_BYTES)throw Error("Backup is too large (16 KiB maximum).");setPreview(parsePreferencesBackup(await file.text()));}
    catch(e){setError(parseErrorMessage(e));}
    finally{busyRef.current=false;setBusy(false);}
  }
  async function apply(){
    if(!preview||busyRef.current)return;
    busyRef.current=true;setBusy(true);setError(null);
    try{await onSave(preview);setPreview(null);setNotice("Preferences restored.");}
    catch(e){setError(parseErrorMessage(e));}
    finally{busyRef.current=false;setBusy(false);}
  }
  return <Card className="gap-3 p-4 sm:p-5">
    <h2 className="text-sm font-semibold">Preferences backup</h2>
    <p className="text-xs leading-relaxed text-muted-foreground">Export appearance, tray behavior and agent guidance. Does not include connection identity, workspace permissions, screen capture, credentials, browser access or startup registration.</p>
    <input ref={input} type="file" accept=".json,application/json" aria-label="Select preferences backup" className="sr-only" tabIndex={-1} onChange={e=>{void load(e.target.files?.[0]);e.target.value="";}}/>
    <div className="flex flex-wrap gap-2"><Button variant="outline" size="sm" disabled={busy} onClick={download}><Download aria-hidden="true"/>Export preferences</Button><Button variant="outline" size="sm" disabled={busy} onClick={()=>input.current?.click()}><Upload aria-hidden="true"/>Import preferences</Button></div>
    {error&&!preview?<p role="alert" className="text-xs text-destructive break-words">{error}</p>:null}
    {notice?<p role="status" className="text-xs text-muted-foreground">{notice}</p>:null}
    <Dialog open={preview!==null} onOpenChange={o=>{if(!o&&!busy){setPreview(null);setError(null);}}}>
      <DialogContent className="max-h-[85dvh] overflow-y-auto gap-3 p-4 sm:p-5" showCloseButton={!busy}>
        <DialogTitle>Restore preferences</DialogTitle><DialogDescription>Review the imported values. No access permissions will be changed.</DialogDescription>
        {preview?<div className="space-y-2">{(Object.keys(labels) as (keyof PortablePreferences)[]).map(k=><div key={k} className="flex flex-wrap items-center justify-between gap-2 rounded-md border p-2 text-xs"><span>{labels[k]}</span><span className="text-muted-foreground">{display(settings[k])} → <strong className="text-foreground">{display(preview[k])}</strong></span></div>)}</div>:null}
        {error?<p role="alert" className="text-xs text-destructive break-words">{error}</p>:null}
        <DialogFooter><Button variant="outline" disabled={busy} onClick={()=>{setPreview(null);setError(null);}}>Cancel</Button><Button disabled={busy} onClick={()=>void apply()}>{busy?"Restoring…":"Restore preferences"}</Button></DialogFooter>
      </DialogContent>
    </Dialog>
  </Card>;
}
