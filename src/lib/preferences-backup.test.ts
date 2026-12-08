import {describe,it,expect} from "vitest";
import {createPreferencesBackup,parsePreferencesBackup,MAX_BACKUP_BYTES} from "./preferences-backup";
import type {AppSettings} from "./types";
const settings={theme:"dark",close_to_tray:true,start_minimized_to_tray:false,agent_mode:"conservative",visual_verification:true,unrestricted_access:true,screen_capture_enabled:true,tailscale_hostname:"secret-host",browser_automation_enabled:true,launch_on_startup:true} as AppSettings;
describe("portable preferences",()=>{
  it("round trips only explicitly allowed fields",()=>{
    const raw=createPreferencesBackup(settings);
    expect(parsePreferencesBackup(raw)).toEqual({theme:"dark",close_to_tray:true,start_minimized_to_tray:false,agent_mode:"conservative",visual_verification:true});
    expect(raw).not.toMatch(/secret-host|unrestricted_access|screen_capture_enabled|browser_automation_enabled|launch_on_startup/);
  });
  it("rejects privilege fields, malformed values and unknown versions",()=>{
    for(const extra of [{unrestricted_access:true},{screen_capture_enabled:true},{__proto__:null},{theme:"invalid"},{close_to_tray:"true"}]){
      if(Object.keys(extra).length===0)continue;
      const raw=JSON.parse(createPreferencesBackup(settings));Object.assign(raw.preferences,extra);
      expect(()=>parsePreferencesBackup(JSON.stringify(raw))).toThrow();
    }
    const raw=JSON.parse(createPreferencesBackup(settings));raw.version=2;
    expect(()=>parsePreferencesBackup(JSON.stringify(raw))).toThrow();
    expect(()=>parsePreferencesBackup("{")).toThrow();
    expect(()=>parsePreferencesBackup(" ".repeat(MAX_BACKUP_BYTES+1))).toThrow();
    expect(()=>parsePreferencesBackup(createPreferencesBackup(settings).replace('"theme":','"__proto__":'))).toThrow();
  });
});
