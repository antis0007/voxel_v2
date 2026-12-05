import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const args = process.argv.slice(2);
const sessionIndex = args.indexOf("--session");
const sessionFile = sessionIndex < 0 ? fileURLToPath(new URL("../../target/axiom-dev/engine-session.json", import.meta.url))
  : args.splice(sessionIndex, 2)[1];
const [command = "help", id] = args;
const help = {
  list: "List durable missions, progress and the shared AI lane.",
  "get ID": "Read the complete mission contract, candidates, evidence and event history.",
  update: "Read a JSON command from stdin. Commands that edit an existing mission require its id and current revision.",
  actions: {
    create: "objective, optional paths (up to five indexed implementation hints), steps and settings. For scoped recovery add followUpOf:{id,revision,reason}; original history remains read-only.",
    plan: "Generate an ordered plan for an empty mission; review the plan before starting.",
    update: "settings; or steps before execution. Step: title, task, acceptance, paths, mode (refine|repair|audit); optional query (600 chars) and targets [{path,line,version?}] within paths. Saved targets retain revisions; stale targets block dispatch. When editing an existing focused plan, include sourceContextVersion: 1 and preserve its query/targets unless deliberately clearing them.",
    start: "Run the reviewed plan.", resume: "Continue the first unfinished step; reconcile any publication first.",
    pause: "Stop the active model and retain completed candidates.", cancel: "Stop without reverting saved bundles.",
    recover: "Recover an interrupted mission only after its worker process has exited.",
    "recover-lane": "Release an abandoned shared AI lane only after its recorded process exits.",
    autonomy: "enabled: true|false. Controls admission of new ranked parity missions. Existing queued work retains its settings.",
    "recover-legacy-source": "Queue linked recovery for legacy source blocks. Supply missions: [{id, revision}].",
    approve: "note: review evidence and limitations; save the candidate and continue.",
    accept: "note: explicitly accept a no-change outcome and continue.",
    retry: "note, optional refined task; retain history, gather fresh context on resume.",
    requeue: "Resume deferred or paused automatic work under renewed settings. Retains the acceptance contract, prior attempts and usable candidates.",
    archive: "Move a completed or cancelled mission to durable archive storage.",
  },
  settings: { provider: "auto|codex|claude|ollama|lmstudio", model: "Provider model (required for local providers; empty for auto)",
    publication: "automatic (default)|review", checks: "build (isolated Axiom executable)|compile (automatic default)|syntax|registered (explicit opt-in)",
    maxAttempts: "1–36; default 12, includes planning", maxMinutes: "1–180 total active minutes; default 30" },
  limits: "1–12 sequential steps, up to five existing editable source excerpts per step. Saved/report produced does not mean verified playable.",
};

async function main() {
  if (["help", "--help"].includes(command)) return help;
  if (!["list", "get", "update"].includes(command) || (command === "get" && !id)) throw new Error("Use list, get ID, update, or help.");
  const session = JSON.parse(readFileSync(sessionFile, "utf8"));
  const url = new URL("/api/workflows", session.origin);
  if (url.protocol !== "http:" || url.hostname !== "127.0.0.1") throw new Error("Expected a local panel session.");
  if (command === "get") url.searchParams.set("id", id);
  const input = command === "update" ? JSON.parse(readFileSync(0, "utf8").replace(/^\uFEFF/, "")) : undefined;
  const hasFocusedContext = steps => Array.isArray(steps) && steps.some(step => step?.query || step?.targets?.length);
  const planUpdate = input?.action === "update" && input.steps !== undefined;
  const focusedWrite = ["create", "update"].includes(input?.action)
    && (input.sourceContextVersion === 1 || hasFocusedContext(input.steps));
  if (command === "update") {
    const capabilityUrl = new URL(url);
    if (planUpdate) {
      if (typeof input.id !== "string" || !input.id) throw new Error("Plan updates require the mission id.");
      capabilityUrl.searchParams.set("id", input.id);
    }
    const capabilityResponse = await fetch(capabilityUrl, { headers: { "X-Axiom-Session": session.token },
      redirect: "error", signal: AbortSignal.timeout(120000) });
    const capability = await capabilityResponse.json();
    if (!capabilityResponse.ok) throw Object.assign(new Error(capability.error ?? capabilityResponse.statusText), { status: capabilityResponse.status });
    if (capability.workflowStorageVersion !== 2) throw new Error("This worker uses the legacy shared queue. Select a current epoch-2 worker; nothing was submitted and retained proposals are untouched.");
    input.workflowStorageVersion = 2;
    const existingFocused = planUpdate && hasFocusedContext(capability.steps);
    if ((focusedWrite || existingFocused) && capability.sourceContextVersion !== 1) {
      throw new Error("The serving worker does not support focused source context. Drain/restart workflow workers and refresh before writing; nothing was submitted.");
    }
    if (existingFocused && input.sourceContextVersion !== 1) {
      throw new Error("Editing a focused plan requires sourceContextVersion: 1. Preserve its query/targets unless deliberately clearing them; nothing was submitted.");
    }
  }
  const response = await fetch(url, { method: command === "update" ? "POST" : "GET",
    headers: { "X-Axiom-Session": session.token, "Content-Type": "application/json" },
    body: command === "update" ? JSON.stringify(input) : undefined,
    redirect: "error", signal: AbortSignal.timeout(120000) });
  const result = await response.json();
  if (!response.ok) throw Object.assign(new Error(result.error ?? response.statusText), { status: response.status });
  return result;
}

try { console.log(JSON.stringify(await main(), null, 2)); }
catch (error) { console.error(error.message); process.exitCode = error.status === 409 ? 2 : 1; }
