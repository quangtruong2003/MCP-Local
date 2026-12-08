export interface ComputerWindow {
  id:string; name:string; application:string|null;
  geometry:{x:number;y:number;width:number;height:number};
  scale_factor:number;
}
export interface ComputerStatus {
  full_enabled?:boolean;active:boolean;busy?:boolean;window_name:string|null;target_foreground?:boolean|null;target_available?:boolean|null;activation_id?:string|null;target_id?:string|null;session_id?:string|null;seconds_remaining:number;actions:number;
  observation_id:string|null;history:{action:string;outcome:string}[];
}
export function sessionTime(seconds:number){return Math.floor(seconds/60)+":"+String(seconds%60).padStart(2,"0");}
