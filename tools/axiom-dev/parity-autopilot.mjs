// Unattended parity feeder: keeps the parity worker saturated with the highest-priority
// ready rows, then lets the existing scheduler run them. One process, no model calls of its own.
//
//   node tools/axiom-dev/parity-autopilot.mjs [--family f] [--attempts 2]
//        [--width 3] [--cycles 0] [--interval 30] [--record-on-pass] [--dry]
//
// width   max queued-or-running rows at once (default 3; the worker serialises builds, so wide
//         queues mostly overlap model proposals with native checks)
// cycles  stop after N feed passes (0 = run until interrupted)
// Rows that ended Stopped/Review required/Needs input, or failed twice, are parked for the run.
import { FAMILIES, filterRows, loadLedger, nextRows } from "./parity-data.mjs";
import { openaiEnabled, providerLimitText } from "./parity-provider.mjs";
import { parityWorkProgress, parityWorkStatus, queueParityWork, startParityRefreshScheduler } from "./parity-work.mjs";

const args = process.argv.slice(2);
const opt = (name, fallback) => { const i = args.indexOf("--" + name); return i < 0 ? fallback : args[i + 1]; };
const flag = name => args.includes("--" + name);

const family = opt("family");
if (family && !(family in FAMILIES)) { console.error("Unknown family: " + family); process.exit(2); }
const attempts = Number(opt("attempts", 2));
const width = Math.max(1, Number(opt("width", 3)));
const cycles = Number(opt("cycles", 0));
const interval = Math.max(5, Number(opt("interval", 30))) * 1000;
if (!Number.isInteger(attempts) || attempts < 0 || attempts > 3) { console.error("--attempts 0..3"); process.exit(2); }
const recordOnPass = flag("record-on-pass");
// Tiers: simple rows start on Sonnet/medium; shared-service or risky rows start on Opus/low.
// A row whose run ends without a usable fix escalates once (Opus/low -> Opus/medium) before parking.
const SONNET = process.env.AXIOM_SONNET_MODEL || "sonnet";
const OPUS = process.env.AXIOM_OPUS_MODEL || "opus";
const tiers = [
  { name: "sonnet-medium", model: SONNET, reasoning: "medium" },
  { name: "opus-low", model: OPUS, reasoning: "low" },
  { name: "opus-medium", model: OPUS, reasoning: "medium" },
];
const startTier = row => (row.cost === "N(shared)" || row.risks.length >= 3 || row.readiness.owners.length >= 4) ? 1 : 0;
const tierOf = new Map();
// Provider failures are not a reason to escalate: a limit switches the whole run to Codex,
// a CLI/model mismatch stops the run before it burns more rows.
let provider = opt("provider", "claude");
const limitHit = providerLimitText;
const fatal = /does not support this model|CLI was not found|run 'claude update'/i;

const settledPhases = /^(Verified|Checks passed|Stopped|Review required|Needs input|Repair deferred)/;
const retryPhases = /^(Needs input|Repair deferred)/;
const parked = new Set();
const seen = new Map();
const log = (...parts) => console.log(new Date().toISOString(), ...parts);

function feed() {
  const progress = parityWorkProgress();
  const jobs = [...progress.entries()].map(([id, job]) => ({ id, ...job }));
  const ledgerRows = new Map(loadLedger().rows.map(row => [row.id, row]));
  const escalate = [];
  for (const job of jobs) {
    if (job.running || !settledPhases.test(job.phase ?? "") || parked.has(job.id)) continue;
    if (/^(Verified|Checks passed)/.test(job.phase)) continue;
    const message = seen.has(job.id) ? String(parityWorkStatus(job.id).message ?? "") : "";
    if (fatal.test(message)) { log("FATAL provider error on", job.id + ":", message.slice(0, 200)); process.exit(1); }
    if (provider === "claude" && limitHit.test(message) && openaiEnabled()) {
      provider = "codex";
      log("claude limit hit on", job.id, "- switching new work to codex");
    }
    if (limitHit.test(message)) { parked.add(job.id); continue; }
    const tier = tierOf.get(job.id);
    if (tier !== undefined && tier < tiers.length - 1 && retryPhases.test(job.phase) && seen.get(job.id) === job.run) escalate.push([job.id, tier + 1]);
    else parked.add(job.id);
  }
  const submit = (row, tier) => {
    const t = tiers[tier];
    const { run, phase } = queueParityWork({ id: row.id, attempts, provider, model: provider === "claude" ? t.model : "", reasoning: t.reasoning,
      recordOnPass, feedback: tier > startTier(row) || tierOf.has(row.id) ? "Previous cheaper attempt did not produce a verified fix; investigate root cause before editing." : "" });
    seen.set(row.id, run);
    tierOf.set(row.id, tier);
    log("queued", row.id, t.name, phase);
  };
  const active = jobs.filter(job => job.running || !settledPhases.test(job.phase ?? "")).length;
  let free = width - active;
  const queued = [];
  for (const [id, tier] of escalate) {
    if (free <= 0 || !ledgerRows.has(id)) break;
    if (flag("dry")) { queued.push(id + "@" + tiers[tier].name); free--; continue; }
    try { submit(ledgerRows.get(id), tier); queued.push(id + "@" + tiers[tier].name); free--; }
    catch (error) { parked.add(id); log("skip", id, error.message); }
  }
  if (free > 0) {
    const rows = filterRows([...ledgerRows.values()], { family, ready: true })
      .filter(row => !["verified", "blocked", "parked", "design"].includes(row.status));
    for (const row of nextRows(rows, width * 4)) {
      if (free <= 0) break;
      if (parked.has(row.id) || progress.has(row.id)) continue;
      if (flag("dry")) { queued.push(row.id + "@" + tiers[startTier(row)].name); free--; continue; }
      try {
        submit(row, startTier(row));
        queued.push(row.id);
        free--;
      } catch (error) {
        parked.add(row.id);
        log("skip", row.id, error.message);
      }
    }
  }
  return { active, queued, parked: parked.size };
}

let pass = 0;
log("parity autopilot", JSON.stringify({ family: family ?? "all", attempts, width, cycles, dry: flag("dry") }));
if (!flag("dry")) startParityRefreshScheduler({ keepAlive: true });
const step = () => {
  pass++;
  const state = feed();
  log("pass", pass, JSON.stringify(state));
  if (flag("dry") || (cycles && pass >= cycles)) {
    if (!flag("dry")) log("feed limit reached; worker keeps draining the queue until idle");
    if (flag("dry")) process.exit(0);
    return;
  }
  setTimeout(step, interval);
};
step();
