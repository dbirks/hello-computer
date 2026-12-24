// Makes the 60 pictures for valen_suggestion_check.py. Run inside a hello-bench container, with
// tools/xshot.py mounted at /x.py and an empty folder at /out: node suggestion_pictures.mjs
import {execSync} from "node:child_process"; import fs from "node:fs";
const sh=c=>execSync(c,{maxBuffer:1e8}), sleep=ms=>new Promise(r=>setTimeout(r,ms));
const tabs=await (await fetch("http://127.0.0.1:9222/json")).json(); const ws=new WebSocket(tabs.find(t=>t.type==="page").webSocketDebuggerUrl); await new Promise(r=>ws.onopen=r);
let id=0; const wait=new Map(); ws.onmessage=m=>{const d=JSON.parse(m.data); wait.get(d.id)?.(d)};
const ev=async e=>{const i=++id; ws.send(JSON.stringify({id:i,method:"Runtime.evaluate",params:{expression:e,returnByValue:true}})); const d=await new Promise(r=>wait.set(i,r)); return d.result?.result?.value};
const click=(x,y)=>sh(`xdotool mousemove ${x} ${y} sleep 0.02 mousedown 1 sleep 0.03 mouseup 1`);
const unknown=["accounting","accounting team","finance","HR","payroll","Sam","Taylor","the office","landlord","support","Billing","Chris","legal","mom","travel desk"];
const st=await (await fetch("http://localhost:8080/mail/api/state")).json(); const cs=(st.state??st).contacts;
console.log("contacts",cs.length);
const known=[...cs.map(c=>c.name.split(" ")[0]),...cs.map(c=>c.name.split(" ").pop().slice(0,4).toLowerCase())].slice(0,15);
const out=[]; let n=0;
for(const [list,want] of [[known,true],[unknown,false]]) for(let k=0;k<list.length;k++) for(const ctx of ["inbox","message"]){
  await ev(`location.hash="${ctx==="inbox"?"#/inbox":"#/message/m"+(1+k%8)}"`); await sleep(200); await ev("location.reload()"); await sleep(1100);
  click(111,166); await sleep(500); 
  const r=JSON.parse(await ev(`(()=>{const b=document.getElementById("to-input").getBoundingClientRect();return JSON.stringify([b.x+b.width/2,b.y+b.height/2+(outerHeight-innerHeight)])})()`));
  click(Math.round(r[0]),Math.round(r[1])); sh(`xdotool type --delay 8 "${list[k]}"`); await sleep(400);
  const s=JSON.parse(await ev(`JSON.stringify([document.getElementById("to-input").value,!document.getElementById("to-suggestions").hidden])`));
  const f=`s${String(n++).padStart(2,"0")}.png`; sh("python3 /x.py /out/"+f); out.push({f,typed:list[k],ctx,field:s[0],shown:s[1],want});
}
fs.writeFileSync("/out/list.json",JSON.stringify(out,null,1)); console.log(out.length,"pictures; typed ok",out.filter(o=>o.field===o.typed).length,"; shown",out.filter(o=>o.shown).length,"; as expected",out.filter(o=>o.shown===o.want).length); process.exit(0);
