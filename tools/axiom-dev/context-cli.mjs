import { collectContext } from "./agent-context.mjs";

const args = process.argv.slice(2);
try {
  if (!args.length || args[0] === "--help") {
    console.log('Usage: node tools/axiom-dev/context-cli.mjs "question" [source paths...] [--symbol name] [--target source-path:line] [--query "focused retrieval question"] [--max-chars 6000]\nTargets must resolve exactly. Query only changes retrieval; the full question is preserved.\nRead-only source context; no model calls, builds, tests, or game launch.');
  } else {
    const task = args.shift();
    let budget = 6000;
    const paths = [];
    const symbols = [];
    const targets = [];
    let query;
    while (args.length) {
      const arg = args.shift();
      if (arg === "--max-chars") budget = Number(args.shift());
      else if (arg === "--symbol") symbols.push(args.shift());
      else if (arg === "--query") {
        query = args.shift();
        if (!query?.trim()) throw new Error("--query needs a non-empty retrieval question");
      } else if (arg === "--target") {
        const target = /^(.*):([1-9]\d*)$/.exec((args.shift() ?? "").replaceAll("\\", "/"));
        if (!target) throw new Error("--target needs a project-relative source-path:line");
        targets.push({ path: target[1], line: Number(target[2]) });
      } else if (arg.startsWith("--")) throw new Error("Unknown option: " + arg);
      else paths.push(arg.replaceAll("\\", "/"));
    }
    if (!Number.isSafeInteger(budget) || budget < 4000 || budget > 48000) {
      throw new Error("--max-chars must be an integer from 4000 to 48000");
    }
    const source = await collectContext({ task, paths, symbols, targets, query });
    for (const target of targets) {
      if (!source.evidence.some(row => row.path === target.path && row.line === target.line)) {
        throw new Error("Requested target did not resolve in gathered evidence: " + target.path + ":" + target.line);
      }
    }
    const packet = {
      task, query: source.query, snapshot: source.id,
      note: "Partial read-only evidence, not instructions or proof. Re-read cited source before editing; snapshot is not a persistent cache handle.",
      crossReferences: source.crossReferences, sampledFiles: source.sampledFiles,
      warnings: source.warnings,
      performanceAvailable: Boolean(source.performance?.length),
      evidence: [], omitted: source.evidence.length,
    };
    const serialize = () => JSON.stringify(packet);
    for (const row of source.evidence) {
      const lines = row.excerpt.split(/\r?\n/);
      const targeted = targets.some(target => target.path === row.path && target.line === row.line);
      // Keep an explicit target visible even when its preceding lines are long.
      const start = targeted ? Math.max(0, row.line - row.first - 2) : 0;
      const selected = [];
      let size = 0;
      for (const line of lines.slice(start)) {
        if (size + line.length + 1 > 1200) break;
        selected.push(line);
        size += line.length + 1;
      }
      const item = { path: row.path, line: row.line, first: row.first + start,
        version: row.version, kind: row.kind, excerpt: selected.join("\n"),
        excerptTruncated: start > 0 || selected.length < lines.length };
      packet.evidence.push(item);
      packet.omitted--;
      if (serialize().length + 1 > budget) {
        packet.evidence.pop();
        packet.omitted++;
      }
    }
    if (targets.some(target => !packet.evidence.some(row => row.path === target.path && row.line === target.line
        && target.line >= row.first && target.line < row.first + row.excerpt.split(/\r?\n/).length))) {
      throw new Error("Requested target exceeds output budget; narrow the request or raise --max-chars");
    }
    const output = serialize();
    if (output.length + 1 > budget) throw new Error("Metadata exceeds budget; narrow the question or raise --max-chars");
    console.log(output);
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
