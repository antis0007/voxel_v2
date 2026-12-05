// Every AI subscription and API key, and what is left on each. See provider-hub.mjs for the sources.
//
//   node tools/axiom-dev/limits-cli.mjs              table (readings up to 5 minutes old are reused)
//   node tools/axiom-dev/limits-cli.mjs --fresh      read every source again now
//   node tools/axiom-dev/limits-cli.mjs --json       the same as JSON
//   node tools/axiom-dev/limits-cli.mjs --no-probe   never spend a Claude call; use the swarm's last reading
//   node tools/axiom-dev/limits-cli.mjs --watch [s]  redraw every s seconds (default 120)
// Below the limits: what the running swarm is contacting right now and its calls per endpoint.
import { cachedHub, hubText, liveText, readHub, swarmRun } from "./provider-hub.mjs";

const args = process.argv.slice(2), flag = name => args.includes("--" + name);
const maxAgeMs = flag("fresh") ? 0 : 5 * 60_000;
async function once() {
  const { hub, stale } = cachedHub(maxAgeMs);
  return stale ? readHub({ maxAgeMs, probe: !flag("no-probe") }) : hub;
}
if (flag("watch")) {
  const every = Math.max(30, Number(args[args.indexOf("--watch") + 1]) || 120) * 1000;
  for (;;) {
    const hub = await readHub({ maxAgeMs: every, probe: !flag("no-probe") });
    process.stdout.write("\x1b[2J\x1b[H" + hubText(hub) + "\n" + liveText(await swarmRun()) + "\n");
    await new Promise(resolve => setTimeout(resolve, every));
  }
} else {
  const hub = await once();
  const run = await swarmRun();
  console.log(flag("json") ? JSON.stringify({ ...hub, swarm: run }, null, 1) : hubText(hub) + "\n" + liveText(run));
}
