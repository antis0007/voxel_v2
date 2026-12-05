// Disposable native pool: open sun, off-screen roof, submerged blocker, night.
// Uses the same workbench controls as the UI; never opens a player's save.
import { writeFileSync, mkdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { engineRequest, startEngineSession } from './axiom-dev/engine-service.mjs';
import * as game from './axiom-dev/game.mjs';

const output = path.resolve(process.argv[2] ?? 'target/water-occlusion-review');
mkdirSync(output, {recursive:true});
const records = [];
async function request(value) {
  const result = await engineRequest(value);
  if (value.op === 'fill' && result.data.cells !== result.data.now_block) {
    throw Error('Fixture placement did not take effect: ' + JSON.stringify(result.data));
  }
  return result.data;
}
async function fill(min,max,block) { return request({op:'fill',min,max,block}); }
async function capture(name,pose) {
  await request({op:'time',fraction:name==='night'?0.02:0.47});
  await request({op:'camera',...pose});
  await delay(5000);
  const observation = await request({op:'inspect',sections:['world','player','location']});
  const probe = await request({op:'probe',position:pose.position_m.map((v,i)=>Math.floor(v+(i===1?1.6:0)))});
  if (name !== 'surface' && probe.block !== 'Water') throw Error('Underwater fixture lost its water');
  const perf = await request({op:'perf'});
  const frame = await request({op:'capture',name});
  const captureDeadline = Date.now() + 45000;
  while (frame.status !== 'written' && Date.now() < captureDeadline) {
    try {
      const bytes = readFileSync(frame.capture);
      if (bytes.subarray(-12).equals(Buffer.from('0000000049454e44ae426082','hex'))) frame.status = 'written';
    } catch {}
    if (frame.status !== 'written') await delay(500);
  }
  if(frame.status !== 'written') throw Error('Capture incomplete');
  const record={name,observation,probe,perf,frame};
  records.push(record);
  writeFileSync(path.join(output,'review.json'),JSON.stringify({run:game.status().run,records},null,2));
  console.log(JSON.stringify({name,frame,perf}));
}
try {
  startEngineSession({world:'superflat',seed:74,scale:1,view:4});
  const deadline=Date.now()+180000;
  while(!game.status().ready || !game.status().logs.some(item => /renderer stage=Finalize|\[stream-profile\]/.test(item.message))) {
    if(!game.status().running || Date.now()>deadline) throw Error(JSON.stringify(game.status().logs.slice(-5)));
    await delay(1000);
  }
  const worldDeadline = Date.now() + 90000;
  while (true) {
    if (!game.status().running || Date.now() > worldDeadline) {
      throw Error('Disposable review world did not become ready');
    }
    if (Date.now() > deadline) throw Error('Solo world did not finish loading');
    try {
      const state = await request({op:'inspect',sections:['world','player','location']});
      if (state.location.ready && state.world.resident_chunks > 0) break;
    } catch (error) {
      if (!/Open a connected solo world|No game reply yet/.test(error.message)) throw error;
    }
    await delay(2000);
  }
  await request({op:'command',line:'/gamemode spectator'});
  await request({op:'command',line:'/weather clear'});
  const pose={position_m:[5,98,9],yaw:0,pitch:-0.12};
  await request({op:'camera',...pose});
  await delay(10000);
  await fill([-12,95,-12],[12,95,12],'Stone');
  await fill([-12,96,-12],[12,96,12],'Sand');
  await fill([-12,97,-12],[-12,104,12],'Stone');
  await fill([12,97,-12],[12,104,12],'Stone');
  await fill([-11,97,-12],[11,104,-12],'Stone');
  await fill([-11,97,12],[11,104,12],'Stone');
  // Construct the submerged obstacle before filling; do not depend on a
  // generic block edit displacing the separate live water-volume field.
  await fill([4,97,1],[6,101,3],'Stone');
  await fill([-11,97,-11],[3,103,11],'Water');
  await fill([7,97,-11],[11,103,11],'Water');
  await fill([4,97,-11],[6,103,0],'Water');
  await fill([4,97,4],[6,103,11],'Water');
  await fill([4,102,1],[6,103,3],'Water');
  await delay(8000);
  await capture('open',pose);
  // The roof sits above the view, so a screen-space-only shadow would miss it.
  await fill([-12,107,-12],[0,107,12],'Stone');
  await delay(6000);
  await capture('half-roof',pose);
  await capture('shaft-view',{...pose,yaw:-0.7,pitch:0.55});
  await fill([1,107,-12],[12,107,12],'Stone');
  await delay(6000);
  await capture('closed-roof',pose);
  await fill([-12,107,-12],[12,107,12],'Air');
  await delay(6000);
  await capture('submerged-blocker',pose);
  await capture('surface',{position_m:[7,106,10],yaw:-0.35,pitch:-0.75});
  await capture('night',pose);
} finally {
  writeFileSync(path.join(output,'engine-log.json'),JSON.stringify(game.status().logs,null,2));
  if(game.status().running) await game.closeExperiment();
}
