// Agent and human CLI over the mod-parity ledger. Output is minimal JSON:
// tables are {cols, rows} arrays, defaults are omitted, rules print once in help.
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import path from "node:path";
import { labExe, loadScenarios, root, runScenarios, staleContent } from "./factory-lab.mjs";
import { FAMILIES, RULES, STATUSES, brief, comparePriority, filterRows, loadLedger, nextRows, parityTask, statusPath, writeStatus } from "./parity-data.mjs";
import { parityVerification, parityWorkProgress, parityWorkStatus, queueParityWork, startParityRefreshScheduler, stopParityWork } from "./parity-work.mjs";

const usage = {
  "next [--family f] [--limit 5]": "rank outstanding work using the same priorities as the mission worker",
  "tasks [ID] [--family f] [--status s]": "generate runnable AI mission requests from the matching rows without queueing",
  "describe <ID>": "work order: mapping, owners [code|design], likely files, absent keywords",
  "list [--family f] [--status s] [--milestone M4] [--ready|--blocked] [--query t] [--limit 40]": "matching rows",
  "summary [--family f]": "counts per status and family",
  "audit [ID]": "inspect evidence freshness for one row or all recorded verification claims",
  "verify <ID>": "report tagged headless scenario results for the selected executable",
  "queue <ID>... [--attempts 0] [--provider auto] [--model name] [--record-on-pass] [--review-with-both]": "save work for the parity worker; defaults to native checks with zero model calls",
  "jobs [ID]": "show queued and recorded runs",
  "stop <ID> <run>": "request cancellation of the given run",
  "watch [ID] [--native-only]": "run queued work and automatically refresh recorded verification claims",
  "set <ID> --status s [--evidence path#line|commit:sha]... [--note t] --rev r": "record progress; rev from any read",
};

function options(args) {
  const out = { _: [] };
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (!arg.startsWith("--")) { out._.push(arg); continue; }
    const key = arg.slice(2);
    if (key === "ready" || key === "blocked") { out.ready = key === "ready"; continue; }
    if (key === "native-only") { out.nativeOnly = true; continue; }
    if (key === "record-on-pass") { out.recordOnPass = true; continue; }
    if (key === "review-with-both") { out.reviewWithBoth = true; continue; }
    const value = args[++i];
    if (value === undefined) throw new Error("Missing value for --" + key);
    if (key === "evidence") (out.evidence ??= []).push(value); else out[key === "revision" ? "rev" : key] = value;
  }
  return out;
}

// [id, label, status, milestone, owners] where owners is "ok" or the design-only owner ids.
const ROW_COLS = "id label status ms owners";
const tuple = row => [row.id, row.label, row.status, row.milestone, row.readiness.ready ? "ok" : row.readiness.missing.join(",")];

async function sha256(file) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest("hex");
}

async function run() {
  const [command = "help", ...rest] = process.argv.slice(2);
  if (command === "help") return { commands: usage, statuses: STATUSES.join(" "), families: Object.keys(FAMILIES).join(" ") + " industrial",
    rules: RULES, ledger: statusPath };
  const opts = options(rest);
  const ids = opts._.map(id => id.toUpperCase());
  if (command === "jobs") {
    if (ids.length > 1) throw new Error("jobs [ID]");
    return ids.length ? parityWorkStatus(ids[0]) : { jobs: Object.fromEntries(parityWorkProgress()) };
  }
  if (command === "stop") {
    if (opts._.length !== 2) throw new Error("stop <ID> <run>");
    return stopParityWork(ids[0], opts._[1]);
  }
  const ledger = loadLedger();
  const rev = ledger.revision;
  if (command === "audit") {
    if (ids.length > 1 || (ids.length && !ledger.rows.some(row => row.id === ids[0]))) throw new Error("audit [known ID]");
    return { rev, claims: await parityVerification(ledger, ids[0]) };
  }
  if (command === "queue") {
    if (!ids.length || (opts.attempts !== undefined && !/^[0-3]$/.test(opts.attempts))) {
      throw new Error("queue <ID>... [--attempts 0..3]");
    }
    const results = [...new Set(ids)].map(id => {
      try {
        const { run, phase } = queueParityWork({ id, attempts: Number(opts.attempts ?? 0),
          provider: opts.provider, model: opts.model, recordOnPass: opts.recordOnPass, reviewWithBoth: opts.reviewWithBoth });
        return { id, run, phase };
      } catch (error) {
        process.exitCode = 1;
        return { id, error: error.message };
      }
    });
    return { results };
  }
  if (command === "watch") {
    const [id] = ids;
    if (ids.length > 1) throw new Error("watch [ID] [--native-only]");
    if (id && !ledger.rows.some(row => row.id === id)) throw new Error("Unknown ID; use list");
    startParityRefreshScheduler({ only: id, nativeOnly: opts.nativeOnly, keepAlive: true });
    return { watching: id ?? "queued and opted-in rows", nativeOnly: Boolean(opts.nativeOnly) };
  }
  if (command === "summary") {
    const rows = filterRows(ledger.rows, { family: opts.family });
    const status = {};
    for (const row of rows) status[row.status] = (status[row.status] ?? 0) + 1;
    const families = {};
    for (const key of Object.keys(FAMILIES)) {
      const own = rows.filter(row => row.families.includes(key));
      if (own.length) families[key] = `${own.filter(r => r.status === "verified").length}/${own.length} recorded verified, ${own.filter(r => r.readiness.ready).length} with owner code listed`;
    }
    return { rev, rows: rows.length, ready: rows.filter(row => row.readiness.ready).length, status, families };
  }
  if (command === "tasks") {
    if (ids.length > 1 || (ids.length && !ledger.rows.some(row => row.id === ids[0]))) throw new Error("tasks [known ID]");
    const matched = ids.length ? ledger.rows.filter(row => row.id === ids[0]) : filterRows(ledger.rows, opts).sort(comparePriority);
    return { rev, tasks: matched.map(row => ({ priority: row.priority, request: {
      action: "create", parityId: row.id, objective: parityTask(row),
      settings: { provider: "auto", publication: "automatic", checks: "compile" },
    } })) };
  }
  if (command === "list" || command === "next") {
    const limit = Math.min(Number(opts.limit ?? (command === "next" ? 5 : 40)), 500);
    const matched = command === "next"
      ? nextRows(filterRows(ledger.rows, opts), limit)
      : filterRows(ledger.rows, opts);
    const out = command === "next"
      ? { rev, cols: ROW_COLS + " priority", rows: matched.map(row => [...tuple(row), row.priority.score]) }
      : { rev, cols: ROW_COLS, rows: matched.slice(0, limit).map(tuple) };
    if (matched.length > limit) out.total = matched.length;
    return out;
  }
  if (command === "describe") {
    const row = ledger.rows.find(entry => entry.id === opts._[0]?.toUpperCase());
    if (!row) throw new Error("Unknown ID; use list");
    return { rev, ...brief(row, ledger.systems) };
  }
  if (command === "verify") {
    if (opts.status !== undefined || opts.note !== undefined) throw new Error("verify reports headless results only. Use set with the current revision to record authorized progress.");
    const id = opts._[0]?.toUpperCase();
    if (!ledger.rows.some(row => row.id === id)) throw new Error("Unknown ID; use list");
    const scenarios = loadScenarios(s => (s.parity ?? []).some(entry => entry.toUpperCase() === id));
    if (!scenarios.length) throw new Error(`No scenario lists ${id} in "parity"; add tools/axiom-dev/scenarios/<name>.json`);
    if (new Set(scenarios.map(s => s.id)).size !== scenarios.length) throw new Error("Tagged scenarios need unique IDs.");
    const exe = labExe();
    const stale = staleContent(exe);
    if (stale.length) throw new Error(`Executable older than ${stale.join(", ")}; run factory-lab-cli build`);
    const runtimeTables = ["assets/processes.ron", "assets/fabrication.ron"];
    const artifacts = [exe, ...runtimeTables.map(file => path.join(root, file))];
    const hashes = await Promise.all(artifacts.map(sha256));
    const results = await runScenarios(scenarios, { exe });
    const after = await Promise.all(artifacts.map(sha256));
    if (hashes.some((hash, index) => hash !== after[index])) throw new Error("The executable or runtime tables changed during the run. Discard these results.");
    if (results.some(result => !result.pass)) process.exitCode = 1;
    return { id, kind: "headless factory scenario", finishedAt: new Date().toISOString(),
      planningRevisions: ledger.planningRevisions, sourceSnapshot: null,
      executable: { path: exe, sha256: hashes[0] },
      runtimeTables: Object.fromEntries(runtimeTables.map((file, index) => [file, hashes[index + 1]])),
      scenarios: results.map((result, index) => ({ id: result.id, file: result.file,
        stepsSha256: createHash("sha256").update(JSON.stringify(scenarios[index].steps)).digest("hex"),
        pass: result.pass, ...(result.pass ? {} : { failures: result.fail }) })),
      failureCols: "step path test want got", rev };
  }
  if (command === "set") {
    const id = opts._[0]?.toUpperCase();
    if (!id || !opts.rev) throw new Error("set <ID> --status s --rev r [--evidence …] [--note …]");
    const change = {};
    if (opts.status) change.status = opts.status;
    if (opts.evidence) change.evidence = opts.evidence;
    if (opts.note !== undefined) change.note = opts.note;
    const result = writeStatus(id, change, opts.rev, new Set(ledger.rows.map(row => row.id)));
    return { id, status: result.after.status, rev: result.revision };
  }
  throw new Error("Unknown command; use help");
}

run().then(out => console.log(JSON.stringify(out))).catch(error => { console.error(error.message); process.exitCode = 1; });
