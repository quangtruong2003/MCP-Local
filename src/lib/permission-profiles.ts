import type { Workspace } from "./types";

export const permissionProfiles = [
  {id:"disabled",label:"Disabled",description:"Deny new file and command calls using this workspace when unrestricted mode is off.",read:false,write:false,execute:false,mode:"approved_commands"},
  {id:"read_only",label:"Read only",description:"Inspect, list and search files without editing.",read:true,write:false,execute:false,mode:"approved_commands"},
  {id:"editor",label:"Editor",description:"Inspect and edit files; command execution stays off.",read:true,write:true,execute:false,mode:"approved_commands"},
  {id:"developer",label:"Developer",description:"Read, write and run approved developer programs; not a sandbox.",read:true,write:true,execute:true,mode:"approved_commands"},
  {id:"full_powershell",label:"Full PowerShell",description:"Read, write and execute PowerShell scripts with your Windows permissions.",read:true,write:true,execute:true,mode:"full_powershell"},
] as const;
export type PermissionProfile = typeof permissionProfiles[number]["id"];
// The backend enum uses an explicit wire spelling for PowerShell.
export function profileFor(ws:Workspace):PermissionProfile|"custom" {
  return permissionProfiles.find(p=>p.read===ws.can_read&&p.write===ws.can_write&&p.execute===ws.can_execute&&p.mode===ws.execution_mode)?.id??"custom";
}
export function profileLabel(ws:Workspace):string {
  return permissionProfiles.find(p=>p.id===profileFor(ws))?.label??"Custom";
}
