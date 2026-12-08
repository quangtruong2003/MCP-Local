export interface ResourceSample {
  ts:number; host_cpu:number|null; host_ram:number; host_ram_total:number; tree_cpu:number|null; tree_ram:number;
  tree_processes:number; tree_read_bps:number|null; tree_write_bps:number|null; host_rx_bps:number|null; host_tx_bps:number|null;
  disk_available:number|null; disk_total:number|null;
}
export interface HealthEvent { ts:number; state:string; paused:boolean }
export interface ProbeEvent { ts:number; outcome:string; duration_ms:number }
export interface HealthBucket {start:number; online:number; observed:number; probes:number; successful:number;average_probe_ms:number|null}
export interface HealthHistory {
  observed_seconds:number; online_seconds:number; paused_seconds:number; unknown_seconds:number;
  probes:number; successful_probes:number; average_probe_ms:number|null; state_changes:number;
  latest_state:HealthEvent|null; latest_probe:ProbeEvent|null; transitions:HealthEvent[]; recent_probes:ProbeEvent[]; buckets:HealthBucket[];
}
export interface SessionSummary {
  id:string;workspace:string;started_at:number;ended_at:number;calls:number;unsuccessful:number;tokens_in:number;tokens_out:number;active:number;
}
export interface SessionEvent {id:number;tool:string;started_at:number;ended_at:number;duration_ms:number;outcome:string;tokens_in:number;tokens_out:number}
export interface SessionDetail { id:string;events:SessionEvent[];active:{id:number;tool:string;workspace:string;started_at:number;session_id:string}[];next_before:number|null }
export interface MonitorSnapshot {
  since:number;until:number;resources:ResourceSample[];latest_resource:ResourceSample|null;health:HealthHistory;
  sessions:SessionSummary[];sessions_truncated:boolean;dropped:number;
}
export function percent(n:number,d:number):number|null {return d>0?Math.min(100,Math.max(0,n/d*100)):null;}
export function pct(n:number|null):string {return n==null?"—":n.toFixed(1)+"%";}
export function duration(seconds:number):string {
  const s=Math.max(0,Math.floor(seconds));
  if(s<60)return s+"s";
  if(s<3600)return Math.floor(s/60)+"m "+s%60+"s";
  if(s<86400)return Math.floor(s/3600)+"h "+Math.floor(s%3600/60)+"m";
  return Math.floor(s/86400)+"d "+Math.floor(s%86400/3600)+"h";
}
export function statusLabel(state:string):string {return state.replaceAll("_"," ").replace(/^./,x=>x.toUpperCase());}
export function isStale(ts:number|null|undefined,now:number,maxAge=45):boolean {return ts==null||now-ts>maxAge||ts>now+5;}
export type ResourceMetric="cpu"|"memory"|"io"|"network";
export function resourceValues(s:ResourceSample,metric:ResourceMetric):[number|null,number|null] {
  switch(metric){
    case "cpu":return [s.host_cpu,s.tree_cpu];
    case "memory":return [percent(s.host_ram,s.host_ram_total),percent(s.tree_ram,s.host_ram_total)];
    case "io":return [s.tree_read_bps,s.tree_write_bps];
    case "network":return [s.host_rx_bps,s.host_tx_bps];
  }
}
export function sampleSlots(samples:ResourceSample[],since:number,until:number,count=60):(ResourceSample|null)[] {
  const slots:Array<ResourceSample|null>=Array(count).fill(null);
  const width=Math.max(1,(until-since)/count);
  for(const sample of samples){
    if(sample.ts<since||sample.ts>until)continue;
    const i=Math.min(count-1,Math.floor((sample.ts-since)/width));
    if(!slots[i]||slots[i]!.ts<=sample.ts)slots[i]=sample;
  }
  return slots;
}
