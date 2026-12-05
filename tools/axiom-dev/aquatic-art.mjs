// Native fish geometry viewer. No game world, external packages or model calls.
import {readFileSync,writeFileSync,mkdirSync} from 'node:fs';
import path from 'node:path';
const folder=path.resolve('target/axiom-dev/aquatic-art');
if(process.argv[2]==='status') {
  console.log(readFileSync(path.join(folder,'receipt.json'),'utf8'));
  process.exit(0);
}
if(process.argv[2]==='status') {
  console.log(readFileSync(path.join(folder,'receipt.json'),'utf8'));
  process.exit(0);
}
const native=path.join(folder,'native');
const index=JSON.parse(readFileSync(path.join(native,'index.json'),'utf8'));
// The exporter only calls fish(). Bed scenery may be refactored concurrently;
// it does not contribute vertices to this rig-only artifact.
const rig=source=>{
  const start=source.indexOf('fn fish('),end=source.indexOf('/// Native geometry',start);
  if(start<0||end<start)throw Error('Fish rig boundaries changed; review the exporter.');
  return source.slice(start,end);
};
if(rig(index.source)!==rig(readFileSync('crates/app/src/mesh/models/aquatic.rs','utf8')) ||
   index.schoolSource!==readFileSync('crates/app/src/mesh/models/aquatic/school.rs','utf8'))
  throw Error('Native export is stale; rebuild before rendering.');
const frames=index.frames.map(f=>({...f,vertices:JSON.parse(readFileSync(path.join(native,f.file),'utf8'))}));
mkdirSync(folder,{recursive:true});
function polygons(vertices) {
  // Export's +X side / +Z forward makes anatomical up -Y. Roll the
  // review camera accordingly; use the same basis for lighting.
  const project=([x,y,z])=>[320+(z*0.92+x*0.39)*420,220+(y+x*0.15)*420,x*0.92-z*0.39];
  const faces=[];
  for(let i=0;i<vertices.length;i+=3) {
    const v=vertices.slice(i,i+3),p=v.map(x=>project(x[0])),n=v[0][1];
    const light=.6+Math.max(0,-n[1]*.8-n[0]*.4)*.5;
    const color=`rgb(${v[0][2].map(c=>Math.round(Math.min(1,c*light)*255)).join(',')})`;
    faces.push({depth:p.reduce((s,x)=>s+x[2],0),p,color});
  }
  return faces.sort((a,b)=>a.depth-b.depth);
}
const featured=frames.find(f=>f.species==='slender'&&f.detailed&&f.frame===8);
const svg=`<svg xmlns="http://www.w3.org/2000/svg" width="640" height="400"><rect width="640" height="400" fill="#0b1b29"/>${polygons(featured.vertices).map(f=>`<polygon points="${f.p.map(p=>p.slice(0,2).join(',')).join(' ')}" fill="${f.color}"/>`).join('')}<g font-family="sans-serif" fill="#d7e7dc"><text x="24" y="32" font-size="20">Faceted schooling fish · native rig</text><text x="24" y="375" font-size="12">46 triangles near / 20 far · CPU preview, not an in-game capture</text></g></svg>`;
writeFileSync(path.join(folder,'fish.svg'),svg);
writeFileSync(path.join(folder,'index.html'),`<!doctype html><meta charset="utf-8"><title>Fish motion review</title><style>body{background:#0b1b29;color:#d7e7dc;font:16px system-ui;margin:24px}canvas{max-width:100%;background:#0b1b29}button,select{font:inherit;margin:8px}</style><h1>Native fish motion review</h1><p>Actual native rig samples; CPU lighting. This does not show live flocking, collisions or game shaders.</p><select id="species"><option>slender</option><option>deep-bodied</option></select><select id="detail"><option value="true">Near</option><option value="false">Far</option></select><button id="pause">Pause</button><br><canvas width="640" height="400"></canvas><script>const frames=${JSON.stringify(frames)},polygons=${polygons.toString()};const canvas=document.querySelector('canvas'),ctx=canvas.getContext('2d');let playing=true,t=0,last=0;document.querySelector('#pause').onclick=()=>playing=!playing;function draw(now){if(playing)t+=(now-last)/1000;last=now;const species=document.querySelector('#species').value,detail=document.querySelector('#detail').value==='true';const frame=frames.find(f=>f.species===species&&f.detailed===detail&&f.frame===Math.floor(t*24)%32);ctx.clearRect(0,0,640,400);for(const f of polygons(frame.vertices)){ctx.beginPath();f.p.forEach((p,i)=>i?ctx.lineTo(p[0],p[1]):ctx.moveTo(p[0],p[1]));ctx.closePath();ctx.fillStyle=f.color;ctx.fill();}requestAnimationFrame(draw);}requestAnimationFrame(draw);</script>`);
writeFileSync(path.join(folder,'receipt.json'),JSON.stringify({generatedAt:new Date().toISOString(),frames:frames.length,triangles:[...new Set(frames.map(f=>f.triangles))],sourceScope:'Exact fish() and schooling source match; bed scenery excluded from rig exports',scope:index.scope},null,2));
console.log(JSON.stringify({folder,frames:frames.length,triangles:[...new Set(frames.map(f=>f.triangles))]}));
