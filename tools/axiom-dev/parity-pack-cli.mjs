import { readFileSync, statSync } from "node:fs";
import path from "node:path";
import { inspectModArchive, maxPackBytes } from "./mod-evidence.mjs";

const args = process.argv.slice(2);
const inputs = args.filter(arg => arg !== "--inventory");
try {
  if (inputs.length !== 1) throw new Error("Usage: parity-pack-cli.mjs <modpack.zip> [--inventory]");
  const [file] = inputs;
  if (statSync(file).size > maxPackBytes) throw new Error("Pack is over 160 MiB");
  const scan = inspectModArchive(readFileSync(file), { includePaths: args.includes("--inventory") });
  console.log(JSON.stringify({ archive: path.basename(file), ...scan }, null, 2));
  if (scan.mods.some(mod => mod.error)) process.exitCode = 2;
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
