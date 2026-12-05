#!/usr/bin/env node
// Gap critic from the command line (swarm-critic.mjs has the how and why).
//
//   node tools/axiom-dev/critic-cli.mjs run [scene...] [--google]  capture the craft-bar scenes, critique each, refresh perf gaps (--google: Neon is the critic)
//   node tools/axiom-dev/critic-cli.mjs look <image> [--scene s] [--dims light,ui]   critique any picture (a UI screenshot, a model turntable)
//   node tools/axiom-dev/critic-cli.mjs perf                      stage times against the budgets, no model
//   node tools/axiom-dev/critic-cli.mjs list [--priority P7] [--all]                 open gaps, worst first
//   node tools/axiom-dev/critic-cli.mjs scores                    latest score per dimension
//   node tools/axiom-dev/critic-cli.mjs rule <id> open|dismissed|fixed [note...]     the owner's verdict on a gap
//   node tools/axiom-dev/critic-cli.mjs bakeoff <id> [--variants 3]                  build and compare several shader fixes for one gap
//   node tools/axiom-dev/critic-cli.mjs adopt <id> <variant>      copy the chosen variant's shaders into the tree
//   node tools/axiom-dev/critic-cli.mjs board [--port 4378]       the gaps board without the swarm running
//
// Needs NVIDIA_API_KEY (free vision lane) or an OpenRouter key for run, look and bakeoff.
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { handleGaps } from "./critic-board.mjs";
import { resolveKeys } from "./provider-hub.mjs";
import { adopt, bakeoff, critique, critiqueAll, loadStore, openFindings, perfGaps, scoreboard, setFinding } from "./swarm-critic.mjs";

// A shell opened before the key was saved lacks NVIDIA_API_KEY, and the critic then asked OpenRouter for a vision
// model it does not serve (HTTP 404). Same key lookup as the swarm (environment, then the Windows user environment).
for (const [name, value] of Object.entries(resolveKeys())) process.env[name] ??= value;

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
const [cmd, ...rest] = process.argv.slice(2);
const flag = (name, fallback) => { const i = rest.indexOf("--" + name); if (i < 0) return fallback; const v = rest[i + 1]; rest.splice(i, 2); return v; };
const has = name => { const i = rest.indexOf("--" + name); if (i < 0) return false; rest.splice(i, 1); return true; };
const log = m => console.log(m);
const line = f => `${f.id}  ${"#".repeat(f.severity).padEnd(5)}  ${(f.priority ?? "main").padEnd(4)} ${f.dim.padEnd(8)} ${f.status.padEnd(9)} ${f.kind === "look" ? `[${f.scene} ${f.view}, ${f.region}] ` : ""}${f.sees}${f.verified === null ? "  (unchecked)" : ""}`;

if (cmd === "run") {
  const lane = has("google") ? "google" : "nvidia";
  const r = await critiqueAll({ root, scenes: rest, lane, log });
  for (const x of r.results) if (!x.ok) console.log(`${x.scene ?? ""}: ${x.error}`);
  console.log(`perf: ${r.perf.over} stage(s) over budget`);
  for (const f of openFindings(root, { limit: 12 })) console.log(line(f));
  process.exit(r.ok ? 0 : 1);
} else if (cmd === "look") {
  const scene = flag("scene", ""), dims = (flag("dims", "") || "").split(",").filter(Boolean);
  if (!rest[0]) { console.error("look needs an image path"); process.exit(2); }
  const r = await critique({ root, image: path.resolve(rest[0]), scene, dims, log });
  if (!r.ok) { console.error(r.error); process.exit(1); }
  for (const s of r.scores) console.log(`score ${s.dim}: ${s.score}/10  ${s.why}`);
  for (const f of r.findings) console.log(`${"#".repeat(f.severity).padEnd(5)} ${f.dim} ${f.key} [${f.view}, ${f.region}]\n      sees: ${f.sees}\n      bar:  ${f.bar}\n      gap:  ${f.gap}`);
} else if (cmd === "perf") {
  const r = perfGaps({ root });
  console.log(`${r.over} stage(s) over budget (${r.added} new)`);
  for (const f of openFindings(root, { kind: "perf" })) console.log(line(f));
} else if (cmd === "list") {
  const priority = flag("priority", undefined), all = has("all");
  const list = all ? Object.values(loadStore(root).findings).sort((a, b) => b.last - a.last) : openFindings(root, { priority });
  for (const f of list) console.log(line(f));
  if (!list.length) console.log("no gaps recorded; run `critic-cli run` first");
} else if (cmd === "scores") {
  for (const s of scoreboard(root)) console.log(`${s.id.padEnd(9)} ${s.score === null ? " -  " : s.score.toFixed(1).padStart(4)}${s.previous === null ? "" : ` (was ${s.previous.toFixed(1)})`}  ${s.why}`);
} else if (cmd === "rule") {
  const r = setFinding(root, rest[0], { status: rest[1], note: rest.slice(2).join(" ") || undefined });
  console.log(r.ok ? `${r.finding.id} is now ${r.finding.status}` : r.reason);
  process.exit(r.ok ? 0 : 1);
} else if (cmd === "bakeoff") {
  const variants = Number(flag("variants", 3));
  const r = await bakeoff({ root, id: rest[0], variants, log });
  if (!r.ok) { console.error(r.error); process.exit(1); }
  console.log(`cause: ${r.report.cause}`);
  for (const v of r.report.variants) console.log(`${v.name} ${v.ok ? "score " + v.score.toFixed(1) : "FAILED"}  ${v.approach.name}: ${v.ok ? `${v.judge?.why ?? ""} (${v.frame_cost_ms >= 0 ? "+" : ""}${v.frame_cost_ms} ms a frame)` : v.error}`);
  console.log(r.report.winner ? `leading: ${r.report.winner}. Stills: target/axiom-dev/swarm/critic/bake/${rest[0]}/ . Adopt with: critic-cli adopt ${rest[0]} ${r.report.winner}` : "no variant beat the before picture");
} else if (cmd === "adopt") {
  const r = adopt({ root, id: rest[0], variant: rest[1] });
  console.log(r.ok ? `adopted "${r.approach}": ${r.files.join(", ")} (rebuild or use VOXEL_SHADER_DEV_DIR to see it)` : r.reason);
  process.exit(r.ok ? 0 : 1);
} else if (cmd === "board") {
  const port = Number(flag("port", 4378));
  http.createServer((req, res) => {
    const host = String(req.headers.host ?? "");
    if (!/^(127\.0\.0\.1|localhost):\d+$/.test(host)) { res.writeHead(403); return res.end(); }
    if (req.url === "/") { res.writeHead(302, { location: "/gaps" }); return res.end(); }
    if (!handleGaps({ root, req, res, log })) { res.writeHead(404); res.end("not found"); }
  }).listen(port, "127.0.0.1", () => console.log(`gaps board: http://127.0.0.1:${port}/gaps`));
} else {
  console.log("usage: critic-cli run [scene...] | look <image> [--scene s] [--dims a,b] | perf | list [--priority P7] [--all] | scores | rule <id> <status> [note] | bakeoff <id> [--variants 3] | adopt <id> <variant> | board [--port 4378]");
  process.exit(cmd ? 2 : 0);
}
