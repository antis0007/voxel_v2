// Pre-run snapshots and the post-run damage check for the swarm (owner 2026-12-04).
//
// Why: the shared tree holds large amounts of UNCOMMITTED work from several sessions. On 2026-12-04 a free-lane
// write_file replaced world_shader.wgsl (7315 lines) and ground_detail.rs with fragments, and a CHECKPOINT repair
// then "fixed" ground_detail.rs by writing the HEAD copy back, which erased the file's uncommitted work for good.
// Git HEAD is not a backup of this tree; only a snapshot of the worktree is.
//
// What:
//   - snapshotTree(): before every run that may write, the whole worktree (tracked changes plus untracked,
//     non-ignored files) is stored as a commit object under refs/axiom/snapshots/<job>-<ms>. It uses a private
//     GIT_INDEX_FILE (seeded once from a copy of the real index for its stat cache), `git add -A`, `git write-tree`,
//     `git commit-tree` and `git update-ref`. Nothing touches the real index, HEAD, the stash or the worktree.
//   - damageCheck(): after the run, the worktree is compared with that run's snapshot. A file the run deleted, or
//     shrank by more than 40% (files over 2000 bytes), is damage unless the run's own task says to delete or shrink
//     that file. Damage in files the run touched is restored FROM THE SNAPSHOT (never from HEAD); the damaged state
//     is kept first under <ref>-post, so even the restore can be undone.
//   - CLI: node tools/axiom-dev/swarm-snapshot.mjs list|diff|restore|take (see usage()).
import { spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const SNAP_PREFIX = "refs/axiom/snapshots/";
const KEEP_MS = 48 * 3600_000, KEEP_NEWEST = 200, KEEP_MAX = 1000;
const MIN_BYTES = 2000, SHRINK = 0.6;
// Untracked files over 8 MiB (audio renders, captures) stay out of snapshots: no agent writes them, and hashing
// ~200 MB of .wav into .git on every change would cost more than it protects. Tracked files have no cap.
const BIG_UNTRACKED = 8 << 20;
const ID_ENV = { GIT_AUTHOR_NAME: "Axiom Swarm", GIT_AUTHOR_EMAIL: "swarm@axiom.invalid", GIT_COMMITTER_NAME: "Axiom Swarm", GIT_COMMITTER_EMAIL: "swarm@axiom.invalid" };

function git(root, args, { env = {}, input, binary = false } = {}) {
  return new Promise(resolve => {
    const child = spawn("git", args, { cwd: root, windowsHide: true, stdio: ["pipe", "pipe", "pipe"], env: { ...process.env, GIT_OPTIONAL_LOCKS: "0", GIT_TERMINAL_PROMPT: "0", ...env } });
    const out = [], err = [];
    child.stdout.on("data", c => out.push(c));
    child.stderr.on("data", c => err.push(c));
    child.once("error", e => resolve({ code: -1, stdout: binary ? Buffer.alloc(0) : "", stderr: e.message }));
    child.once("close", code => { const b = Buffer.concat(out); resolve({ code, stdout: binary ? b : b.toString("utf8"), stderr: Buffer.concat(err).toString("utf8").trim() }); });
    child.stdin.on("error", () => {});
    child.stdin.end(input ?? undefined);
  });
}
async function must(root, args, opts) {
  const r = await git(root, args, opts);
  if (r.code !== 0) throw new Error(`git ${args[0]} failed: ${(r.stderr || String(r.stdout)).slice(0, 300)}`);
  return r.stdout;
}

// One snapshot at a time: the private index is shared, and two `git add -A` on one index file would collide.
let chain = Promise.resolve();
const serial = fn => { const run = chain.then(fn, fn); chain = run.catch(() => {}); return run; };

// The private index lives in the git dir, never in the worktree (where `add -A` would pick it up).
const indexFor = async root => (await must(root, ["rev-parse", "--path-format=absolute", "--git-path", "axiom-snapshot.index"])).trim();
const safeLabel = label => String(label || "run").replace(/[^\w.-]+/g, "-").replace(/\.{2,}/g, ".").replace(/^[.-]+|[.-]+$/g, "").slice(0, 80) || "run";
export const norm = (root, f) => { const s = String(f ?? "").trim().replaceAll("\\", "/"); if (!s) return ""; const rel = path.isAbsolute(s) ? path.relative(root, s).replaceAll("\\", "/") : s; return rel.replace(/^\.\//, ""); };

/** Writes the worktree as a tree object through the private index. Returns the tree id. */
async function worktreeTree(root) {
  const index = await indexFor(root);
  const env = { GIT_INDEX_FILE: index };
  const attempt = async () => {
    if (!existsSync(index)) {
      // Seed with a COPY of the real index (read only) so `add -A` hashes changed files only, not the whole tree.
      const real = (await must(root, ["rev-parse", "--path-format=absolute", "--git-path", "index"])).trim();
      if (real && existsSync(real)) copyFileSync(real, index);
    }
    const untracked = (await must(root, ["ls-files", "-o", "--exclude-standard", "-z"])).split("\0").filter(Boolean);
    const big = untracked.filter(f => { try { return statSync(path.join(root, f)).size > BIG_UNTRACKED; } catch { return false; } });
    const specs = [".", ...big.map(f => `:(exclude,literal)${f}`)].join("\0") + "\0";
    await must(root, ["add", "-A", "--ignore-errors", "--pathspec-from-file=-", "--pathspec-file-nul"], { env, input: specs });
    return (await must(root, ["write-tree"], { env })).trim();
  };
  try { return await attempt(); } catch (error) {
    // A private index left half-written by a crash: start it again from the real index once.
    rmSync(index, { force: true });
    try { return await attempt(); } catch { throw error; }
  }
}

/** Snapshot the whole worktree as refs/axiom/snapshots/<label>-<ms>. Never touches the real index, HEAD or worktree. */
export function snapshotTree(root, label) {
  return serial(async () => {
    const at = Date.now();
    const tree = await worktreeTree(root);
    const head = (await git(root, ["rev-parse", "--verify", "-q", "HEAD"])).stdout.trim();
    const commit = (await must(root, ["commit-tree", tree, ...(head ? ["-p", head] : []), "-m", `axiom snapshot ${label} ${new Date(at).toISOString()}`], { env: ID_ENV })).trim();
    const ref = `${SNAP_PREFIX}${safeLabel(label)}-${at}`;
    await must(root, ["update-ref", ref, commit]);
    await pruneSnapshots(root).catch(() => {});
    return { ref, commit, tree, at };
  });
}

/** Newest first: [{ ref, commit, at, subject }]. */
export async function listSnapshots(root) {
  const out = await must(root, ["for-each-ref", "--sort=-creatordate", "--format=%(refname)%09%(objectname)%09%(creatordate:unix)%09%(contents:subject)", SNAP_PREFIX]);
  return out.split("\n").filter(Boolean).map(l => { const [ref, commit, at, subject] = l.split("\t"); return { ref, commit, at: Number(at) * 1000, subject }; });
}

/** Keeps the newest 200, and anything younger than 48 h up to 1000 refs. Objects of dropped refs go to git gc. */
export async function pruneSnapshots(root, now = Date.now()) {
  const all = await listSnapshots(root);
  const drop = all.filter((s, i) => i >= KEEP_MAX || (i >= KEEP_NEWEST && now - s.at > KEEP_MS));
  if (drop.length) await must(root, ["update-ref", "--stdin"], { input: drop.map(s => `delete ${s.ref}\n`).join("") });
  return drop.length;
}

/** Whether the run's own task text says to delete (or shrink) this file. Compile-error context must NOT be passed in. */
export function allowedByTask(task, rel, kind) {
  const text = String(task ?? "").toLowerCase().replaceAll("\\", "/");
  if (!text) return false;
  const base = path.posix.basename(rel).toLowerCase();
  const verbs = kind === "deleted" ? /\b(delete|deletes|deleting|remove|removes|removing|retire|drop|rename|move)\b/ : /\b(delete|remove|shrink|trim|split|extract|move|cut|strip|dedupe|consolidate|simplif\w*|replace)\b/;
  for (const name of [rel.toLowerCase(), base.length >= 4 ? base : null].filter(Boolean)) {
    for (let i = text.indexOf(name); i >= 0; i = text.indexOf(name, i + 1)) if (verbs.test(text.slice(Math.max(0, i - 160), i + name.length + 160))) return true;
  }
  return false;
}

async function blobSizes(root, shas) {
  const want = [...new Set(shas.filter(s => s && !/^0+$/.test(s)))];
  if (!want.length) return new Map();
  const out = await must(root, ["cat-file", "--batch-check=%(objectname) %(objectsize)"], { input: want.join("\n") + "\n" });
  return new Map(out.split("\n").filter(Boolean).map(l => { const [s, n] = l.split(" "); return [s, Number(n)]; }));
}

/** Damage candidates between two trees: [{ path, kind, before, after, oldSha }]. Sizes are blob bytes. */
async function damageBetween(root, fromTree, toTree) {
  const raw = await must(root, ["diff-tree", "-r", "-z", "--no-renames", "--raw", fromTree, toTree]);
  const parts = raw.split("\0"), rows = [];
  for (let i = 0; i + 1 < parts.length; i += 2) {
    const meta = parts[i].replace(/^:/, "").split(" "), file = parts[i + 1];
    if (meta.length < 5) continue;
    const [oldMode, , oldSha, newSha, status] = meta;
    if (oldMode === "160000") continue; // submodule pointer
    if (status === "D" || status === "M") rows.push({ path: file, status, oldSha, newSha });
  }
  const sizes = await blobSizes(root, rows.flatMap(r => [r.oldSha, r.newSha]));
  const out = [];
  for (const r of rows) {
    const before = sizes.get(r.oldSha) ?? 0, after = r.status === "D" ? 0 : sizes.get(r.newSha) ?? 0;
    if (r.status === "D") out.push({ path: r.path, kind: "deleted", before, after, oldSha: r.oldSha });
    else if (before > MIN_BYTES && after < before * SHRINK) out.push({ path: r.path, kind: "shrunk", before, after, oldSha: r.oldSha });
  }
  return out;
}

/** Writes one file of a snapshot back into the worktree, with the repo's smudge/eol filters applied. */
async function writeFromSnapshot(root, commit, rel) {
  const r = await git(root, ["cat-file", "--filters", `${commit}:${rel}`], { binary: true });
  if (r.code !== 0) throw new Error(`${rel} is not in ${commit.slice(0, 10)}: ${r.stderr.slice(0, 200)}`);
  const abs = path.join(root, rel);
  if (path.relative(root, abs).startsWith("..")) throw new Error(`refusing path outside the tree: ${rel}`);
  mkdirSync(path.dirname(abs), { recursive: true });
  writeFileSync(abs, r.stdout);
}

/**
 * Post-run check against `snap` (from snapshotTree). `touched`: files this run edited (lane tool tracking and its
 * RESULT). `peers`: files other live runs are editing (their own checks own them). `task`: the run's task text.
 * Damage in touched files is restored from the snapshot; damage nobody in the swarm touched (a human session) is
 * reported, never overwritten. Returns { damaged, restored, unattributed, postRef, reason }.
 */
export function damageCheck(root, snap, { touched = [], peers = [], task = "", label = "run" } = {}) {
  return serial(async () => {
    const empty = { damaged: [], restored: [], unattributed: [], postRef: "", reason: "" };
    const tree = await worktreeTree(root);
    if (tree === snap.tree) return empty;
    const mine = new Set(touched.map(f => norm(root, f)).filter(Boolean)), others = new Set(peers.map(f => norm(root, f)).filter(Boolean));
    const found = (await damageBetween(root, snap.tree, tree)).filter(d => !allowedByTask(task, d.path, d.kind));
    if (!found.length) return empty;
    const damaged = found.filter(d => mine.has(d.path)).map(d => ({ ...d, peer: others.has(d.path) }));
    const unattributed = found.filter(d => !mine.has(d.path) && !others.has(d.path));
    let postRef = "";
    if (damaged.length || unattributed.length) {
      // Keep the damaged state first: the restore below must itself be undoable.
      const at = Date.now();
      const commit = (await must(root, ["commit-tree", tree, "-p", snap.commit, "-m", `axiom post-run state ${label} ${new Date(at).toISOString()}`], { env: ID_ENV })).trim();
      postRef = `${snap.ref}-post`;
      await must(root, ["update-ref", postRef, commit]);
    }
    const restored = [];
    for (const d of damaged) {
      try { await writeFromSnapshot(root, snap.commit, d.path); restored.push(d.path); d.restored = true; } catch (error) { d.error = String(error.message ?? error); }
    }
    const say = d => `${d.path} (${d.kind === "deleted" ? "deleted" : `shrunk ${d.before}->${d.after} bytes`}${d.peer ? ", a peer run also edits it" : ""}${d.error ? ", RESTORE FAILED: " + d.error : ""})`;
    const reason = damaged.length ? `run damaged ${damaged.length} file(s): ${damaged.map(say).join("; ")}. Restored ${restored.length} from snapshot ${snap.ref} (not HEAD); the damaged state is kept at ${postRef}.` : "";
    return { damaged, restored, unattributed, postRef, reason };
  });
}

/** Restores one file from one snapshot. The current worktree is snapshotted first (label restore-backup). */
export async function restoreFile(root, ref, rel) {
  const file = norm(root, rel);
  const full = ref.startsWith("refs/") ? ref : SNAP_PREFIX + ref;
  const commit = (await must(root, ["rev-parse", "--verify", `${full}^{commit}`])).trim();
  const backup = await snapshotTree(root, "restore-backup");
  await writeFromSnapshot(root, commit, file);
  return { file, from: full, backup: backup.ref };
}

/** Deleted/shrunk files between a snapshot and the worktree now. */
export async function diffSnapshot(root, ref) {
  const full = ref.startsWith("refs/") ? ref : SNAP_PREFIX + ref;
  const from = (await must(root, ["rev-parse", "--verify", `${full}^{tree}`])).trim();
  const tree = await serial(() => worktreeTree(root));
  return damageBetween(root, from, tree);
}

function usage() {
  return `swarm-snapshot: pre-run worktree snapshots kept by the swarm (refs/axiom/snapshots/*)
  node tools/axiom-dev/swarm-snapshot.mjs list [text]          newest first; filter by job id/text
  node tools/axiom-dev/swarm-snapshot.mjs diff <ref>           files deleted or shrunk >40% since that snapshot
  node tools/axiom-dev/swarm-snapshot.mjs restore <ref> <path> write <path> back from <ref> (current tree snapshotted first)
  node tools/axiom-dev/swarm-snapshot.mjs take [label]         snapshot the worktree now
  node tools/axiom-dev/swarm-snapshot.mjs prune                drop refs beyond the newest 200 that are older than 48 h
<ref> may omit the refs/axiom/snapshots/ prefix. A <job>-<ms>-post ref is the damaged state a run left behind.
Read a file without restoring: git show <ref>:<path>`;
}

async function main(argv) {
  const root = process.env.AXIOM_SNAPSHOT_ROOT ? path.resolve(process.env.AXIOM_SNAPSHOT_ROOT) : (await must(process.cwd(), ["rev-parse", "--show-toplevel"])).trim();
  const [cmd, a, b] = argv;
  if (cmd === "list") {
    const rows = (await listSnapshots(root)).filter(s => !a || s.ref.includes(a) || s.subject.includes(a));
    for (const s of rows) console.log(`${new Date(s.at).toISOString()}  ${s.ref.slice(SNAP_PREFIX.length)}  ${s.commit.slice(0, 10)}`);
    if (!rows.length) console.log("(no snapshots)");
  } else if (cmd === "diff" && a) {
    const rows = await diffSnapshot(root, a);
    for (const d of rows) console.log(`${d.kind.padEnd(8)} ${String(d.before).padStart(8)} -> ${String(d.after).padEnd(8)} ${d.path}`);
    if (!rows.length) console.log("(nothing deleted or shrunk >40% since that snapshot)");
  } else if (cmd === "restore" && a && b) {
    const r = await restoreFile(root, a, b);
    console.log(`restored ${r.file} from ${r.from}; previous worktree kept at ${r.backup}`);
  } else if (cmd === "take") {
    const s = await snapshotTree(root, a || "manual");
    console.log(`${s.ref} ${s.commit}`);
  } else if (cmd === "prune") console.log(`dropped ${await pruneSnapshots(root)} snapshot ref(s)`);
  else { console.log(usage()); if (cmd && cmd !== "help") process.exitCode = 2; }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch(error => { console.error(String(error?.message ?? error)); process.exitCode = 1; });
}
