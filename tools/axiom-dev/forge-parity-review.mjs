import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, createWriteStream, existsSync, mkdirSync, mkdtempSync, statSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import path from "node:path";
import assert from "node:assert/strict";
import { ensureDirectory, root, state } from "./workspace.mjs";

const [file, material, mode] = process.argv.slice(2);
if (!file || !material || !/^[a-z][a-z0-9_]{0,63}$/.test(material))
  throw new Error("Usage: forge-parity-review.mjs <game executable> <material-id> [--interactive]");
const executable = path.resolve(file);
const directory = mkdtempSync(path.join(ensureDirectory(path.join(state, "forge-parity-review")), "run-"));
const saves = path.join(directory, "disposable-saves");
mkdirSync(saves);
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("VOXEL_")));
env.VOXEL_SAVE_DIR = saves;
env.VOXEL_CAPTURE_DIR = directory;
env.VOXEL_FORGE_PARITY_REVIEW = "1";

async function waitFor(read, label, milliseconds = 90000) {
  const until = Date.now() + milliseconds;
  do {
    const value = await read();
    if (value) return value;
    await delay(500);
  } while (Date.now() < until);
  throw new Error("Timed out waiting for " + label);
}

function launch(reload) {
  const stage = reload ? "reloaded" : "fresh";
  const log = createWriteStream(path.join(directory, stage + ".log"));
  const args = ["--axiom-dev-stdin", "--benchmark-world=Superflat", "--benchmark-seed=31", "--benchmark-scale=1",
    "--benchmark-physics", "--benchmark-motion=static", "--benchmark-view-chunks=4",
    "--benchmark-warmup=3600", "--benchmark-duration=3600"];
  if (reload) args.push("--benchmark-saved-world");
  else if (mode === "--interactive") args.splice(1);
  const child = spawn(executable, args, { cwd: root, env, stdio: ["pipe", "pipe", "pipe"] });
  const replies = new Map();
  let sequence = 0, launchError;
  child.stderr.pipe(log, { end: false });
  createInterface({ input: child.stdout }).on("line", line => {
    log.write(line + "\n");
    const response = line.match(/^AXIOM_DEV\t(\d+)\t(.*)$/);
    if (!response) return;
    const id = Number(response[1]);
    replies.get(id)?.resolve(response[2]);
  });
  child.once("error", error => { launchError = error; });
  const closed = new Promise(resolve => child.once("close", () => {
    log.end();
    for (const request of replies.values()) request.reject(launchError ?? new Error("Game exited. See " + stage + ".log"));
    resolve();
  }));
  child.stdin.on("error", error => { launchError = error; });
  async function command(line) {
    if (launchError) throw launchError;
    if (child.exitCode !== null || child.signalCode !== null) throw new Error("Game has exited. See " + stage + ".log");
    const id = ++sequence;
    let timer;
    try {
      return await new Promise((resolve, reject) => {
        replies.set(id, { resolve, reject });
        timer = setTimeout(() => reject(new Error("No game reply to " + line)), 10000);
        child.stdin.write(id + "\t" + line + "\n");
      });
    } finally {
      clearTimeout(timer);
      replies.delete(id);
    }
  }
  const request = async payload => JSON.parse(await command("/engine " + JSON.stringify(payload)));
  return {
    command,
    async ready() {
      return waitFor(async () => {
        try {
          const reply = await request({ op: "forge_review" });
          if (reply.ok) return reply.data;
          if (!/open a connected solo world/i.test(reply.error)) throw new Error(reply.error);
        } catch (error) {
          if (!/^No game reply/.test(error.message)) throw error;
        }
      }, "loaded game", !reload && mode === "--interactive" ? 240000 : 120000);
    },
    async request(payload) {
      const reply = await request(payload);
      if (!reply.ok) throw new Error(reply.error);
      return reply.data;
    },
    async close() { child.kill(); await closed; },
  };
}

const receipt = { feature: "A02-01", material, executable, status: "Running", startedAt: new Date().toISOString() };
function saveReceipt() {
  writeFileSync(path.join(directory, "review.json"), JSON.stringify(receipt, null, 2) + "\n");
}

let game;
try {
  const hash = createHash("sha256");
  for await (const bytes of createReadStream(executable)) hash.update(bytes);
  receipt.executableSha256 = hash.digest("hex");
  saveReceipt();
  game = launch(false);
  await game.ready();
  const { checks, ...forged } = await game.request({ op: "forge_review", material });
  assert.equal(forged.bank.length, 3);
  assert(forged.bank.every(row => row.parts.length && row.parts.every(([, id]) => id === material)));
  assert.equal(forged.equipment.length, 1);
  assert.equal(forged.equipment[0].id, 2);
  assert.equal(forged.equipment[0].count, 1);
  assert(forged.armor_reduction > 0, "Forged armor must provide protection");
  assert.deepEqual(forged.inventory.map(row => row.id).sort(), [0, 1]);
  receipt.checks = checks;
  receipt.forged = forged;
  const save = path.join(saves, "quicksave.vxw");
  assert.match(await game.command("/save-all"), /save requested/i);
  await waitFor(() => existsSync(save) && statSync(save).size, "world checkpoint");
  await game.close();
  game = launch(true);
  const reloaded = await game.ready();
  assert.deepEqual(reloaded, forged);
  receipt.reloaded = reloaded;
  const image = await game.request({ op: "capture", name: "a02-01-reloaded" });
  await waitFor(() => existsSync(image.capture) && statSync(image.capture).size, "native screenshot");
  receipt.capture = image.capture;
  receipt.status = "Passed";
} catch (error) {
  receipt.status = "Failed";
  receipt.error = error.message;
  process.exitCode = 1;
} finally {
  if (game) await game.close();
  receipt.finishedAt = new Date().toISOString();
  saveReceipt();
  console.log(JSON.stringify({ status: receipt.status, evidence: path.join(directory, "review.json"), error: receipt.error }));
}
