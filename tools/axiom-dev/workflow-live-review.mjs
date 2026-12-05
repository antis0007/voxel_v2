// Explicit opt-in, real-provider end-to-end review. Operates in a disposable copy.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';

const provider = process.env.AXIOM_WORKFLOW_LIVE_PROVIDER;
if (!provider || !path.isAbsolute(provider) || !fs.existsSync(provider)) throw new Error('Set AXIOM_WORKFLOW_LIVE_PROVIDER to the real provider executable to authorize this live review.');
const source = fileURLToPath(new URL('.', import.meta.url));
const root = fileURLToPath(new URL('../../', import.meta.url));
const directory = fs.mkdtempSync(path.join(root, 'target', 'workflow-live-'));
const tools = path.join(directory, 'tools', 'axiom-dev');
fs.mkdirSync(tools, {recursive:true});
for (const name of fs.readdirSync(source)) if (name.endsWith('.mjs')) fs.copyFileSync(path.join(source,name),path.join(tools,name));
const probe = 'tools/axiom-dev/workflow-probe.json';
fs.writeFileSync(path.join(directory,probe),'{"stage":0,"label":"live workflow probe"}\n');
const children = new Set(), evidence = [];
const record = (name, data={}) => {const row={at:new Date().toISOString(),name,...data};evidence.push(row);console.log(JSON.stringify(row));fs.writeFileSync(path.join(directory,'review.json'),JSON.stringify(evidence,null,2));};
const delay = ms => new Promise(resolve=>setTimeout(resolve,ms));

async function start() {
  const child = spawn(process.execPath,[path.join(tools,'server.mjs')],{cwd:directory,windowsHide:true,
    env:{...process.env,AXIOM_CODEX_PATH:provider},stdio:['ignore','pipe','pipe']});
  children.add(child);
  let errors=''; child.stderr.on('data',chunk=>{errors+=chunk;});
  const sessionFile=path.join(directory,'target','axiom-dev','engine-session-'+child.pid+'.json');
  for(let n=0;n<100&&!fs.existsSync(sessionFile);n++) {if(child.exitCode!==null)throw new Error(errors);await delay(100);}
  const session=JSON.parse(fs.readFileSync(sessionFile,'utf8'));
  const api=async(route,body,expected=200)=>{
    const response=await fetch(session.origin+route,{method:body?'POST':'GET',headers:{'x-axiom-session':session.token,'content-type':'application/json'},body:body?JSON.stringify(body):undefined,signal:AbortSignal.timeout(20000)});
    const data=await response.json(); assert.equal(response.status,expected,JSON.stringify(data)); return data;
  };
  return {child,session,api,get:id=>api('/api/workflows?id='+id),errors:()=>errors};
}
async function command(server,id,action,extra={},status=200){const m=await server.get(id);return server.api('/api/workflows',{id,revision:m.revision,action,...extra},status);}
async function until(server,id,predicate,label,timeout=180000) {
  const deadline=Date.now()+timeout;let m;
  while(Date.now()<deadline){m=await server.get(id);if(predicate(m))return m;if(m.phase==='Blocked')throw new Error(label+': '+m.error);await delay(200);}
  throw new Error(label+' timed out: '+JSON.stringify(m));
}
async function kill(server){
  if(server.child.exitCode!==null)return;
  const closed=once(server.child,'exit');
  if(process.platform==='win32')execFileSync('taskkill.exe',['/PID',String(server.child.pid),'/T','/F'],{windowsHide:true,stdio:'ignore'});
  else server.child.kill('SIGKILL');
  await closed;children.delete(server.child);
}
const step = (before,after)=>({title:'Advance probe to '+after,mode:'refine',paths:[probe],task:'In '+probe+', change only stage from '+before+' to '+after+'. Preserve the label. Return one exact replacement edit. No other changes.',acceptance:'JSON stage equals '+after+' and label is unchanged.'});
const settings={provider:'codex',model:'',publication:'automatic',checks:'syntax',maxAttempts:12,maxMinutes:15};
let a,b;
try {
 a=await start();b=await start(); record('isolated servers started',{directory,pids:[a.child.pid,b.child.pid]});
 const mission=await a.api('/api/workflows',{action:'create',objective:'Disposable two-step workflow lifecycle review',paths:[probe],settings,steps:[step(0,1),step(1,2)]});
 await command(a,mission.id,'resume');
 await until(a,mission.id,m=>m.steps[0].status==='Generating','initial generation');
 let lane=(await a.api('/api/workflows')).lane;
 const owner=lane.pid===a.child.pid?a:b, other=owner===a?b:a;
 await command(other,mission.id,'pause');
 const paused=await until(other,mission.id,m=>m.phase==='Paused','cross-server pause',10000);
 assert.equal(JSON.parse(fs.readFileSync(path.join(directory,probe))).stage,0);
 assert.equal((await other.api('/api/workflows')).lane,undefined);
 record('cross-server pause passed',{mission:mission.id,revision:paused.revision,owner:owner.child.pid,requester:other.child.pid});
 await command(other,mission.id,'resume');
 await until(other,mission.id,m=>m.steps[0].status==='Generating'&&m.attempts>paused.attempts,'resumed generation');
 lane=(await other.api('/api/workflows')).lane;
 const crashing=lane.pid===a.child.pid?a:b, survivor=crashing===a?b:a;
 await kill(crashing);
 const interrupted=await until(survivor,mission.id,m=>m.phase==='Interrupted','interrupted state',10000);
 record('forced restart detected',{phase:interrupted.phase,mission:mission.id});
 await command(survivor,mission.id,'recover');
 assert.equal((await survivor.get(mission.id)).phase,'Paused');
 await command(survivor,mission.id,'resume');
 const complete=await until(survivor,mission.id,m=>m.phase==='Complete','recovered automatic execution');
 assert.equal(JSON.parse(fs.readFileSync(path.join(directory,probe))).stage,2);
 assert(complete.steps.every(s=>s.status==='Saved'));
 assert.equal(complete.steps[0].candidate.evidence.files[0].after,complete.steps[1].candidate.evidence.files[0].before);
 const bundles=fs.readdirSync(path.join(directory,'target','axiom-dev','candidate-bundles')).filter(n=>n.endsWith('.json'));
 assert.equal(bundles.length,2);
 record('resume and automatic publication passed',{mission:mission.id,bundles:complete.steps.map(s=>s.bundleId),attempts:complete.attempts});
 const review=await survivor.api('/api/workflows',{action:'create',objective:'Review persistence and missing-check gate',paths:[probe],settings:{...settings,checks:'registered'},steps:[step(2,3)]});
 await command(survivor,review.id,'resume');
 const ready=await until(survivor,review.id,m=>m.phase==='Review','missing check review');
 assert.equal(ready.steps[0].checkUnavailable,true);
 assert.equal(JSON.parse(fs.readFileSync(path.join(directory,probe))).stage,2);
 record('unavailable behavioral check stops publication',{mission:review.id});
 await kill(survivor);const restarted=await start();
 assert.equal((await restarted.get(review.id)).steps[0].candidate.id,ready.steps[0].candidate.id);
 const original=fs.readFileSync(path.join(directory,probe),'utf8');
 fs.writeFileSync(path.join(directory,probe),original.replace('live workflow probe','concurrent edit'));
 const rejected=await command(restarted,review.id,'approve',{note:'Stale source should be rejected'},400);
 assert.match(rejected.error,/Context changed/);
 assert.match(fs.readFileSync(path.join(directory,probe),'utf8'),/concurrent edit/);
 record('stale approval preserved concurrent edit');
 fs.writeFileSync(path.join(directory,probe),original);
 const accepted=await command(restarted,review.id,'approve',{note:'Reviewed exact disposable stage edit; no registered behavioral check exists for this JSON file.'});
 assert.equal(accepted.phase,'Complete');assert.equal(JSON.parse(fs.readFileSync(path.join(directory,probe))).stage,3);
 const stale=await restarted.api('/api/workflows',{id:review.id,revision:1,action:'cancel'},409);
 assert.match(stale.error,/changed/);
 record('saved candidate survived restart and review completed',{mission:review.id,bundle:accepted.steps[0].bundleId});
 await command(restarted,review.id,'archive');
 assert.equal((await restarted.api('/api/workflows')).missions.some(m=>m.id===review.id),false);
 record('archive retained full record');
 await kill(restarted);
 record('PASS',{directory});
} catch(error) {record('FAIL',{error:error.stack});process.exitCode=1;}
finally {for(const child of children)try{await kill({child});}catch{} }
