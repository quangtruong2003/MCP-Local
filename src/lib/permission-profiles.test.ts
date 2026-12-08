import {describe,it,expect} from "vitest";
import {permissionProfiles,profileFor,profileLabel} from "./permission-profiles";
import type {Workspace} from "./types";
describe("permission profiles",()=>{
  it("recognizes every preset and uses exact backend wire names",()=>{
    for(const p of permissionProfiles){
      const ws={can_read:p.read,can_write:p.write,can_execute:p.execute,execution_mode:p.mode} as Workspace;
      expect(profileFor(ws)).toBe(p.id);
      expect(profileLabel(ws)).toBe(p.label);
    }
    expect(permissionProfiles.map(p=>p.id)).toEqual(["disabled","read_only","editor","developer","full_powershell"]);
  });
  it("does not mislabel custom execute-only or dormant PowerShell grants",()=>{
    expect(profileFor({can_read:false,can_write:false,can_execute:true,execution_mode:"approved_commands"} as Workspace)).toBe("custom");
    expect(profileFor({can_read:true,can_write:false,can_execute:false,execution_mode:"full_powershell"} as Workspace)).toBe("custom");
  });
});
