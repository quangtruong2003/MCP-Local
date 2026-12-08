import type { AppSettings } from "./types";
export type PortablePreferences=Pick<AppSettings,"theme"|"close_to_tray"|"start_minimized_to_tray"|"agent_mode"|"visual_verification">;
export const MAX_BACKUP_BYTES=16*1024;
export function createPreferencesBackup(settings:AppSettings):string {
  const {theme,close_to_tray,start_minimized_to_tray,agent_mode,visual_verification}=settings;
  return JSON.stringify({format:"mcp-workspace-preferences",version:1,preferences:{theme,close_to_tray,start_minimized_to_tray,agent_mode,visual_verification}},null,2);
}
function object(value:unknown):value is Record<string,unknown>{
  return typeof value==="object"&&value!==null&&!Array.isArray(value);
}
function exactKeys(value:Record<string,unknown>,keys:string[]){
  return Object.keys(value).length===keys.length&&keys.every(k=>Object.prototype.hasOwnProperty.call(value,k));
}
export function parsePreferencesBackup(text:string):PortablePreferences{
  if(new TextEncoder().encode(text).length>MAX_BACKUP_BYTES)throw Error("Backup is too large (16 KiB maximum).");
  let raw:unknown;
  try{raw=JSON.parse(text);}catch{throw Error("The backup is not valid JSON.");}
  if(!object(raw)||!exactKeys(raw,["format","version","preferences"])||raw.format!=="mcp-workspace-preferences"||raw.version!==1||!object(raw.preferences))throw Error("Unsupported preferences backup format.");
  const p=raw.preferences;
  if(!exactKeys(p,["theme","close_to_tray","start_minimized_to_tray","agent_mode","visual_verification"])||
    !["light","dark","system"].includes(String(p.theme))||typeof p.theme!=="string"||
    !["autonomous","conservative"].includes(String(p.agent_mode))||typeof p.agent_mode!=="string"||
    typeof p.close_to_tray!=="boolean"||typeof p.start_minimized_to_tray!=="boolean"||typeof p.visual_verification!=="boolean")
    throw Error("Backup contains invalid or unsupported preferences.");
  return {theme:p.theme as PortablePreferences["theme"],agent_mode:p.agent_mode as PortablePreferences["agent_mode"],close_to_tray:p.close_to_tray,start_minimized_to_tray:p.start_minimized_to_tray,visual_verification:p.visual_verification};
}
