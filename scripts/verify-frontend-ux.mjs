// Isolated production-bundle smoke test. No live Tauri IPC, settings or credentials.
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { readFile, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve, extname, sep } from "node:path";
import assert from "node:assert/strict";

const root = resolve("target/ux-review-dist");
const profile = await mkdtemp(join(tmpdir(), "mcp-ux-smoke-"));
const mockModule = await readFile("node_modules/@tauri-apps/api/mocks.js", "utf8");
const stamp = Math.floor(Date.now()/1000);
const fixtureUsage = { since:stamp-86400, until:stamp, collected_since:stamp-43200,
  totals:{http_requests:42,http_errors:2,tool_calls:20,succeeded:17,failed:1,blocked:1,timed_out:1,cancelled:0,incomplete:0,tokens_in:12345,tokens_out:67890,bytes_in:49380,bytes_out:271560,approximate_payloads:2,average_ms:100,p50_ms:80,p95_ms:200,p99_ms:300},
  tools:[{label:"read_file",calls:20,tokens_in:12345,tokens_out:67890,failed:3,average_ms:100}],
  workspaces:[{label:"ws",calls:20,tokens_in:12345,tokens_out:67890,failed:3,average_ms:100}],
  buckets:Array.from({length:24},(_,i)=>({start:stamp-86400+i*3600,http_requests:i,tool_calls:i,tokens_in:i*100,tokens_out:i*200})),
  active:[{id:1,tool:"run_command",workspace:"ws",started_at:stamp-10}],active_count:1,peak_active:3,dropped:0,retention_truncated:false,
  recent:[{ts:stamp,tool:"read_file",workspace:"ws",outcome:"success",duration_ms:30,tokens_in:123,tokens_out:456}] };
const monitorSessionId="00000000-0000-4000-8000-000000000001";
const resource={ts:stamp-5,host_cpu:32.5,host_ram:8*1024**3,host_ram_total:16*1024**3,tree_cpu:8,tree_ram:256*1024**2,tree_processes:4,tree_read_bps:1024,tree_write_bps:2048,host_rx_bps:3000,host_tx_bps:1500,disk_available:40*1024**3,disk_total:100*1024**3};
const fixtureMonitor={since:stamp-86400,until:stamp,resources:[{...resource,ts:stamp-3600},resource],latest_resource:resource,
  health:{observed_seconds:3600,online_seconds:3500,paused_seconds:20,unknown_seconds:82800,probes:6,successful_probes:5,average_probe_ms:120,state_changes:3,
    latest_state:{ts:stamp-5,state:"online",paused:false},latest_probe:{ts:stamp-30,outcome:"ok",duration_ms:120},
    recent_probes:[{ts:stamp-30,outcome:"ok",duration_ms:120}],transitions:[{ts:stamp-60,state:"online",paused:false},{ts:stamp-120,state:"degraded",paused:false}],
    buckets:Array.from({length:24},(_,i)=>({start:stamp-86400+i*3600,online:i===23?3500:0,observed:i===23?3600:0,probes:i===23?6:0,successful:i===23?5:0,average_probe_ms:i===23?120:null}))},
  sessions:[{id:monitorSessionId,workspace:"ws",started_at:stamp-60,ended_at:stamp-5,calls:2,unsuccessful:1,tokens_in:100,tokens_out:300,active:1}],sessions_truncated:false,dropped:0};
const fixtureDetail={id:monitorSessionId,events:[{id:2,tool:"read_file",started_at:stamp-40,ended_at:stamp-5,duration_ms:35000,outcome:"success",tokens_in:80,tokens_out:250}],active:[{id:3,tool:"run_command",workspace:"ws",started_at:stamp-4,session_id:monitorSessionId}],next_before:null};
const fixture = {
  computer_status:{active:false,window_name:null,seconds_remaining:0,actions:0,observation_id:null,history:[]},
  computer_list_windows:[{id:"fixture-window-ticket",name:"Test window",application:"Fixture",geometry:{x:-278,y:-1440,width:1280,height:720},scale_factor:1}],
  computer_preview:null,
  connection_diagnostics: {app_version:"0.2.2",connection_state:"online",local_port:1421,fqdn:"private.fixture.invalid",paused:false,workspace_count:1,recent_sidecar_logs:["private fixture log"],mcp_diagnostics:{baseline_tool_count:45,baseline_schema_sha256:"test",schema_change_count:0,handler_instance_count:12,log_dropped:0,recent_events:[{seq:1,ts_unix_ms:stamp*1000,kind:"http_request",http_method:"POST",http_path:"/mcp",http_status:500,duration_ms:20},{seq:2,ts_unix_ms:stamp*1000,kind:"tool_call",tool_name:"read_file"}]}},
  active_execution_tasks: {limit:4,admitted:4,recent:[{id:'16',kind:'run_powershell',workspace:'ws',elapsed_ms:4200,outcome:'success'}],tasks:[{id:'17',kind:'run_command',workspace:'ws',elapsed_ms:12000,status:'running',matching_active:1},{id:'18',kind:'run_command',workspace:'ws',elapsed_ms:3000,status:'running',matching_active:1}]},
  usage_snapshot: fixtureUsage,
  monitor_snapshot: fixtureMonitor,
  session_detail: fixtureDetail,
  get_app_settings: { version: 6, start_on_launch: true, tailscale_hostname: "fixture", onboarding_complete: true, theme: "system", launch_on_startup: false, close_to_tray: true, start_minimized_to_tray: false, unrestricted_access: false, agent_mode: "conservative", screen_capture_enabled: false, capture_scope: "windows_only", visual_verification: true, browser_automation_enabled: false },
  connection_status: { state: { state: "online", fqdn: "fixture.invalid", endpoint: "https://fixture.invalid/mcp/test-only" }, local_port: 1421, paused: false },
  list_drives: ["X:/"],
  list_workspaces: [{ id: "ws", name: "Project Alpha", root_path: "D:/example", can_read: true, can_write: false, can_execute: false, execution_mode: "approved_commands", created_at:new Date(stamp*1000).toISOString(),updated_at:new Date(stamp*1000).toISOString() }],
  recent_audit: ["allow", "deny", "error"].map((decision, i) => ({
    id: 3-i,
    ts: new Date().toISOString(),
    source: "mcp",
    op: ["read_file", "write_file", "run_command"][i],
    decision,
    path: "src/example-" + i + ".ts",
    workspace_id: "ws",
    ...(decision === "deny" ? { error_code: "WRITE_DISABLED", detail: { docs: "https://example.com/write-help" } } : {}),
  })),
  tailscale_state_dir: "D:/fixture",
  app_version: "0.2.2",
  check_for_update: {
    current_version: "0.2.2",
    latest_version: "0.2.2",
    update_available: false,
    release_tag: "v0.2.2",
    release_name: "v0.2.2",
    release_notes: null,
    release_url: "https://github.com/quangtruong2003/MCP-Local/releases/tag/v0.2.2",
    published_at: "2026-12-08T00:00:00Z",
    installer_name: null,
    installer_size: null,
    has_sha256: false,
    can_install_in_app: false,
  },
  browser_runtime_status: { enabled: false, running: false, backend: "lightpanda", transport: "private_http", runtime_state: "uninitialized", lightpanda_version: null, native_tool_count: 0, contract_verified: false, wsl_installed: false, distro_ready: false, reboot_required: false, repair_required: false, capabilities: { native_mcp: true, native_http_sessions: true, full_native_tool_parity: false, visual_rendering: false, screenshots: false } },
};
const mime = { ".js":"text/javascript", ".css":"text/css", ".html":"text/html", ".woff2":"font/woff2" };
const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, "http://localhost");
    if (url.pathname === "/mock.js") {
      res.setHeader("Content-Type","text/javascript");
      res.end(mockModule + "\nconst fixture = " + JSON.stringify(fixture) + ";\n" + `
        window.__uxProbe = { delay: 0, usageActive: 0, usageMax: 0, hours: [], failNext: false };
        mockIPC(async (cmd, args) => {
          if(cmd==="active_execution_tasks"&&window.__finishCommand){
            const task=fixture.active_execution_tasks.tasks.find(t=>t.id===window.__finishCommand);
            if(task){
              fixture.active_execution_tasks.recent.unshift({id:task.id,kind:task.kind,workspace:task.workspace,elapsed_ms:task.elapsed_ms,outcome:"cancelled"});
              fixture.active_execution_tasks.tasks=fixture.active_execution_tasks.tasks.filter(t=>t!==task);
              fixture.active_execution_tasks.tasks.forEach(t=>t.matching_active=0);
              fixture.active_execution_tasks.admitted=fixture.active_execution_tasks.tasks.length;
            }
            window.__finishCommand=null;
          }
          if (cmd === "cancel_execution_task") {
            if(window.__failCancelOnce){window.__failCancelOnce=false;throw Error("Simulated cancellation failure");}
            const task=fixture.active_execution_tasks.tasks.find(t=>t.id===args.id);
            if(!task)return "not_found";
            if(task.status==="cancelling")return "already_requested";
            task.status="cancelling";return "requested";
          }
          if (cmd==="computer_start_session"){
            if(!fixture.get_app_settings.screen_capture_enabled||fixture.connection_status.paused||args.targetId!=="all-windows")throw Error("Denied");
            fixture.computer_status={full_enabled:true,active:false,window_name:"Fixture editor",session_id:null,activation_id:"fixture-activation",target_id:"fixture-target",target_available:true,target_foreground:false,seconds_remaining:0,actions:0,observation_id:null,history:[{action:"focus",outcome:"waiting for selected window or restore"}]};
            return structuredClone(fixture.computer_status);
          }
          if(cmd==="computer_activate_target"){
            if(args.activationId!==fixture.computer_status.activation_id||!fixture.computer_status.full_enabled)throw Error("Stale selection");
            Object.assign(fixture.computer_status,{target_foreground:true,active:true,session_id:"renewed-fixture-session",seconds_remaining:300});
            return structuredClone(fixture.computer_status);
          }
          if(cmd==="computer_stop_session"){
            fixture.computer_status={active:false,window_name:null,seconds_remaining:0,actions:0,observation_id:null,history:[{action:"session",outcome:"stopped"}]};
            return structuredClone(fixture.computer_status);
          }
          if (cmd === "update_app_settings") {
            if(!args.patch||"version" in args.patch||"settings" in args)throw Error("Expected explicit field patch");
            window.__settingsPatches=(window.__settingsPatches??[]).concat([structuredClone(args.patch)]);
            if(window.__failSettingsOnce){window.__failSettingsOnce=false;throw Error("Simulated settings save failure");}
            Object.assign(fixture.get_app_settings,args.patch);
            return structuredClone(fixture.get_app_settings);
          }
          if(cmd==="recent_audit"&&window.__addAuditOnce){
            window.__addAuditOnce=false;
            fixture.recent_audit.unshift({id:1000,ts:new Date().toISOString(),source:"mcp",op:"list_directory",decision:"allow",path:"src/held-view-check",workspace_id:"ws"});
          }
          if (cmd === "audit_history_page") {
            if(window.__failHistoryOnce){window.__failHistoryOnce=false;throw new Error("Simulated history failure");}
            const upper=args.upperId??105;
            const events=Array.from({length:105},(_,i)=>({id:105-i,ts:new Date().toISOString(),source:"mcp",op:"read_file",decision:i%2===0?"allow":"deny",path:"src/history-"+(105-i)+".ts",workspace_id:"ws"}))
              .filter(e=>e.id<=upper&&(args.before===null||e.id<args.before)&&(!args.decision||e.decision===args.decision)&&(!args.query||e.path.includes(args.query)));
            return {events:events.slice(0,50),upper_id:upper,next_before:events.length>50?events[49].id:null};
          }
          if (cmd === "add_workspace") {
            if(args.profile!=="read_only") throw new Error("Unexpected new workspace profile");
            const ws={id:"new-drive",name:"Fixture drive",root_path:args.rootPath,can_read:true,can_write:false,can_execute:false,execution_mode:"approved_commands",created_at:new Date().toISOString(),updated_at:new Date().toISOString()};
            fixture.list_workspaces.push(ws);
            return structuredClone(ws);
          }
          if (cmd === "set_workspace_profile") {
            if(window.__failProfileOnce){window.__failProfileOnce=false;throw new Error("Simulated profile save failure");}
            const ws=fixture.list_workspaces.find(w=>w.id===args.id);
            const perms={disabled:[false,false,false,"approved_commands"],read_only:[true,false,false,"approved_commands"],editor:[true,true,false,"approved_commands"],developer:[true,true,true,"approved_commands"],full_powershell:[true,true,true,"full_powershell"]}[args.profile];
            if(!ws||!perms)throw new Error("Invalid profile");
            [ws.can_read,ws.can_write,ws.can_execute,ws.execution_mode]=perms;
            return null;
          }
          if (cmd === "check_for_update") {
            if (window.__mockUpdateAvailable) {
              return {
                current_version: "0.2.2",
                latest_version: "0.3.0",
                update_available: true,
                release_tag: "v0.3.0",
                release_name: "Release v0.3.0",
                release_notes: "Faster UI and in-app updates.",
                release_url: "https://github.com/quangtruong2003/MCP-Local/releases/tag/v0.3.0",
                published_at: "2026-12-08T00:00:00Z",
                installer_name: "Local Workspace MCP Manager_0.3.0_x64-setup.exe",
                installer_size: 16 * 1024 * 1024,
                has_sha256: true,
                can_install_in_app: true,
              };
            }
            return structuredClone(fixture.check_for_update);
          }
          if (cmd === "install_update") {
            window.__installedUpdateTag = args?.expectedTag ?? null;
            return {
              version: "0.3.0",
              release_tag: args?.expectedTag ?? "v0.3.0",
              installer_name: "Local Workspace MCP Manager_0.3.0_x64-setup.exe",
              sha256: "a".repeat(64),
              sha256_verified: true,
              installer_launched: true,
            };
          }
          if (cmd === "plugin:opener|open_url") {
            if (window.__failOpenUrlOnce) {
              window.__failOpenUrlOnce = false;
              throw new Error("Url not allowed on the configured scope");
            }
            window.__openedUrls = (window.__openedUrls ?? []).concat([args.url]);
            return null;
          }
          if (cmd === "set_paused") {
            fixture.connection_status.paused = args.paused;
            return null;
          }
          if (cmd === "usage_snapshot") {
            const probe = window.__uxProbe;
            const hours = args?.hours;
            probe.hours.push(hours);
            probe.usageActive++;
            probe.usageMax = Math.max(probe.usageMax, probe.usageActive);
            const delay = probe.delay;
            try {
              if (delay) await new Promise(resolve => setTimeout(resolve, delay));
              if (probe.failNext) { probe.failNext = false; throw new Error("Simulated IPC unavailable"); }
              if (delay) return {...fixture[cmd], totals:{...fixture[cmd].totals, tokens_out: hours * 1000}};
              return fixture[cmd];
            } finally { probe.usageActive--; }
          }
          if (Object.hasOwn(fixture, cmd)) return structuredClone(fixture[cmd]);
          throw new Error("Unexpected mocked IPC: " + cmd);
        }, { shouldMockEvents: true });
      `);
      return;
    }
    const path = resolve(root, "." + (url.pathname === "/" ? "/index.html" : url.pathname));
    if (!path.startsWith(root + sep)) throw new Error("invalid path");
    let data = await readFile(path);
    if (extname(path) === ".html") data = data.toString().replace("<head>", '<head><script type="module" src="/mock.js"></script>');
    res.setHeader("Content-Type",mime[extname(path)] || "application/octet-stream");
    res.end(data);
  } catch { res.writeHead(404); res.end(); }
});
const sleep = (ms) => new Promise(r => setTimeout(r,ms));
let browser, socket;
try {
  await new Promise(r => server.listen(0,"127.0.0.1",r));
  const origin = "http://127.0.0.1:" + server.address().port;
  const edge = process.env.EDGE_PATH || "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";
  browser = spawn(edge, ["--headless=new","--disable-gpu","--no-first-run","--no-default-browser-check","--disable-background-networking","--remote-debugging-port=0","--user-data-dir="+profile,"about:blank"], {stdio:"ignore"});
  let port;
  for(let i=0;i<100;i++){ try { port=(await readFile(join(profile,"DevToolsActivePort"),"utf8")).split(/\r?\n/)[0]; break; } catch { await sleep(100); } }
  assert(port,"Isolated Edge did not start");
  const pages = await (await fetch("http://127.0.0.1:"+port+"/json/list")).json();
  socket = new WebSocket(pages.find(p=>p.type==="page").webSocketDebuggerUrl);
  await new Promise((r,j)=>{socket.addEventListener("open",r,{once:true});socket.addEventListener("error",j,{once:true});});
  let id=0;
  const pending=new Map(), errors=[];
  socket.addEventListener("message", e=>{const m=JSON.parse(e.data); if(m.id){ const p=pending.get(m.id);if(p){pending.delete(m.id);m.error?p.reject(new Error(m.error.message)):p.resolve(m.result);}} else if(m.method==="Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.text);});
  function cdp(method,params={}) { return new Promise((resolve,reject)=>{const n=++id; pending.set(n,{resolve,reject});socket.send(JSON.stringify({id:n,method,params}));}); }
  async function evaluate(expression) { const r=await cdp("Runtime.evaluate",{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.text);return r.result.value; }
  async function until(expression) { for(let i=0;i<60;i++){if(await evaluate(expression))return;await sleep(80);}throw Error("Timed out: "+expression); }
  async function click(selector) { assert(await evaluate("(() => { const e=document.querySelector("+JSON.stringify(selector)+");if(!e)return false;e.click();return true;})()"),selector); }
  async function navigate(label) { assert(await evaluate("(() => { const e=[...document.querySelectorAll('nav button')].find(e=>e.textContent.trim()==="+JSON.stringify(label)+");if(!e)return false;e.click();return true;})()")); await until("document.querySelector('h1')?.textContent==="+JSON.stringify(label)+" && !document.body.innerText.includes('Loading page…')"); }
  async function search(value) { await evaluate("(() => {const e=document.querySelector('input[aria-label=\"Search activity\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,"+JSON.stringify(value)+");e.dispatchEvent(new Event('input',{bubbles:true}));})()"); }
  async function noOverflow(label) { const result=await evaluate("({viewport:innerWidth,body:document.documentElement.scrollWidth,main:document.querySelector('main').scrollWidth,mainWidth:document.querySelector('main').clientWidth})");assert(result.body<=result.viewport+1 && result.main<=result.mainWidth+1,label+" overflow: "+JSON.stringify(result)); }
  await cdp("Runtime.enable"); await cdp("Page.enable");
  await cdp("Page.navigate",{url:origin}); await until("document.body?.innerText.includes('Ready for ChatGPT')");
  for(const [width,height,mobile] of [[1280,800,false],[980,720,false],[720,480,false],[390,844,true]]) {
    await cdp("Emulation.setDeviceMetricsOverride",{width,height,deviceScaleFactor:1,mobile:false});
    await cdp("Emulation.setTouchEmulationEnabled",{enabled:mobile,maxTouchPoints:1});
    for(const label of ["Dashboard","Workspaces","Activity","Settings"]){await navigate(label);await noOverflow(label+" "+width);}
    await click('[aria-label="Pause MCP access globally"]');
    await until("document.body.innerText.includes('MCP access is paused.')");
    await navigate("Dashboard");
    await until("document.querySelector('#dash-pause')?.getAttribute('aria-checked')==='true'");
    await navigate("Settings");
    await click('[aria-label="Resume MCP access globally"]');
    await until("!document.body.innerText.includes('MCP access is paused.')");
    console.log("PASS global pause and resume",width);

    if(width===1280) {
      await cdp("Input.dispatchKeyEvent",{type:"keyDown",key:"k",code:"KeyK",modifiers:2,windowsVirtualKeyCode:75});
      await cdp("Input.dispatchKeyEvent",{type:"keyUp",key:"k",code:"KeyK",modifiers:2,windowsVirtualKeyCode:75});
    } else await click('[aria-label="Quick navigation"]');
    await until("!!document.querySelector('input[aria-label=\\\"Search pages\\\"]')");
    await evaluate("(() => {const e=document.querySelector('input[aria-label=\\\"Search pages\\\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'workspaces');e.dispatchEvent(new Event('input',{bubbles:true}));})()");
    await until("document.querySelector('[aria-label=\\\"Matching pages\\\"]').querySelectorAll('button').length===1");
    await cdp("Input.dispatchKeyEvent",{type:"keyDown",key:"Enter",code:"Enter",windowsVirtualKeyCode:13,nativeVirtualKeyCode:13,text:"\r",unmodifiedText:"\r"});
    await cdp("Input.dispatchKeyEvent",{type:"keyUp",key:"Enter",code:"Enter",windowsVirtualKeyCode:13});
    await until("document.querySelector('h1')?.textContent==='Workspaces' && !document.querySelector('[role=dialog]') && !document.body.innerText.includes('Loading page…')");
    await navigate("Dashboard");
    await click('#dash-pause');
    await until("document.body.innerText.includes('MCP access is paused.')");
    assert(await evaluate("!document.querySelector('[role=alertdialog]')"),"Pause should not require confirmation");
    await click('#dash-pause');
    await until("!document.body.innerText.includes('MCP access is paused.')");
    await until("document.body.innerText.includes('Estimated tokens out')");
    await until("document.body.innerText.includes('67,890') || document.body.innerText.includes('67890') || document.body.innerText.includes('67.890')");
    await noOverflow("Dashboard usage "+width);
    // Verify the actual first viewport, not merely absence of horizontal overflow.
    await evaluate("document.querySelector('main').scrollTop=0");
    await sleep(200);
    const geometry=await evaluate(`(()=>{
      const labels=["HTTP requests","Completed / ended tool calls","Estimated tokens in","Estimated tokens out","Average latency","P95 latency","Active calls","Blocked / errors"];
      const rect=e=>{const r=e.getBoundingClientRect();return {x:Math.round(r.x),y:Math.round(r.y),right:Math.round(r.right),bottom:Math.round(r.bottom),width:Math.round(r.width)}};
      const metrics=labels.map(label=>{const e=[...document.querySelectorAll('p')].find(p=>p.textContent===label);return e?rect(e.parentElement):null;});
      return {metrics,analytics:rect(document.querySelector('[aria-label="Analytics"]')),connection:rect(document.querySelector('[aria-label="Connection"]')),chart:rect(document.querySelector('[aria-label="Request history"]')),viewport:{width:innerWidth,height:innerHeight}};
    })()`);
    console.log("DASHBOARD_GEOMETRY",JSON.stringify(geometry));
    assert(geometry.metrics.slice(0,4).every(r=>r&&r.bottom<=height),"Primary KPIs must be visible on first viewport "+width);
    if(width>=980){
      assert(geometry.metrics.every(r=>r&&r.bottom<=height),"All 8 KPIs must be visible on desktop "+width);
      assert(geometry.analytics.x<geometry.connection.x && geometry.connection.x>=geometry.analytics.right-1,"Desktop connection must sit beside analytics");
      assert(geometry.chart.bottom<=height,"Desktop chart must fit in first viewport "+width);
    }
    if(width===1280){
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Usage detail view\\\"] button')].find(e=>e.textContent==='Tools & workspaces')).click()");
      await until("document.body.innerText.includes('Top tools') && document.body.innerText.includes('Top workspaces')");
      await noOverflow("Tool breakdown");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Usage detail view\\\"] button')].find(e=>e.textContent==='Recent calls')).click()");
      await until("document.body.innerText.includes('Recent tool calls')");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Usage detail view\\\"] button')].find(e=>e.textContent==='Overview')).click()");
      await until("!!document.querySelector('[aria-label=\\\"Request history\\\"]')");
      console.log("PASS dashboard detail views, first-viewport metrics");
    }

    await until("!!document.querySelector('[aria-label=\\\"Cancel command 18\\\"]')");
    await click('[aria-label="Cancel command 18"]');
    await until("document.querySelector('[role=dialog]')?.innerText.includes('Cancel this command?')");
    await noOverflow("Cancel command dialog "+width);
    await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Keep running')).click()");
    await until("!document.querySelector('[role=dialog]')");
    if(width===1280){
      await click('[aria-label="Cancel command 17"]');
      await evaluate("window.__failCancelOnce=true");
      await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Cancel command')).click()");
      await until("document.querySelector('[role=dialog] [role=alert]')?.textContent.includes('Simulated cancellation failure')");
      await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Cancel command')).click()");
      await until("document.body.innerText.includes('Cancellation requested. Waiting for runner cleanup.') && document.querySelector('[aria-label=\\\"Cancel command 17\\\"]')?.disabled");
      assert(await evaluate("!document.querySelector('[aria-label=\\\"Cancel command 18\\\"]').disabled"),"Other task must remain cancellable");
      await until("document.body.innerText.includes('Execution capacity reached') && document.body.innerText.includes('1 matching active command')");
      await evaluate("window.__finishCommand='17'");
      await click('[aria-label="Refresh active commands"]');
      await until("document.body.innerText.includes('Command #17: Cancelled.') && !document.body.innerText.includes('Execution capacity reached')");
      assert(await evaluate("!document.querySelector('[aria-label=\\\"Cancel command 17\\\"]')"),"Finished task must leave active list");
      assert(await evaluate("!document.body.innerText.includes('matching active command')"),"Duplicate warning must clear when peer finishes");
      console.log("PASS command cancel preview, failure/retry, scoped cancellation state, terminal result and capacity recovery");
    }
    await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.includes('Recent command results'))).click()");
    await until("document.querySelector('#recent-command-results')&&!document.querySelector('#recent-command-results').hidden");
    await noOverflow("Recent command results "+width);
    assert(await evaluate("document.querySelector('#recent-command-results').innerText.includes('PowerShell #16')"),"Recent history missing");
    await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.includes('Recent command results'))).click()");
    await until("document.querySelector('#recent-command-results').hidden");
    await until("document.body.innerText.includes('Earlier periods are unknown')");
    assert(await evaluate("!!document.querySelector('[aria-label*=\"Before collection\"]')"),"Pre-collection bucket must be marked unknown");
    if(width===1280){
      await cdp("Page.setDownloadBehavior",{behavior:"allow",downloadPath:profile});
      await click('[aria-label="Export usage JSON"]');
      let exported;
      for(let i=0;i<50;i++){
        try{exported=JSON.parse(await readFile(join(profile,"mcp-usage-24h.json"),"utf8"));break;}catch{await sleep(100);}
      }
      assert.equal(exported?.schema_version,1,"Versioned JSON download");
      assert.equal(exported.totals.tokens_out,67890);
      assert(!("active" in exported),"Live identities must not be exported");
      assert(!JSON.stringify(exported).includes("test-only"),"Capability must not appear in export");
    }
    assert(await evaluate("!document.body.innerText.includes('test-only')"),"Capability must be hidden by default");
    await click('[aria-label="Reveal endpoint URL"]');
    await until("document.body.innerText.includes('test-only')");
    await click('[aria-label="Hide endpoint URL"]');
    await until("!document.body.innerText.includes('test-only')");
    if(width===1280){
      await evaluate("Object.assign(window.__uxProbe,{delay:700,usageMax:0,hours:[]})");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Analytics time range\\\"] button')].find(e=>e.textContent==='1h')).click()");
      await until("window.__uxProbe.usageActive===1");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Analytics time range\\\"] button')].find(e=>e.textContent==='30d')).click()");
      await until("window.__uxProbe.hours.includes(720) && window.__uxProbe.usageActive===0 && document.body.innerText.includes('720,000')");
      assert(await evaluate("window.__uxProbe.usageMax===1"),"Overlapping usage requests during rapid range changes");
      assert(await evaluate("!document.body.innerText.includes('1,000')"),"Stale usage response overwrote current range");
      await evaluate("Object.assign(window.__uxProbe,{delay:0,failNext:true})");
      await click('[aria-label="Refresh usage"]');
      await until("document.body.innerText.includes('Usage unavailable')");
      await click('[aria-label="Refresh usage"]');
      await until("!document.body.innerText.includes('Usage unavailable') && document.body.innerText.includes('67,890')");
      console.log("PASS slow IPC, latest range wins, single-flight, manual error recovery");
    }
    await evaluate("([...document.querySelectorAll('[aria-label=\\\"Analytics time range\\\"] button')].find(e=>e.textContent==='7d')).click()");
    await until("document.body.innerText.includes('Estimated tokens out')");
    await evaluate("([...document.querySelectorAll('[aria-label=\\\"Traffic metric\\\"] button')].find(e=>e.textContent==='Tokens')).click()");
    await until("!!document.querySelector('[aria-label=\\\"Token history\\\"]')");
    await noOverflow("Dashboard token chart "+width);
    await evaluate("([...document.querySelectorAll('[aria-label=\\\"Analytics section\\\"] button')].find(e=>e.textContent.includes('Monitoring'))).click()");
    await until("document.body.innerText.includes('Host CPU') && document.body.innerText.includes('32.5%')");
    await noOverflow("System resource monitor "+width);
    await evaluate("([...document.querySelectorAll('[aria-label=\\\"Resource metric\\\"] button')].find(e=>e.textContent==='Network')).click()");
    await until("document.querySelector('[aria-label=\\\"Resource history chart\\\"]').getAttribute('role')==='group'");
    await evaluate("([...document.querySelectorAll('[aria-label=\\\"Monitoring section\\\"] button')].find(e=>e.textContent.includes('Connection health'))).click()");
    await until("document.body.innerText.includes('Observed online share') && document.body.innerText.includes('97.2%')");
    await noOverflow("Connection health "+width);
    await evaluate("([...document.querySelectorAll('[aria-label=\\\"Monitoring section\\\"] button')].find(e=>e.textContent.includes('Session timeline'))).click()");
    await until("!!document.querySelector('[aria-label=\\\"Search activity sessions\\\"]')");
    await evaluate("document.querySelector('[aria-label=\\\"Session timeline\\\"] article button').click()");
    await until("document.body.innerText.includes('Call timeline') && document.body.innerText.includes('35.0 s')");
    await noOverflow("Session timeline "+width);
    await evaluate("(() => {const e=document.querySelector('input[aria-label=\\\"Search activity sessions\\\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'missing');e.dispatchEvent(new Event('input',{bubbles:true}));})()");
    await until("document.body.innerText.includes('No sessions match your filters')");
    await navigate("Settings");
    for (const section of ["Connection","Browser","Agent","Computer Use","Diagnostics","General"]) {
      assert(await evaluate("(() => {const e=[...document.querySelectorAll('[aria-label=\\\"Settings sections\\\"] button')].find(e=>e.textContent.trim()==="+JSON.stringify(section)+");if(!e)return false;e.click();return true;})()"));
      await until("([...document.querySelectorAll('[aria-label=\\\"Settings sections\\\"] button')].find(e=>e.textContent.trim()==="+JSON.stringify(section)+")?.getAttribute('aria-pressed')==='true')");
      await noOverflow("Settings/"+section+" "+width);
      if(section==="Computer Use"){
        await until("document.body.innerText.includes('Control is off.')");
        await noOverflow("Computer Use disabled "+width);
        assert(await evaluate("document.querySelector('#computer-use-enabled')?.disabled===true"),"No control grant while capture disabled");
      }
      if(section==="General"&&width===1280){
        await cdp("Page.setDownloadBehavior",{behavior:"allow",downloadPath:profile});
        await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.includes('Export preferences'))).click()");
        let backup;
        for(let i=0;i<50;i++){try{backup=JSON.parse(await readFile(join(profile,"mcp-preferences.json"),"utf8"));break;}catch{await sleep(100);}}
        assert.equal(backup?.format,"mcp-workspace-preferences");
        assert.deepEqual(Object.keys(backup.preferences).sort(),["agent_mode","close_to_tray","start_minimized_to_tray","theme","visual_verification"]);
        const inject=async(obj)=>evaluate("(() => {const e=document.querySelector('input[aria-label=\\\"Select preferences backup\\\"]');const dt=new DataTransfer();dt.items.add(new File(["+JSON.stringify(JSON.stringify(obj))+"],'backup.json',{type:'application/json'}));e.files=dt.files;e.dispatchEvent(new Event('change',{bubbles:true}));})()");
        await inject({...backup,preferences:{...backup.preferences,unrestricted_access:true}});
        await until("document.body.innerText.includes('Backup contains invalid or unsupported preferences')");
        await inject({...backup,preferences:{...backup.preferences,theme:"dark",close_to_tray:false}});
        await until("([...document.querySelectorAll('[role=dialog] button')].some(e=>e.textContent==='Restore preferences'&&!e.disabled))");
        await noOverflow("Restore preferences "+width);
        await evaluate("window.__failSettingsOnce=true");
        await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Restore preferences')).click()");
        await until("document.querySelector('[role=dialog]')?.innerText.includes('Simulated settings save failure')");
        await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Restore preferences')).click()");
        await until("document.body.innerText.includes('Preferences restored.') && document.documentElement.classList.contains('dark')");
        assert(await evaluate("window.__settingsPatches.every(p=>!('screen_capture_enabled' in p)&&!('unrestricted_access' in p)&&!('capture_scope' in p))"),"Backup must not change access privileges");
        await until("!document.querySelector('[role=dialog]')");
        await inject(backup);
        await until("([...document.querySelectorAll('[role=dialog] button')].some(e=>e.textContent==='Restore preferences'&&!e.disabled))");
        await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Restore preferences')).click()");
        await until("!document.querySelector('[role=dialog]')");
        await click('#setting-close-tray');
        await until("window.__settingsPatches.at(-1)?.close_to_tray===false && Object.keys(window.__settingsPatches.at(-1)).length===1");
        console.log("PASS preferences export/import, privilege field rejection, save error recovery, field patch");
      }
      if(section==="Diagnostics") {
        await until("document.body.innerText.includes('2 of 2 recent events')");
        await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent==='Issues only')).click()");
        await until("document.body.innerText.includes('1 of 2 recent events')");
        await noOverflow("Diagnostics events "+width);
      }
    }
    if(width===1280){
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Settings sections\\\"] button')].find(e=>e.textContent.trim()==='Agent')).click()");
      const capture=await evaluate("(()=>{const e=[...document.querySelectorAll('[role=switch]')].find(x=>x.id.includes('capture'));return e?.id})()");
      assert(capture,"Screen capture switch");
      await click("#"+capture);
      await until("document.querySelector('#"+capture+"')?.getAttribute('aria-checked')==='true'");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Settings sections\\\"] button')].find(e=>e.textContent.trim()==='Computer Use')).click()");
      await until("document.querySelector('#computer-use-enabled')?.getAttribute('aria-checked')==='false'");
      await click("#computer-use-enabled");
      await until("document.querySelector('#computer-use-enabled')?.getAttribute('aria-checked')==='true'&&document.body.innerText.includes('Computer Use is on.')");
      await until("document.body.innerText.includes('Waiting for the selected window to be active.')");
      await noOverflow("Computer Use active, foreground recovery");
      await evaluate("document.querySelector('main').scrollTop=0");await sleep(120);
      const controlShot=await cdp("Page.captureScreenshot",{format:"png"});
      await writeFile("target/desktop-review-computer-use.png",Buffer.from(controlShot.data,"base64"));
      await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent==='Activate selected window')).click()");
      await until("!document.body.innerText.includes('Waiting for the selected window to be active.')");
      await click("#computer-use-enabled");
      await until("document.body.innerText.includes('Control is off.')");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Settings sections\\\"] button')].find(e=>e.textContent.trim()==='Agent')).click()");
      await click("#"+capture);
      await until("document.querySelector('#"+capture+"')?.getAttribute('aria-checked')==='false'");
      console.log("PASS Computer Use single switch, expired-session recovery, stop");
    }
    await navigate("Workspaces");
    await evaluate("(()=>{const e=document.querySelector('[aria-label=\\\"Filter stored permission profile\\\"]');e.value='disabled';e.dispatchEvent(new Event('change',{bubbles:true}));})()");
    await until("document.body.innerText.includes('No matching workspaces')");
    await evaluate("(()=>{const e=document.querySelector('[aria-label=\\\"Filter stored permission profile\\\"]');e.value='all';e.dispatchEvent(new Event('change',{bubbles:true}));})()");
    await until("!!document.querySelector('[aria-label=\\\"Change profile for Project Alpha\\\"]')");
    await evaluate("(()=>{const e=document.querySelector('[aria-label=\\\"Sort workspaces\\\"]');e.value='recent';e.dispatchEvent(new Event('change',{bubbles:true}));})()");
    await until("document.querySelector('[aria-label=\\\"Sort workspaces\\\"]').value==='recent'");

    await click('[aria-label="Change profile for Project Alpha"]');
    await until("document.body.innerText.includes('Change permission profile')");
    await noOverflow("Permission profiles "+width);
    await click('input[name="permission-profile"][value="editor"]');
    if(width===1280){
      await evaluate("window.__failProfileOnce=true");
      await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Apply profile')).click()");
      await until("document.querySelector('[role=dialog] [role=alert]')?.textContent.includes('Simulated profile save failure')");
      assert(await evaluate("document.querySelector('#ws-write-ws')?.getAttribute('aria-checked')==='false'"),"Failed save must preserve old permissions");
    }
    await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Apply profile')).click()");
    await until("document.querySelector('#ws-write-ws')?.getAttribute('aria-checked')==='true' && !document.querySelector('[role=dialog]')");
    assert(await evaluate("document.querySelector('#ws-exec-ws')?.getAttribute('aria-checked')==='false'"),"Editor must not enable execution");
    await click('[aria-label="Change profile for Project Alpha"]');
    await click('input[name="permission-profile"][value="disabled"]');
    await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Cancel')).click()");
    await until("!document.querySelector('[role=dialog]')");
    assert(await evaluate("document.querySelector('#ws-write-ws')?.getAttribute('aria-checked')==='true'"),"Cancel must preserve access");
    await click('[aria-label="Change profile for Project Alpha"]');
    await click('input[name="permission-profile"][value="read_only"]');
    await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Apply profile')).click()");
    await until("document.querySelector('#ws-write-ws')?.getAttribute('aria-checked')==='false' && !document.querySelector('[role=dialog]')");
    if(width===1280){
      await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.includes('Add drive'))).focus()");
      await cdp("Input.dispatchKeyEvent",{type:"keyDown",key:"ArrowDown",code:"ArrowDown",windowsVirtualKeyCode:40});
      await cdp("Input.dispatchKeyEvent",{type:"keyUp",key:"ArrowDown",code:"ArrowDown",windowsVirtualKeyCode:40});
      await until("([...document.querySelectorAll('[role=menuitem]')].some(e=>e.textContent.includes('X:/')))");
      await evaluate("([...document.querySelectorAll('[role=menuitem]')].find(e=>e.textContent.includes('X:/'))).click()");
      await until("document.body.innerText.includes('Add approved root')");
      assert(await evaluate("document.querySelector('input[name=permission-profile][value=read_only]').checked"),"New workspace defaults to read only");
      await evaluate("([...document.querySelectorAll('[role=dialog] button')].find(e=>e.textContent==='Add workspace')).click()");
      await until("document.querySelector('#ws-read-new-drive')?.getAttribute('aria-checked')==='true' && !document.querySelector('[role=dialog]')");
      assert(await evaluate("document.querySelector('#ws-write-new-drive').getAttribute('aria-checked')==='false' && document.querySelector('#ws-exec-new-drive').getAttribute('aria-checked')==='false'"),"New workspace must not get write or execute");
    }
    await evaluate("(() => {const e=document.querySelector('input[aria-label=\\\"Search workspaces\\\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'missing');e.dispatchEvent(new Event('input',{bubbles:true}));})()");
    await until("document.body.innerText.includes('No matching workspaces')");
    await navigate("Activity");
    if(width===1280){
      await click('[aria-label="Hold live activity view"]');
      await until("document.body.innerText.includes('View held · MCP and audit recording continue.')");
      await evaluate("window.__addAuditOnce=true");
      await click('[aria-label="Refresh activity"]');
      await until("document.body.innerText.includes('1 new record(s) in the current live buffer.')");
      assert(await evaluate("!document.body.innerText.includes('src/held-view-check')"),"Held view must not change during refresh");
      await click('[aria-label="Resume live activity view"]');
      await until("document.body.innerText.includes('src/held-view-check')");
      console.log("PASS hold live view, background audit refresh, resume");
    }
    await search("project alpha read");
    await until("document.body.innerText.includes('Showing 1 of 4')");
    await search(""); await until("document.body.innerText.includes('Showing 4 of 4')");
    await evaluate("([...document.querySelectorAll('[aria-label=\\\"Activity view\\\"] button')].find(e=>e.textContent==='Audit history')).click()");
    await until("document.body.innerText.includes('Page 1 · 50 decisions')");
    await noOverflow("Audit history "+width);
    if(width===1280){
      await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.trim()==='Next')).click()");
      await until("document.body.innerText.includes('Page 2 · 50 decisions')");
      await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.trim()==='Next')).click()");
      await until("document.body.innerText.includes('Page 3 · 5 decisions')");
      await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.trim()==='Previous')).click()");
      await until("document.body.innerText.includes('Page 2 · 50 decisions')");
      await evaluate("window.__failHistoryOnce=true");
      await click('[aria-label="Refresh history snapshot"]');
      await until("document.body.innerText.includes('Simulated history failure')");
      await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.trim()==='Retry')).click()");
      await until("document.body.innerText.includes('Page 1 · 50 decisions')");
      await evaluate("(() => {const e=document.querySelector('input[aria-label=\\\"Search audit history\\\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'history-1.ts');e.dispatchEvent(new Event('input',{bubbles:true}));})()");
      await evaluate("([...document.querySelectorAll('button')].find(e=>e.textContent.trim()==='Search')).click()");
      await until("document.body.innerText.includes('Page 1 · 1 decisions')");
    }
    await evaluate("([...document.querySelectorAll('[aria-label=\\\"Activity view\\\"] button')].find(e=>e.textContent==='Live activity')).click()");
    await until("document.body.innerText.includes('Showing 4 of 4')");
    const visibleDetails = '[aria-label="Open details for Read file"]';
    assert(await evaluate("(() => {const e=[...document.querySelectorAll("+JSON.stringify(visibleDetails)+")].find(e=>e.getClientRects().length);if(!e)return false;e.focus();return true;})()"));
    await cdp("Page.bringToFront");
    await cdp("Input.dispatchKeyEvent",{type:"keyDown",key:"Enter",code:"Enter",windowsVirtualKeyCode:13,nativeVirtualKeyCode:13,text:"\r",unmodifiedText:"\r"});
    await cdp("Input.dispatchKeyEvent",{type:"keyUp",key:"Enter",code:"Enter",windowsVirtualKeyCode:13});
    await until("!!document.querySelector('[role=dialog]')");
    await cdp("Input.dispatchKeyEvent",{type:"keyDown",key:"Escape",code:"Escape",windowsVirtualKeyCode:27});
    await cdp("Input.dispatchKeyEvent",{type:"keyUp",key:"Escape",code:"Escape",windowsVirtualKeyCode:27});
    await until("!document.querySelector('[role=dialog]')");
    await until("document.activeElement?.getAttribute('aria-label')==='Open details for Read file'");
    if(width===1280){
      // Real browser animation state, including an early close mid-enter.
      await cdp("Emulation.setEmulatedMedia",{features:[{name:"prefers-color-scheme",value:"dark"},{name:"prefers-reduced-motion",value:"no-preference"}]});
      await click(visibleDetails);
      await until("document.querySelector('[data-slot=sheet-content]')?.getAttribute('data-state')==='open'");
      assert(await evaluate("getComputedStyle(document.querySelector('[data-slot=sheet-content]')).animationName==='sheet-in'"));
      await evaluate("document.querySelector('[data-slot=sheet-content] > button').click()");
      await until("document.querySelector('[data-slot=sheet-content]')?.getAttribute('data-state')==='closed'");
      assert(await evaluate("document.querySelector('[data-slot=sheet-content]').textContent.includes('Read file')"),"Outgoing sheet must retain its content");
      await until("!document.querySelector('[data-slot=sheet-content]')");
      for(let i=0;i<4;i++){
        await click(visibleDetails);
        await until("!!document.querySelector('[data-slot=sheet-content]')");
        await evaluate("document.querySelector('[data-slot=sheet-content] > button').click()");
        await until("!document.querySelector('[data-slot=sheet-content]')");
      }
      await click('[aria-label="Quick navigation"]');
      await until("!!document.querySelector('[data-slot=dialog-content]')");
      assert(await evaluate("getComputedStyle(document.querySelector('[data-slot=dialog-content]')).animationName==='modal-in'"));
      await cdp("Input.dispatchKeyEvent",{type:"keyDown",key:"Escape",code:"Escape",windowsVirtualKeyCode:27});
      await cdp("Input.dispatchKeyEvent",{type:"keyUp",key:"Escape",code:"Escape",windowsVirtualKeyCode:27});
      await until("!document.querySelector('[data-slot=dialog-content]')");
      await until("document.activeElement?.getAttribute('aria-label')==='Quick navigation'");
      console.log("PASS motion enter/exit, interrupted sheet close, four reopen cycles, focus restoration");

      // Additive M3 checks: Activity workspace filter, AuditDetailSheet actions,
      // delegated external link handler + blocked/error toasts, Ctrl+K jumps & secret-free action,
      // and DiagnosticsPanel collapsed sidecar logs.
      await evaluate("(()=>{const e=document.querySelector('select[aria-label=\\\"Filter by workspace\\\"]');e.value='new-drive';e.dispatchEvent(new Event('change',{bubbles:true}));})()");
      await until("document.body.innerText.includes('Showing 0 of 4')");
      await evaluate("(()=>{const e=document.querySelector('select[aria-label=\\\"Filter by workspace\\\"]');e.value='ws';e.dispatchEvent(new Event('change',{bubbles:true}));})()");
      await until("document.body.innerText.includes('Showing 4 of 4')");
      await evaluate("(()=>{const e=document.querySelector('select[aria-label=\\\"Filter by workspace\\\"]');e.value='';e.dispatchEvent(new Event('change',{bubbles:true}));})()");
      console.log("PASS Activity workspace filter");

      const denyDetails='[aria-label="Open details for Write file"]';
      assert(await evaluate("(()=>{const e=[...document.querySelectorAll("+JSON.stringify(denyDetails)+")].find(el=>el.getClientRects().length);if(!e)return false;e.click();return true;})()"),"Deny details button");
      await until("!!document.querySelector('[data-slot=sheet-content]')");
      assert(await evaluate("!!document.querySelector('[data-slot=sheet-content] [aria-label=\\\"Copy path\\\"]') && !!document.querySelector('[data-slot=sheet-content] [aria-label=\\\"Copy detail JSON\\\"]') && !!document.querySelector('[data-slot=sheet-content] [aria-label=\\\"Copy external link\\\"]')"),"AuditDetailSheet copy buttons missing");
      await evaluate("window.__openedUrls=[]");
      await evaluate("([...document.querySelectorAll('[data-slot=sheet-content] button')].find(b=>b.textContent.includes('https://example.com/write-help'))).click()");
      await until("(window.__openedUrls||[]).includes('https://example.com/write-help')");
      await evaluate("([...document.querySelectorAll('[data-slot=sheet-content] button')].find(b=>b.textContent.includes('Open Workspaces'))).click()");
      await until("document.querySelector('h1')?.textContent==='Workspaces' && !document.querySelector('[data-slot=sheet-content]')");
      console.log("PASS AuditDetailSheet copy, safe link open, and contextual recovery navigation");

      await evaluate(`(()=>{
        const wrap=document.createElement('div');
        wrap.id='ux-link-probe';
        wrap.innerHTML='<a id="ux-good-link" href="https://example.com/ux-click">Good</a><button id="ux-btn-link" type="button" data-open-url="https://example.com/ux-button">Button Link</button><a id="ux-bad-link" href="javascript:alert(1)">Bad</a>';
        document.body.appendChild(wrap);
      })()`);
      await click('#ux-good-link');
      await until("(window.__openedUrls||[]).includes('https://example.com/ux-click')");
      assert.equal(await evaluate("location.pathname"),"/");
      await click('#ux-btn-link');
      await until("(window.__openedUrls||[]).includes('https://example.com/ux-button')");
      await evaluate("document.querySelector('#ux-good-link').dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true,button:0,ctrlKey:true}))");
      await until("(window.__openedUrls||[]).filter(u=>u==='https://example.com/ux-click').length>=2");
      assert.equal(await evaluate("location.pathname"),"/");
      await click('#ux-bad-link');
      await until("document.body.innerText.includes('Blocked unsafe or unsupported URL scheme')");
      assert.equal(await evaluate("location.pathname"),"/");
      await evaluate("window.__failOpenUrlOnce=true");
      await click('#ux-good-link');
      await until("document.body.innerText.includes('Url not allowed on the configured scope')");
      await evaluate("document.querySelector('#ux-link-probe')?.remove()");
      console.log("PASS external link, button, and Ctrl+Click interception + blocked/error toasts without navigation");

      await click('[aria-label="Quick navigation"]');
      await until("!!document.querySelector('input[aria-label=\\\"Search pages\\\"]')");
      assert(await evaluate("!document.querySelector('[aria-label=\\\"Matching pages\\\"]').innerHTML.includes('test-only')"),"Quick nav must never expose endpoint token");
      assert(await evaluate("([...document.querySelectorAll('[aria-label=\\\"Matching pages\\\"] button')].some(b=>b.textContent.includes('Copy MCP endpoint URL')))"),"Copy MCP endpoint URL action missing when online");
      await evaluate("(() => {const e=document.querySelector('input[aria-label=\\\"Search pages\\\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'diagnostics');e.dispatchEvent(new Event('input',{bubbles:true}));})()");
      await until("([...document.querySelectorAll('[aria-label=\\\"Matching pages\\\"] button')].some(b=>b.textContent.includes('Settings: Diagnostics')))");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Matching pages\\\"] button')].find(b=>b.textContent.includes('Settings: Diagnostics'))).click()");
      await until("document.querySelector('h1')?.textContent==='Settings' && ([...document.querySelectorAll('[aria-label=\\\"Settings sections\\\"] button')].find(b=>b.textContent.trim()==='Diagnostics')?.getAttribute('aria-pressed')==='true')");

      // Repeated Ctrl+K jump while SettingsPage is already mounted.
      await cdp("Input.dispatchKeyEvent",{type:"keyDown",key:"k",code:"KeyK",modifiers:2,windowsVirtualKeyCode:75});
      await cdp("Input.dispatchKeyEvent",{type:"keyUp",key:"k",code:"KeyK",windowsVirtualKeyCode:75});
      await until("!!document.querySelector('input[aria-label=\\\"Search pages\\\"]')");
      await evaluate("(() => {const e=document.querySelector('input[aria-label=\\\"Search pages\\\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'browser');e.dispatchEvent(new Event('input',{bubbles:true}));})()");
      await until("([...document.querySelectorAll('[aria-label=\\\"Matching pages\\\"] button')].some(b=>b.textContent.includes('Settings: Browser')))");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Matching pages\\\"] button')].find(b=>b.textContent.includes('Settings: Browser'))).click()");
      await until("([...document.querySelectorAll('[aria-label=\\\"Settings sections\\\"] button')].find(b=>b.textContent.trim()==='Browser')?.getAttribute('aria-pressed')==='true')");

      // Jump back to Diagnostics via Ctrl+K and verify collapsed Sidecar logs <details>.
      await cdp("Input.dispatchKeyEvent",{type:"keyDown",key:"k",code:"KeyK",modifiers:2,windowsVirtualKeyCode:75});
      await cdp("Input.dispatchKeyEvent",{type:"keyUp",key:"k",code:"KeyK",windowsVirtualKeyCode:75});
      await until("!!document.querySelector('input[aria-label=\\\"Search pages\\\"]')");
      await evaluate("(() => {const e=document.querySelector('input[aria-label=\\\"Search pages\\\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'diagnostics');e.dispatchEvent(new Event('input',{bubbles:true}));})()");
      await until("([...document.querySelectorAll('[aria-label=\\\"Matching pages\\\"] button')].some(b=>b.textContent.includes('Settings: Diagnostics')))");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"Matching pages\\\"] button')].find(b=>b.textContent.includes('Settings: Diagnostics'))).click()");
      await until("!!document.querySelector('details summary')");
      assert.equal(await evaluate("document.querySelector('details').open"),false);
      await evaluate("document.querySelector('details summary').click()");
      await until("document.querySelector('details').open===true && document.querySelector('details').innerText.includes('private fixture log')");
      await cdp("Page.setDownloadBehavior",{behavior:"allow",downloadPath:profile});
      await evaluate("([...document.querySelectorAll('button')].find(b=>b.textContent.includes('Export JSON'))).click()");
      let diagExport;
      for(let i=0;i<50;i++){try{diagExport=JSON.parse(await readFile(join(profile,"mcp-diagnostics.json"),"utf8"));break;}catch{await sleep(100);}}
      assert(diagExport && !("recent_sidecar_logs" in diagExport) && !JSON.stringify(diagExport).includes("private fixture log"),"Diagnostics export must exclude sidecar logs");
      // Leaving Settings and returning via primary nav must land on General (no stale requestedTab).
      await navigate("Dashboard");
      await navigate("Settings");
      await until("([...document.querySelectorAll('[aria-label=\\\"Settings sections\\\"] button')].find(b=>b.textContent.trim()==='General')?.getAttribute('aria-pressed')==='true')");
      // Verify in-app update check, header badge, release page open, and install invocation.
      await evaluate("window.__mockUpdateAvailable=true; window.__openedUrls=[]; window.__installedUpdateTag=null;");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"App updates\\\"] button')].find(b=>b.textContent.includes('Check for updates'))).click()");
      await until("document.body.innerText.includes('v0.3.0 available') && !!document.querySelector('[aria-label=\\\"Update available: v0.3.0\\\"]')");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"App updates\\\"] button')].find(b=>b.textContent.includes('Open release page'))).click()");
      await until("(window.__openedUrls||[]).includes('https://github.com/quangtruong2003/MCP-Local/releases/tag/v0.3.0')");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"App updates\\\"] button')].find(b=>b.textContent.includes('Download & install update'))).click()");
      await until("window.__installedUpdateTag==='v0.3.0'");
      await evaluate("window.__mockUpdateAvailable=false");
      await evaluate("([...document.querySelectorAll('[aria-label=\\\"App updates\\\"] button')].find(b=>b.textContent.includes('Check for updates'))).click()");
      await until("document.body.innerText.includes('You are on the latest version') && !document.querySelector('[aria-label=\\\"Update available: v0.3.0\\\"]')");
      console.log("PASS Ctrl+K repeated settings jumps, requestedTab reset on revisit, secret-free endpoint action, Diagnostics sidecar logs, and App updates flow");
    }
    if(mobile) {
      const point = await evaluate("(() => {const e=[...document.querySelectorAll(\'[aria-label=\\\"Copy path\\\"]\')].find(e=>e.getClientRects().length);if(!e)return null;e.scrollIntoView({block:\'center\'});const r=e.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2};})()");
      assert(point,"Narrow layout copy control");
      await cdp("Input.dispatchTouchEvent",{type:"touchStart",touchPoints:[point]});
      await cdp("Input.dispatchTouchEvent",{type:"touchEnd",touchPoints:[]});
      await sleep(200);
      assert(await evaluate("!document.querySelector(\'[role=dialog]\')"),"Copy touch must not open details");
    }
    console.log("PASS",width+"x"+height,"four pages, system resources, health history, session details, usage, six settings sections, permission profiles, audit history, workspace and activity search, keyboard details, Escape");
  }
  // Wide-screen visual review uses mock data and no live app credentials.
  await cdp("Emulation.setDeviceMetricsOverride",{width:1651,height:928,deviceScaleFactor:1,mobile:false});
  await cdp("Emulation.setTouchEmulationEnabled",{enabled:false});
  await cdp("Emulation.setEmulatedMedia",{features:[{name:"prefers-color-scheme",value:"dark"},{name:"prefers-reduced-motion",value:"reduce"}]});
  await navigate("Dashboard");
  await until("!!document.querySelector('[aria-label=\\\"Request history\\\"]')");
  await evaluate("document.querySelector('main').scrollTop=0");
  await sleep(200);
  // Exercise the user's actual full-access visual state through mock IPC only.
  await click('#dash-unrestricted');
  await until("!!document.querySelector('#dash-unrestricted-confirm-input')");
  await evaluate("(() => {const e=document.querySelector('#dash-unrestricted-confirm-input');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'UNRESTRICTED');e.dispatchEvent(new Event('input',{bubbles:true}));})()");
  await evaluate("([...document.querySelectorAll('[role=alertdialog] button')].find(e=>e.textContent==='Enable full access')).click()");
  await until("document.body.innerText.includes('Full access is ON') && !document.querySelector('[role=alertdialog]')");
  await evaluate("document.querySelector('main').scrollTop=0");
  await sleep(200);
  const wide=await evaluate("({viewport:innerWidth,height:innerHeight,main:document.querySelector('main').getBoundingClientRect().width,analytics:document.querySelector('[aria-label=\\\"Analytics\\\"]').getBoundingClientRect().width,chartBottom:document.querySelector('[aria-label=\\\"Request history\\\"]').getBoundingClientRect().bottom,connectionRight:document.querySelector('[aria-label=\\\"Connection\\\"]').getBoundingClientRect().right})");
  assert(wide.analytics>900&&wide.chartBottom<=wide.height&&wide.connectionRight>=wide.viewport-50,"Wide dashboard must use available width and show chart");
  console.log("PASS wide dashboard",JSON.stringify(wide));
  assert(await evaluate("(()=>{const chart=document.querySelector('[aria-label=\\\"Request history\\\"]');const bottom=chart.getBoundingClientRect().bottom-1;const bars=[...chart.querySelectorAll('button span[style]')];return bars.length>0&&bars.every(b=>Math.abs(b.getBoundingClientRect().bottom-bottom)<2)})()"),"Both chart series must be anchored to the baseline");
  console.log("PASS chart baseline alignment");

  const shot=await cdp("Page.captureScreenshot",{format:"png"});
  await writeFile("target/dashboard-review-1651.png",Buffer.from(shot.data,"base64"));
  await click('[aria-label="Collapse navigation"]');
  await until("document.querySelector('nav[aria-label=\\\"Primary\\\"]').getBoundingClientRect().width<=65");
  await click('[aria-label="Expand navigation"]');
  await until("document.querySelector('nav[aria-label=\\\"Primary\\\"]').getBoundingClientRect().width>=190");
  console.log("PASS desktop navigation collapse/expand");
  for(const page of ["Workspaces","Activity","Settings"]){
    await navigate(page);await noOverflow("Wide "+page);
    await evaluate("document.querySelector('main').scrollTop=0");await sleep(150);
    const rendered=await cdp("Page.captureScreenshot",{format:"png"});
    await writeFile("target/desktop-review-"+page.toLowerCase()+".png",Buffer.from(rendered.data,"base64"));
  }
  await navigate("Dashboard");await until("!!document.querySelector('[aria-label=\\\"Request history\\\"]')");

  await cdp("Emulation.setDeviceMetricsOverride",{width:980,height:720,deviceScaleFactor:1,mobile:false});
  await evaluate("document.querySelector('main').scrollTop=0");
  await sleep(150);
  const compact=await evaluate("({chartBottom:document.querySelector('[aria-label=\\\"Request history\\\"]').getBoundingClientRect().bottom,height:innerHeight,scrollTop:document.querySelector('main').scrollTop})");
  assert(compact.chartBottom<=compact.height&&compact.scrollTop===0,"980×720 full access chart must be above fold: "+JSON.stringify(compact));
  console.log("PASS compact full-access overview",JSON.stringify(compact));
  const smallShot=await cdp("Page.captureScreenshot",{format:"png"});
  await writeFile("target/dashboard-review-980.png",Buffer.from(smallShot.data,"base64"));
  for(const width of [899,900,1279,1280,1439,1440,1920]){
    await cdp("Emulation.setDeviceMetricsOverride",{width,height:900,deviceScaleFactor:1,mobile:false});
    await sleep(180);
    await noOverflow("Resize boundary "+width);
    assert(await evaluate("(()=>{const nav=document.querySelector('nav[aria-label=\\\"Primary\\\"]');const buttons=[...nav.querySelectorAll('ul button')];return buttons.length===4&&buttons.every(b=>{const r=b.getBoundingClientRect();return r.left>=0&&r.right<=innerWidth&&r.bottom<=innerHeight&&r.width>=30})})()"),"Navigation clipping at "+width);
  }
  console.log("PASS seven responsive navigation thresholds");
  await cdp("Emulation.setDeviceMetricsOverride",{width:1651,height:928,deviceScaleFactor:1,mobile:false});
  await cdp("Emulation.setEmulatedMedia",{features:[{name:"prefers-color-scheme",value:"light"},{name:"prefers-reduced-motion",value:"reduce"}]});
  await until("!document.documentElement.classList.contains('dark')");
  await noOverflow("Light desktop dashboard");
  await evaluate("document.querySelector('main').scrollTop=0");await sleep(150);
  const light=await cdp("Page.captureScreenshot",{format:"png"});
  await writeFile("target/desktop-review-light.png",Buffer.from(light.data,"base64"));
  console.log("PASS light desktop dashboard");


  await cdp("Emulation.setEmulatedMedia",{features:[{name:"prefers-color-scheme",value:"dark"},{name:"prefers-reduced-motion",value:"reduce"}]});
  await until("document.documentElement.classList.contains('dark')");
  assert(await evaluate("parseFloat(getComputedStyle(document.querySelector('.page-enter')).animationDuration)<0.001"));
  assert.deepEqual(errors,[],"Browser runtime errors");
  console.log("PASS system dark mode, reduced motion, no uncaught browser errors");
} finally {
  socket?.close();
  // Only the disposable test browser spawned above is stopped; never the MCP app.
  browser?.kill();
  server.close();
  await rm(profile,{recursive:true,force:true,maxRetries:5,retryDelay:200}).catch(()=>{});
}
