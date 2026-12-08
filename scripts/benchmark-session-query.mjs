// Synthetic, in-memory SQLite benchmark; never reads the application database.
import { DatabaseSync } from "node:sqlite";
import { readFileSync } from "node:fs";
import { performance } from "node:perf_hooks";
import assert from "node:assert/strict";
const source=readFileSync(new URL("../crates/usage/src/monitor.rs",import.meta.url),"utf8");
const optimized=source.match(/const SESSION_SUMMARY_SQL: &str = "([^"]+)";/s)?.[1];
assert(optimized,"Production SQL not found");
const original="SELECT session_id,workspace,min(started_at),max(ts),count(*),count(CASE WHEN outcome NOT IN ('success','incomplete') THEN 1 END),sum(tokens_in),sum(tokens_out) FROM usage_events WHERE session_id IN (SELECT DISTINCT session_id FROM usage_events WHERE session_id IS NOT NULL AND ts BETWEEN ?1 AND ?2) OR session_id IN (SELECT value FROM json_each(?3)) GROUP BY session_id,workspace ORDER BY CASE WHEN session_id IN (SELECT value FROM json_each(?3)) THEN 1 ELSE 0 END DESC,max(ts) DESC,max(id) DESC LIMIT 51";
const db=new DatabaseSync(":memory:");
db.exec("CREATE TABLE usage_events(id INTEGER PRIMARY KEY,ts INTEGER NOT NULL,session_id TEXT,workspace TEXT,started_at INTEGER,outcome TEXT,tokens_in INTEGER,tokens_out INTEGER);CREATE INDEX usage_ts ON usage_events(ts);CREATE INDEX usage_session_id ON usage_events(session_id,id) WHERE session_id IS NOT NULL;");
const base=1800000000;
const insert=db.prepare("INSERT INTO usage_events VALUES(?,?,?,?,?,?,?,?)");
db.exec("BEGIN");
for(let i=0;i<200000;i++){
  const group=Math.floor(i/40),session=i%5===0?null:"session-"+group;
  insert.run(i+1,base+i*8,session,"ws-"+(group%17),base+i*8-2,i%11===0?"blocked":"success",i%100,2*(i%100));
}
db.exec("COMMIT");
const until=base+200000*8, active=JSON.stringify(["session-1","session-100","session-4999"]);
for(const hours of [1,24,168,720]){
  const params=[until-hours*3600,until,active];
  // Numbered SQLite parameters need named bindings in Node's API.
  const prepare=sql=>{const stmt=db.prepare(sql);stmt.setReturnArrays(true);return ()=>stmt.all({"?1":params[0],"?2":params[1],"?3":params[2]});};
  const before=prepare(original),after=prepare(optimized);
  assert.deepEqual(after(),before(),"Session rows differ for "+hours+"h");
  const measure=fn=>{const samples=[];for(let i=0;i<7;i++){const t=performance.now();fn();samples.push(performance.now()-t);}return samples.sort((a,b)=>a-b)[3];};
  const a=measure(before),b=measure(after);
  console.log(JSON.stringify({hours,rows:after().length,before_ms:+a.toFixed(2),after_ms:+b.toFixed(2),speedup:+(a/b).toFixed(2)}));
}
db.close();
