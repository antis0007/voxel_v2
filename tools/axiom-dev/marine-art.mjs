// Headless, dependency-free marine design previews. Never launches the game.
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const folder = path.join(root, "target/axiom-dev/marine-art");
const nativeFolder = path.join(folder, "native");
const nativeIndex = path.join(nativeFolder, "index.json");
const sources = ["crates/app/src/world/adventure/marine.rs", "crates/app/src/world/adventure/marine/rig.rs",
  "docs/design/DEEP_SEA_EXPLORATION.md", "tools/axiom-dev/marine-art.mjs"];
const poses = ["Cruise", "Prepare", "Jet", "Capture", "Recover", "Escape"];
const views = [0.25, 1.05, 1.57];
const esc = text => String(text).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll('"', "&quot;");
const digest = () => createHash("sha256").update(sources.map(file => readFileSync(path.join(root, file))).join("\n"))
  .update(existsSync(nativeIndex) ? readFileSync(nativeIndex) : "").digest("hex");
const rgb = (color, shade = 1) => `rgb(${color.map(c => Math.round(Math.min(1, c * shade) * 255)).join(",")})`;

function profiles() {
  const source = readFileSync(path.join(root, sources[0]), "utf8");
  const rows = [...source.matchAll(/Profile \{ name: "([^"]+)", length: ([\d.]+), health: ([\d.]+), cruise: ([\d.]+), jet: ([\d.]+), windup: ([\d.]+), recovery: ([\d.]+), damage: ([\d.]+), color: \[([^\]]+)\] \}/g)];
  if (rows.length !== 4) throw Error("Native profile layout changed; retain the previous art and update the profile reader.");
  return rows.map((m, index) => ({ kind: 900 + index, name: m[1], length: +m[2], color: m[9].split(",").map(Number) }));
}

function picture(profile, pose, view, native) {
  if (!native?.length || native.length % 3 !== 0) throw Error("Native pose is missing or has incomplete triangles.");
  const angle = views[view], faces = [];
  const camera = ([x,y,z]) => {
    const a = x * Math.cos(angle) - z * Math.sin(angle);
    const b = x * Math.sin(angle) + z * Math.cos(angle);
    return [a,-y+b*0.324,b];
  };
  let zoom=370, centerX=300, centerY=185;
  if(native?.length) {
    const projected=native.map(v=>camera(v[0]));
    const xs=projected.map(p=>p[0]), ys=projected.map(p=>p[1]);
    const loX=Math.min(...xs),hiX=Math.max(...xs),loY=Math.min(...ys),hiY=Math.max(...ys);
    zoom=Math.min(560/Math.max(hiX-loX,0.01),230/Math.max(hiY-loY,0.01));
    centerX=320-(loX+hiX)*0.5*zoom; centerY=195-(loY+hiY)*0.5*zoom;
  }
  const project = p => { const [x,y,z]=camera(p); return [centerX+x*zoom,centerY+y*zoom,z]; };
  if (native) {
    faces.length=0;
    for(let i=0;i<native.length;i+=3) {
      const vertices=native.slice(i,i+3), points=vertices.map(v=>project(v[0]));
      const normal=vertices[0][1];
      const light=Math.max(0,normal[0]*-0.3+normal[1]*0.8+normal[2]*-0.5);
      faces.push({depth:points.reduce((sum,p)=>sum+p[2],0)/3,
        svg:`<polygon points="${points.map(p=>p.slice(0,2).join(",")).join(" ")}" fill="${rgb(vertices[0][2],0.62+light*0.58)}"/>`});
    }
  }
  faces.sort((a,b)=>a.depth-b.depth);
  const cues = {Cruise:"Fin trim / relaxed arms",Prepare:"Mantle inflation / aim commits halfway",Jet:"Mantle contraction / straight burst",Capture:"Feeding clubs extended / single hit",Recover:"Arms retract / mantle vulnerable",Escape:"Mantle-first reverse jet / disengage"};
  return `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="420" viewBox="0 0 640 420"><rect width="640" height="420" fill="#0b1b29"/><path d="M20 335H620" stroke="#2c5367"/>${faces.map(f=>f.svg).join("")}<g font-family="sans-serif" fill="#d7e7dc"><text x="22" y="30" font-size="20">${esc(profile.name)} · ${pose}</text><text x="22" y="54" font-size="12">${profile.length} m tuning envelope · view ${view+1} · normalized silhouette</text><text x="22" y="367" font-size="14">${cues[pose]}</text><text x="22" y="395" font-size="11" fill="#7ca8b9">${native ? "Native rig geometry / CPU lighting" : "Illustrative fallback / native geometry unavailable"} — not gameplay evidence</text></g></svg>`;
}

export function renderMarineArt() {
  const before = digest();
  const roster = profiles();
  const native = existsSync(nativeIndex) ? JSON.parse(readFileSync(nativeIndex,"utf8")) : undefined;
  const currentNative = native?.moduleSource === readFileSync(path.join(root,sources[0]),"utf8")
    && native?.rigSource === readFileSync(path.join(root,sources[1]),"utf8");
  if (!currentNative) {
    // Never replace a reviewed anatomical rig with the rough illustrative
    // prototype while its replacement is compiling. Preserve the last gallery.
    mkdirSync(folder,{recursive:true});
    const pending={phase:"Awaiting native export",sourceRevision:before,at:new Date().toISOString(),
      reason:"Build and export the current rig before regenerating artwork; previous gallery retained."};
    writeFileSync(path.join(folder,"pending.json"),JSON.stringify(pending,null,2));
    return pending;
  }
  const frames=new Map(native.frames.map(frame=>[`${frame.kind}-${frame.pose}`,JSON.parse(readFileSync(path.join(nativeFolder,frame.file),"utf8"))]));
  mkdirSync(folder,{recursive:true});
  const assets=[];
  for (const profile of roster) for (const pose of poses) for (let view=0;view<views.length;view++) {
    const file=`${profile.kind}-${pose.toLowerCase()}-${view+1}.svg`;
    writeFileSync(path.join(folder,file),picture(profile,pose,view,frames.get(`${profile.kind}-${pose}`)));
    assets.push({file,kind:profile.kind,pose,view:view+1});
  }
  if (digest() !== before) throw Error("Source changed during art generation; retry on the next pass.");
  writeFileSync(path.join(folder,"index.html"),`<!doctype html><meta charset="utf-8"><title>Deep-sea fauna design gallery</title><style>body{background:#091824;color:#d7e7dc;font:16px system-ui;margin:28px}main{display:grid;grid-template-columns:repeat(auto-fit,minmax(310px,1fr));gap:12px}img{width:100%}p{max-width:900px;line-height:1.6}a{color:#9fd5e4}</style><h1>Deep-sea exploration · squid studies</h1><p>72 headless procedural studies: four size classes, six action poses, three views. Original game fauna; poses and colors follow the framework. Concept previews, not native captures. Future cuttlefish, octopus, crabs and leeches remain design work. Subnautica-inspired ecological exploration, Verne-inspired expedition equipment and selective Atlantis-inspired ruins remain separate environment directions.</p><main>${assets.map(a=>`<a href="${a.file}"><img loading="lazy" src="${a.file}" alt="${a.kind} ${a.pose} view ${a.view}"></a>`).join("")}</main>`);
  const receipt={version:1,sourceRevision:before,generatedAt:new Date().toISOString(),pid:process.pid,assetCount:assets.length,profiles:roster,assets,
    geometry:"native-rig",nativeTriangles:native.frames.map(({kind,pose,triangles})=>({kind,pose,triangles})),
    scope:"CPU design previews; not native shader or gameplay validation"};
  writeFileSync(path.join(folder,"receipt.json"),JSON.stringify(receipt,null,2));
  writeFileSync(path.join(folder,"pending.json"),JSON.stringify({phase:"Current",sourceRevision:before}));
  return {folder,assetCount:assets.length,sourceRevision:before};
}

const command=process.argv[2]??"status";
if(command==="render") console.log(JSON.stringify(renderMarineArt()));
else if(command==="status") console.log(existsSync(path.join(folder,"receipt.json")) ? readFileSync(path.join(folder,"receipt.json"),"utf8") : JSON.stringify({phase:"Not rendered"}));
else if(command==="watch") {
  let last;
  const update=()=>{
    try {
      const current=digest();
      if(current!==last) {
        // A fresh renderer process picks up edits to this generator itself.
        const rendered=spawnSync(process.execPath,[fileURLToPath(import.meta.url),"render"],{cwd:root,encoding:"utf8",windowsHide:true,timeout:60000});
        if(rendered.status!==0) throw Error(rendered.error?.message || rendered.stderr || "Art generation failed");
        console.log(rendered.stdout.trim()); last=current;
      }
      writeFileSync(path.join(folder,"worker.json"),JSON.stringify({pid:process.pid,phase:"Watching",heartbeat:new Date().toISOString(),sourceRevision:last}));
    } catch(error) { console.error(error.message); }
  };
  update(); setInterval(update,20000);
} else throw Error("Use status, render or watch.");
