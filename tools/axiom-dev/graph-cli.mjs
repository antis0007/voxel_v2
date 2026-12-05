#!/usr/bin/env node
// Whole-game graph from the command line. The same data and queries as the
// dev panel's Reference Map.
//   node tools/axiom-dev/graph-cli.mjs stats
//   node tools/axiom-dev/graph-cli.mjs find "iron ingots"
//   node tools/axiom-dev/graph-cli.mjs show "iron ingots"
//   node tools/axiom-dev/graph-cli.mjs impact "CoalGenerator"
//   node tools/axiom-dev/graph-cli.mjs path "coal" "steel ingots"
//   node tools/axiom-dev/graph-cli.mjs issues [dangling|duplicate|unused|unread]
//   node tools/axiom-dev/graph-cli.mjs net        (multiplayer coverage of World state)
//   node tools/axiom-dev/graph-cli.mjs brief "iron ingots" "ore crusher"
// Add --json for machine-readable output.
import { buildGameGraph } from "./game-graph.mjs";
import { adjacency, impact, shortestPath, linkLabel, findNodes, describeNode, brief } from "./graph-query.mjs";

const args = process.argv.slice(2).filter(arg => arg !== "--json");
const json = process.argv.includes("--json");
const [command, ...rest] = args;
const graph = buildGameGraph();
const adj = adjacency(graph);
const print = (data, text) => console.log(json ? JSON.stringify(data, null, 1) : text);
const line = index => {
  const about = describeNode(graph, index);
  return about.label + "  [" + about.kind + " · " + about.home + "]  " + about.path;
};
function one(text) {
  const hit = findNodes(graph, text, 1)[0];
  if (hit === undefined) { console.error("No node matches: " + text); process.exit(2); }
  return hit;
}

if (command === "stats") {
  const kinds = { record: 0, catalog: 0, code: 0 };
  graph.nodes.forEach((_, index) => kinds[describeNode(graph, index).kind]++);
  const data = { ...kinds, links: graph.edges.length, issues: graph.issues.length, inferredFields: graph.schema.length };
  print(data, Object.entries(data).map(([key, value]) => key + ": " + value).join("\n"));
} else if (command === "find") {
  const hits = findNodes(graph, rest.join(" "), 25);
  print(hits.map(index => describeNode(graph, index)), hits.map(line).join("\n") || "No matches");
} else if (command === "show") {
  const index = one(rest.join(" "));
  const rows = list => list.map(([other, label]) => ({ ...describeNode(graph, other), via: label }));
  const data = { node: describeNode(graph, index), uses: rows(adj.out[index]), usedBy: rows(adj.inn[index]), blastRadius: impact(adj, index, graph).size };
  const block = (title, list) => title + " (" + list.length + ")\n" + list.map(row => "  " + row.via.padEnd(18) + " " + row.label + "  [" + row.home + "]  " + row.path).join("\n");
  print(data, line(index) + "\n\n" + block("USES", data.uses) + "\n\n" + block("USED BY", data.usedBy) + "\n\nBLAST RADIUS " + data.blastRadius);
} else if (command === "impact") {
  const index = one(rest.join(" "));
  const reach = [...impact(adj, index, graph)].sort((a, b) => a[1] - b[1]);
  print(reach.map(([node, depth]) => ({ ...describeNode(graph, node), depth })),
    line(index) + "\n" + reach.length + " dependants\n" + reach.map(([node, depth]) => "  " + depth + "  " + line(node)).join("\n"));
} else if (command === "path") {
  if (rest.length !== 2) { console.error("Give two quoted names."); process.exit(2); }
  const chain = shortestPath(adj, one(rest[0]), one(rest[1]));
  if (!chain) print(null, "No chain connects them.");
  else {
    const steps = chain.map((node, order) => ({ ...describeNode(graph, node), link: order ? linkLabel(adj, chain[order - 1], node) : null }));
    print(steps, steps.map(step => (step.link ? "  " + (step.link.forward ? "→ " : "← ") + step.link.label + "\n" : "") + step.label + "  [" + step.home + "]  " + step.path).join("\n"));
  }
} else if (command === "issues") {
  const rows = graph.issues.filter(issue => !rest[0] || issue.type === rest[0]);
  print(rows, rows.map(issue => issue.type.padEnd(10) + issue.text).join("\n") || "No issues");
} else if (command === "net") {
  const rows = graph.net ?? [];
  print(rows, rows.map(row => (row.status === "local" && !row.note?.ok ? "NOT SENT  " : row.note?.ok ? "reviewed  " : row.status.padEnd(10))
    + ("World." + row.field).padEnd(26) + row.type + (row.note ? "  — " + row.note.why : "")).join("\n"));
} else if (command === "brief") {
  const text = brief(graph, adj, rest.map(one));
  print({ text }, text);
} else {
  console.error("Commands: stats, find, show, impact, path, issues, net, brief. Add --json for data.");
  process.exit(command ? 2 : 0);
}
