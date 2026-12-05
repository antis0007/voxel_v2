import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { spawn } from 'node:child_process';
import { once } from 'node:events';

const directory=fs.mkdtempSync(path.join(tmpdir(),'axiom-workflow-state-'));
const tools=path.join(directory,'tools','axiom-dev');
fs.mkdirSync(tools,{recursive:true});
for(const name of fs.readdirSync(fileURLToPath(new URL('.',import.meta.url))))
  if(name.endsWith('.mjs'))fs.copyFileSync(new URL(name,import.meta.url),path.join(tools,name));
const probe='tools/axiom-dev/probe.json';
fs.writeFileSync(path.join(directory,probe),'{"stage":0}\n');
const load=name=>import(pathToFileURL(path.join(tools,name)).href);
const {workflowCommand:command,workflowStatus:status,startWorkflowScheduler}=await load('workflow.mjs');
const {mutateWorkflows}=await load('workflow-store.mjs');
const {acquireAgentLane,releaseAgentLane}=await load('agent-lane.mjs');
const {read}=await load('workspace.mjs');
const {verifyCandidate}=await load('agent-evidence.mjs');
const {publishBundle}=await load('agent-bundles.mjs');
const {maxTaskLength}=await load('agent-contract.mjs');
const {randomUUID}=await import('node:crypto');
after(()=>fs.rmSync(directory,{recursive:true,force:true}));
const create=(extra={})=>command({action:'create',objective:'Review the disposable workflow probe',paths:[probe],
  steps:[{title:'Advance probe',task:'Set stage to 1.',acceptance:'Stage equals 1.',mode:'refine',paths:[probe]}],...extra});
const act=(mission,action,extra={})=>{const m=status(mission.id);return command({id:m.id,revision:m.revision,action,...extra});};
const edit=(mission,change)=>mutateWorkflows(rows=>change(rows.find(m=>m.id===mission.id)));

test('551-character user outcome submits intact; empty and oversized input have distinct errors',()=>{
  const objective="Develop Axiom's mapping with original code, art, names and balance. Prefer the existing mechanism and preserve save compatibility. Use owner inventory and keyword matches as investigation leads. Follow project authorization for tests, builds and live world changes. Use factory checks for relevant machine behavior. Report the inspected source snapshot, check results, executable identity and observed player outcome as distinct evidence. Change ledger status only when authorized, using its current revision and evidence that supports the new status.";
  assert.equal(objective.length,551);assert.equal(create({objective}).objective,objective);
  assert.equal(create({objective:'  '+objective+'  '}).objective,objective);
  assert.throws(()=>create({objective:'   '}),/is empty/);
  assert.equal(create({objective:'a'.repeat(maxTaskLength)}).objective.length,maxTaskLength);
  assert.throws(()=>create({objective:'a'.repeat(maxTaskLength+1)}),new RegExp((maxTaskLength+1)+'.*'+maxTaskLength));
});

test('pause from another process persists a request without losing ownership',()=>{
  const m=create(),lease=acquireAgentLane('remote mission');
  try {
    edit(m,row=>{row.phase='Running';row.lease=lease;});
    const paused=act(m,'pause');
    assert.equal(paused.stopping,'Paused');assert.equal(paused.lease,lease);
    assert.equal(paused.phase,'Running','owner still must acknowledge cancellation');
    assert.throws(()=>command({action:'cancel',id:m.id,revision:m.revision}),/changed/);
  }finally{releaseAgentLane(lease);}
});

test('recovery refuses live workers and unrelated missions, then preserves interrupted work',()=>{
  const m=create(),lease=acquireAgentLane('owned mission');
  try {
    edit(m,row=>{row.phase='Running';row.lease=lease;});
    assert.throws(()=>act(m,'recover'),/still alive/);
    edit(m,row=>{row.lease='another-owner';});
    assert.throws(()=>act(m,'recover'),/different mission/);
    edit(m,row=>{row.lease=lease;});
  }finally{releaseAgentLane(lease);}
  assert.equal(status(m.id).phase,'Interrupted');
  assert.equal(act(m,'recover').phase,'Paused');
  assert.throws(()=>act(m,'recover'),/Only an interrupted/);
});

test('acceptance and plan cannot be replaced after execution begins',()=>{
  const m=create();edit(m,row=>{row.steps[0].attempts=1;row.phase='Paused';});
  assert.throws(()=>act(m,'update',{steps:[{...m.steps[0],acceptance:'Weakened acceptance'}]}),/frozen/);
  act(m,'retry',{note:'Refresh evidence',task:'Clarify the implementation task'});
  assert.equal(status(m.id).steps[0].acceptance,'Stage equals 1.');
});

test('Windows history replacement survives a transient reader without losing changes', {skip:process.platform!=='win32'}, async()=>{
  const m=create();
  const ledger=path.join(directory,'target','axiom-dev','workflows.json').replaceAll("'","''");
  const child=spawn('powershell.exe',['-NoProfile','-Command',
    "$f=[System.IO.File]::Open('"+ledger+"','Open','Read','ReadWrite'); Write-Output READY; Start-Sleep -Milliseconds 500; $f.Dispose()"],
    {windowsHide:true,stdio:['ignore','pipe','pipe']});
  const exit=once(child,'exit');
  try {
    await new Promise((resolve,reject)=>{child.stdout.once('data',resolve);child.once('error',reject);child.once('exit',()=>reject(new Error('Reader exited before acquiring the file')));});
    const changed=act(m,'cancel');assert.equal(changed.phase,'Cancelled');
    assert.equal(status(m.id).phase,'Cancelled');
  }finally{await exit;}
});

function candidate(mission) {
  const doc=read(probe);
  const sources=[{id:'S1',path:probe,label:'probe',text:doc.text,anchor:{version:doc.version,start:0}}];
  const proposal={summary:'Advance stage',checks:[],edits:[{source:'S1',before:doc.text,after:'{"stage":1}\n',reason:'Requested outcome'}]};
  const candidate={id:randomUUID(),phase:'Ready',autoSources:sources,proposal,evidence:verifyCandidate(proposal,sources,{protectTests:true})};
  edit(mission,m=>{m.phase='Review';m.steps[0].status='Candidate';m.steps[0].pins=[{path:probe,version:doc.version}];m.steps[0].candidate=candidate;});
  return {doc,candidate};
}

test('stale source blocks approval and preserves the concurrent edit',()=>{
  fs.writeFileSync(path.join(directory,probe),'{"stage":0}\n');
  const m=create(),original=candidate(m);
  fs.writeFileSync(path.join(directory,probe),'{"stage":8}\n');
  assert.throws(()=>act(m,'approve',{note:'Stale candidate'}),/Context changed/);
  assert.equal(read(probe).text,'{"stage":8}\n');
  fs.writeFileSync(path.join(directory,probe),original.doc.text);
  assert.equal(act(m,'approve',{note:'Inspected exact probe changes'}).phase,'Complete');
  assert.equal(read(probe).text,'{"stage":1}\n');
});

test('restart after publication reconciles the saved bundle without publishing twice',async()=>{
  fs.writeFileSync(path.join(directory,probe),'{"stage":0}\n');
  const m=create(),{doc,candidate:result}=candidate(m);
  const bundle=publishBundle([{path:probe,version:doc.version,text:'{"stage":1}\n'}],result.id);
  edit(m,row=>{row.phase='Running';row.lease='dead-owner';row.steps[0].status='Publishing';});
  act(m,'recover');act(m,'resume');startWorkflowScheduler();
  const end=Date.now()+7000;let current;
  do{await new Promise(resolve=>setTimeout(resolve,100));current=status(m.id);}while(current.phase!=='Complete'&&Date.now()<end);
  assert.equal(current.phase,'Complete',current.error);
  assert.equal(current.steps[0].bundleId,bundle.id);
  const all=fs.readdirSync(path.join(directory,'target','axiom-dev','candidate-bundles'))
    .filter(name=>name.endsWith('.json')).map(name=>JSON.parse(fs.readFileSync(path.join(directory,'target','axiom-dev','candidate-bundles',name))));
  assert.equal(all.filter(row=>row.runId===result.id).length,1);
  const archived=act(m,'archive');assert(fs.existsSync(archived.path));
});
