// Isolated browser verification of the production HTML, not a ChatGPT-host test.
import {spawn} from "node:child_process";
import {createServer} from "node:http";
import {readFile,mkdtemp,rm} from "node:fs/promises";
import {tmpdir} from "node:os";
import {join} from "node:path";
import assert from "node:assert/strict";
const html=await readFile("src-tauri/src/screenshot_viewer.html","utf8");
const rust=await readFile("src-tauri/src/server.rs","utf8");
const probe=rust.match(/const UI_PROBE_HTML: &str = r#"([\s\S]*?)"#;/)?.[1];
assert(probe,"production diagnostic HTML missing");
const png="iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a9p0AAAAASUVORK5CYII=";
const result={content:[{type:"image",mimeType:"image/png",data:png}]};
const server=createServer((req,res)=>{
  const url=new URL(req.url,"http://localhost");
  res.setHeader("Content-Type","text/html; charset=utf-8");
  res.setHeader("Cache-Control","no-store");
  if(url.pathname==="/viewer"){
    res.setHeader("Content-Security-Policy","default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:");
    res.end(url.searchParams.get("mode")==="probe"?probe:url.searchParams.get("mode")==="legacy-initial"?html.replace("<script>","<script>window.openai={toolResponseMetadata:{mcp_tool_result:"+JSON.stringify(result)+"}};</script><script>"):html);
    return;
  }
  res.end('<!doctype html><meta charset="utf-8"><iframe id="view" style="width:360px;height:400px;border:0" src="/viewer?mode='+url.searchParams.get("mode")+'"></iframe><script>window.messages=[];window.result='+JSON.stringify(result)+';window.openLinkMode="ok";window.heldOpenLinks=[];window.addEventListener("message",e=>{if(e.source!==document.querySelector("iframe").contentWindow)return;messages.push(e.data);if(e.data.method==="ui/initialize"){e.source.postMessage({jsonrpc:"2.0",id:1,result:{protocolVersion:"2026-01-26"}},"*");}else if(e.data.method==="ui/open-link"){if(window.openLinkMode==="hold"){window.heldOpenLinks.push({id:e.data.id,url:e.data.params?.url,source:e.source});}else if(window.openLinkMode==="rpc-error"){e.source.postMessage({jsonrpc:"2.0",id:e.data.id,error:{code:-32000,message:"Host denied link"}},"*");}else if(window.openLinkMode==="is-error"){e.source.postMessage({jsonrpc:"2.0",id:e.data.id,result:{isError:true,content:[{type:"text",text:"Link blocked by host policy"}]}},"*");}else{e.source.postMessage({jsonrpc:"2.0",id:e.data.id,result:{}},"*");}}});</script>');
});
await new Promise(r=>server.listen(0,"127.0.0.1",r));
const profile=await mkdtemp(join(tmpdir(),"mcp-viewer-"));
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
let browser,socket;
try{
  browser=spawn(process.env.EDGE_PATH||"C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",["--headless=new","--disable-gpu","--no-first-run","--no-default-browser-check","--disable-background-networking","--remote-debugging-port=0","--user-data-dir="+profile,"about:blank"],{stdio:"ignore"});
  let port;
  for(let i=0;i<100;i++){try{port=(await readFile(join(profile,"DevToolsActivePort"),"utf8")).split(/\r?\n/)[0];break;}catch{await sleep(100);}}
  assert(port,"Edge did not start");
  const pages=await (await fetch("http://127.0.0.1:"+port+"/json/list")).json();
  socket=new WebSocket(pages.find(p=>p.type==="page").webSocketDebuggerUrl);
  await new Promise((r,j)=>{socket.addEventListener("open",r,{once:true});socket.addEventListener("error",j,{once:true});});
  let id=0;const pending=new Map(),errors=[];
  socket.addEventListener("message",e=>{const m=JSON.parse(e.data);if(m.id){const p=pending.get(m.id);if(p){pending.delete(m.id);m.error?p.reject(Error(m.error.message)):p.resolve(m.result);}}else if(m.method==="Runtime.exceptionThrown")errors.push(m.params.exceptionDetails.text);});
  const cdp=(method,params={})=>new Promise((resolve,reject)=>{const n=++id;pending.set(n,{resolve,reject});socket.send(JSON.stringify({id:n,method,params}));});
  async function evaluate(expression){const r=await cdp("Runtime.evaluate",{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value;}
  async function until(expression){for(let i=0;i<100;i++){if(await evaluate(expression))return;await sleep(60);}throw Error("Timed out: "+expression);}
  const doc="document.querySelector('iframe').contentDocument";
  const win="document.querySelector('iframe').contentWindow";
  async function open(mode){await cdp("Page.navigate",{url:"http://127.0.0.1:"+server.address().port+"/?mode="+mode});await until("window.messages?.some(m=>m.method==='ui/notifications/initialized')");}
  async function send(value){await evaluate(win+".postMessage("+JSON.stringify({jsonrpc:"2.0",method:"ui/notifications/tool-result",params:value})+",'*')");}
  async function visible(){await until(doc+"?.querySelector('#viewer')?.hidden===false && "+doc+".querySelector('#screenshot').naturalWidth===1");}
  await cdp("Runtime.enable");await cdp("Page.enable");
  await open("probe");
  await until(doc+".querySelector(\"#bridge\").textContent===\"MCP Apps bridge connected\"");
  assert.equal(await evaluate(doc+".querySelector(\"h2\").textContent"),"UI probe loaded");
  assert.equal(await evaluate(doc+".querySelectorAll(\"img,script[src]\").length"),0);
  console.log("PASS minimal probe HTML and initialization handshake");
  await open("standard");
  await send({content:[{type:"text",text:"Metadata only"}]});
  await send({content:[{type:"image",mimeType:"image/svg+xml",data:png}]});
  await until(doc+".querySelector('#status').textContent.includes('invalid')");
  await send(result);await visible();
  await evaluate(doc+".querySelector('#actual').click()");
  assert.equal(await evaluate(doc+".querySelector('#viewport').dataset.mode"),"actual");
  await evaluate(doc+".querySelector('#fit').click()");
  assert.equal(await evaluate(doc+".querySelector('#viewport').dataset.mode"),"fit");
  await until("messages.some(m=>m.method==='ui/notifications/size-changed'&&m.params.height>0)");
  console.log("PASS standard result, invalid MIME recovery, PNG decode, zoom controls, resize");
  await open("legacy-initial");await visible();console.log("PASS preloaded legacy envelope");
  await open("legacy-event");
  await evaluate(win+".dispatchEvent(new ("+win+".CustomEvent)('openai:set_globals',{detail:{globals:{toolResponseMetadata:{call_tool_result:result}}}}))");
  await visible();console.log("PASS legacy globals event");
  await open("legacy-poll");
  await evaluate(win+".openai={toolResponseMetadata:{mcp_tool_result:result}}");
  await visible();console.log("PASS late legacy globals");
  await open("teardown");
  await evaluate(win+".postMessage({jsonrpc:'2.0',id:42,method:'ui/resource-teardown'},'*')");
  await until("messages.some(m=>m.id===42)");
  await send(result);await sleep(200);
  assert.equal(await evaluate(doc+".querySelector('#viewer').hidden"),true);
  console.log("PASS teardown ignores late result");

  // Wrapped { result } and { toolResult } payloads in ui/notifications/tool-result.
  await open("wrapped-result");
  await send({result});
  await visible();
  console.log("PASS wrapped { result } payload renders screenshot");

  await open("wrapped-tool-result");
  await send({toolResult:{content:[{type:"text",text:"Inspect https://example.com/docs, [https://example.com/bracketed], {https://example.com/braced}, javascript:alert(1) and file:///C:/secret.txt."},{type:"image",mimeType:"image/png",data:png}]}});
  await visible();
  assert.equal(await evaluate(doc+".querySelector('#links').hidden"),false);
  assert.deepEqual(
    await evaluate("[..."+doc+".querySelectorAll('#links [data-open-url]')].map(b=>b.getAttribute('data-open-url'))"),
    ["https://example.com/docs","https://example.com/bracketed","https://example.com/braced"]
  );
  console.log("PASS wrapped { toolResult } payload and safe link extraction (including bracketed/braced URLs)");

  // Valid [data-open-url] and <a href> clicks send ui/open-link with id > 1 and succeed.
  await evaluate(doc+".querySelector('#links [data-open-url]').click()");
  await until("messages.some(m=>m.method==='ui/open-link'&&m.id>1&&m.params?.url==='https://example.com/docs')");
  await until(doc+".querySelector('#link-error').hidden===true");
  await evaluate(`(()=>{
    const d=${doc};
    const wrap=d.createElement('div');
    wrap.innerHTML='<a id="safe-a" href="https://chatgpt.com/gpts">GPT</a><a id="js-a" href="javascript:alert(1)">JS</a><a id="file-a" href="file:///C:/secret.txt">File</a><a id="empty-a" href="">Empty</a>';
    d.body.appendChild(wrap);
  })()`);
  await evaluate(doc+".querySelector('#safe-a').click()");
  await until("messages.some(m=>m.method==='ui/open-link'&&m.id>2&&m.params?.url==='https://chatgpt.com/gpts')");
  await until(doc+".querySelector('#link-error').hidden===true");
  await evaluate(doc+".querySelector('#safe-a').dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true,button:0,ctrlKey:true}))");
  await until("messages.filter(m=>m.method==='ui/open-link'&&m.params?.url==='https://chatgpt.com/gpts').length>=2");
  console.log("PASS widget [data-open-url], <a href>, and Ctrl+Click via ui/open-link");

  // Post-render errors: blocked schemes, host JSON-RPC error, and result.isError === true.
  await evaluate(doc+".querySelector('#js-a').click()");
  await until(doc+".querySelector('#link-error').hidden===false && "+doc+".querySelector('#link-error').textContent.includes('Blocked')");
  await evaluate(doc+".querySelector('#safe-a').click()");
  await until(doc+".querySelector('#link-error').hidden===true");
  await evaluate(doc+".querySelector('#file-a').click()");
  await until(doc+".querySelector('#link-error').hidden===false && "+doc+".querySelector('#link-error').textContent.includes('file:')");
  await evaluate(win+".__noReloadMarker=1");
  await evaluate(doc+".querySelector('#empty-a').click()");
  await until(doc+".querySelector('#link-error').hidden===false && "+doc+".querySelector('#link-error').textContent.includes('empty URL')");
  assert.equal(await evaluate(win+".__noReloadMarker"),1,"Empty href must not reload iframe");

  await evaluate("window.openLinkMode='rpc-error'");
  await evaluate(doc+".querySelector('#safe-a').click()");
  await until(doc+".querySelector('#link-error').hidden===false && "+doc+".querySelector('#link-error').textContent.includes('Host denied link')");

  await evaluate("window.openLinkMode='is-error'");
  await evaluate(doc+".querySelector('#safe-a').click()");
  await until(doc+".querySelector('#link-error').hidden===false && "+doc+".querySelector('#link-error').textContent.includes('Link blocked by host policy')");
  console.log("PASS post-render #link-error on blocked schemes, RPC error, and isError");

  // Host-initiated request with matching numeric id does not collide with pending ui/open-link.
  await open("id-collision");
  await send({content:[{type:"text",text:"Check https://example.com/pending"},{type:"image",mimeType:"image/png",data:png}]});
  await visible();
  await evaluate("window.openLinkMode='hold'");
  await evaluate(doc+".querySelector('#links [data-open-url]').click()");
  await until("window.heldOpenLinks.length===1");
  const heldId=await evaluate("window.heldOpenLinks[0].id");
  assert(heldId>1,"ui/open-link id must be > 1");
  await evaluate(win+".postMessage({jsonrpc:'2.0',id:"+heldId+",method:'ui/host-ping',params:{}},'*')");
  await sleep(120);
  assert.equal(await evaluate(doc+".querySelector('#link-error').hidden"),true);
  await evaluate("window.heldOpenLinks[0].source.postMessage({jsonrpc:'2.0',id:"+heldId+",result:{}},'*')");
  await sleep(80);
  assert.equal(await evaluate(doc+".querySelector('#link-error').hidden"),true);
  await evaluate("window.openLinkMode='hold'; window.heldOpenLinks=[]");
  await evaluate(doc+".querySelector('#links [data-open-url]').click()");
  await until("window.heldOpenLinks.length===1");
  const teardownId=await evaluate("window.heldOpenLinks[0].id");
  await evaluate(win+".postMessage({jsonrpc:'2.0',id:"+teardownId+",method:'ui/resource-teardown'},'*')");
  await until("messages.filter(m=>m.id==="+teardownId+"&&!m.method).length===1");
  console.log("PASS host-initiated request matching numeric id does not collide with pending ui/open-link");

  // window.openai.openExternal fallback (async rejection, sync throw, and clean recovery).
  await open("openai-bridge");
  await send(result);
  await visible();
  await evaluate(`(()=>{
    const d=${doc};
    const w=${win};
    const a=d.createElement('a');a.id='bridge-a';a.href='https://example.com/bridge';a.textContent='Bridge';
    d.body.appendChild(a);
    w.openai={openExternal:()=>Promise.reject(new Error('Async bridge failure'))};
  })()`);
  await evaluate(doc+".querySelector('#bridge-a').click()");
  await until(doc+".querySelector('#link-error').hidden===false && "+doc+".querySelector('#link-error').textContent.includes('Async bridge failure')");
  await evaluate(win+".openai={openExternal:()=>{throw new Error('Sync bridge throw');}}");
  await evaluate(doc+".querySelector('#bridge-a').click()");
  await until(doc+".querySelector('#link-error').hidden===false && "+doc+".querySelector('#link-error').textContent.includes('Sync bridge throw')");
  await evaluate(win+".openai={openExternal:(arg)=>{window.__lastBridgeHref=arg.href;return Promise.resolve();}}");
  await evaluate(doc+".querySelector('#bridge-a').click()");
  await until(doc+".querySelector('#link-error').hidden===true");
  assert.equal(await evaluate("window.__lastBridgeHref"),"https://example.com/bridge");
  console.log("PASS window.openai.openExternal sync throw, async rejection, and recovery");

  assert.deepEqual(errors,[]);
}finally{socket?.close();browser?.kill();server.close();await sleep(300);await rm(profile,{recursive:true,force:true,maxRetries:8,retryDelay:250});}
