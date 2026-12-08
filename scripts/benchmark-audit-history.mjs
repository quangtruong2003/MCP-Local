// Synthetic in-memory benchmark; never opens the application's audit database.
import { DatabaseSync } from "node:sqlite";
import { performance } from "node:perf_hooks";
import assert from "node:assert/strict";
const db=new DatabaseSync(":memory:");
db.exec("CREATE TABLE audit_events(id INTEGER PRIMARY KEY,decision TEXT,op TEXT,path TEXT); CREATE INDEX audit_decision_id ON audit_events(decision,id);");
const insert=db.prepare("INSERT INTO audit_events VALUES(?,?,?,?)");
db.exec("BEGIN");
for(let i=1;i<=200000;i++)insert.run(i,i%4===0?"deny":"allow","read_file","src/file-"+i+".rs");
db.exec("COMMIT");
function median(fn){const samples=[];for(let i=0;i<15;i++){const start=performance.now();fn();samples.push(performance.now()-start);}return +samples.sort((a,b)=>a-b)[7].toFixed(3);}
for(const decision of [null,"deny"]){
  const filter=decision?" AND decision=?":"";
  const base=decision?[200000,decision]:[200000];
  const pageOffset=decision?40000:180000;
  const offset=db.prepare("SELECT * FROM audit_events WHERE id<=?"+filter+" ORDER BY id DESC LIMIT 50 OFFSET ?");
  const seek=db.prepare("SELECT * FROM audit_events WHERE id<=?"+filter+" ORDER BY id DESC LIMIT 50");
  const cursor=db.prepare("SELECT id FROM audit_events WHERE id<=?"+filter+" ORDER BY id DESC LIMIT 1 OFFSET ?").get(...base,pageOffset-1).id;
  const a=()=>offset.all(...base,pageOffset),b=()=>seek.all(...(decision?[Math.min(200000,cursor-1),decision]:[Math.min(200000,cursor-1)]));
  assert.deepEqual(a(),b());
  console.log(JSON.stringify({decision:decision??"all",rows:200000,offset:pageOffset,offset_ms:median(a),keyset_ms:median(b),same_results:true}));
}
db.close();
