import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const args = process.argv.slice(2);
const index = args.indexOf("--session");
const sessionFile = index >= 0 ? args.splice(index, 2)[1]
  : fileURLToPath(new URL("../../target/axiom-dev/engine-session.json", import.meta.url));
const [command = "help", id] = args;
const help = {
  list: "List task summaries and revisions.",
  "get ID": "Read one task and its activity.",
  update: "Read one JSON command from stdin. Every command takes actor and action. All except create also take id and revision.",
  actions: {
    create: "title, acceptance, optional priority and paths",
    edit: "title, acceptance, priority, optional paths",
    claim: "", assign: "owner", release: "", block: "note", unblock: "",
    handoff: "ref, note", verify: "result (Pass or Fail), note", complete: "", reopen: "note",
  },
  paths: "Optional newline-separated repository-relative paths.",
  session: "Start the dev panel server first. Use --session FILE to point agents in other worktrees to the same panel.",
};

async function run() {
  if (command === "help" || command === "--help") return help;
  if (!["list", "get", "update"].includes(command)) throw new Error("Unknown command. Use help.");
  if (command === "get" && !id) throw new Error("Provide a task ID.");
  if (!sessionFile) throw new Error("Provide a panel session file.");
  const session = JSON.parse(readFileSync(sessionFile, "utf8"));
  const url = new URL("/api/backlog", session.origin);
  if (url.protocol !== "http:" || url.hostname !== "127.0.0.1") throw new Error("Expected a local panel session.");
  if (command === "get") url.searchParams.set("path", id);
  const mutation = command === "update";
  const response = await fetch(url, {
    method: mutation ? "POST" : "GET",
    headers: { "X-Axiom-Session": session.token, "Content-Type": "application/json" },
    body: mutation ? JSON.stringify(JSON.parse(readFileSync(0, "utf8").replace(/^\uFEFF/, ""))) : undefined,
    redirect: "error",
    signal: AbortSignal.timeout(15_000),
  });
  const data = await response.json();
  if (!response.ok) throw Object.assign(new Error(data.error ?? response.statusText), { status: response.status });
  return data;
}

try { console.log(JSON.stringify(await run(), null, 2)); }
catch (error) {
  console.error(error.message);
  process.exitCode = error.status === 409 ? 2 : 1;
}
