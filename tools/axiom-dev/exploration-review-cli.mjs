// Walk disposable worlds through the same bounded pattern using normal player physics.
import { setTimeout as delay } from "node:timers/promises";
import { engineRequest, startEngineSession } from "./engine-service.mjs";
import * as game from "./game.mjs";
import { playtestWorlds } from "./playtest-worlds.mjs";

const defaults = ["torch", "planet", "nether", "manyfold", "hall", "lightless", "gilded", "highfold", "gloaming"];
const args = process.argv.slice(2);
const deep = args.includes("--deep");
const waypointArg = args.find(arg => arg.startsWith("--manyfold-waypoint="));
const waypointValues = waypointArg?.slice("--manyfold-waypoint=".length).split(",").map(value => value.trim() ? Number(value) : NaN);
if (waypointValues && (waypointValues.length !== 4 || waypointValues.some(value => !Number.isFinite(value))
    || waypointValues.slice(0, 3).some(value => Math.abs(value) > 10_000) || Math.abs(waypointValues[3]) > Math.PI)) {
  throw new Error("Manyfold waypoint requires X,Y,Z metres and a yaw in radians");
}
const requested = args.filter(arg => !arg.startsWith("--seed=") && arg !== "--deep" && arg !== waypointArg);
const seedArgs = args.filter(arg => arg.startsWith("--seed="));
const seeds = [...new Set(seedArgs.map(arg => /^--seed=\d+$/.test(arg) ? Number(arg.slice(7)) : NaN))];
if (!seeds.length) seeds.push(74);
if (seeds.length > 4 || seeds.some(seed => !Number.isInteger(seed) || seed < 0 || seed > 0xffffffff)) {
  throw new Error("Choose one to four uint32 seeds");
}
const worlds = requested.length ? [...new Set(requested)] : deep ? defaults.slice(1) : defaults;
if (worlds.includes("--help")) {
  console.log("node tools/axiom-dev/exploration-review-cli.mjs [--deep] [--seed=N ...] [torch|playtest-world ...]");
  process.exit(0);
}
if (worlds.some(world => world !== "torch" && !playtestWorlds.includes(world))) {
  throw new Error("Unknown review world");
}

const request = async payload => (await engineRequest(payload)).data;
async function observe(payload) {
  try {
    return await request(payload);
  } catch (error) {
    if (!game.status().running || !error.message.startsWith("No game reply yet")) throw error;
    return request(payload);
  }
}
const inspect = () => observe({ op: "inspect", sections: ["world", "player", "location", "look"] });
const remember = row => console.log(JSON.stringify(row));
// The native enemy report also puts village residents and vehicles in the passive group.
const residentAndVehicleKinds = new Set([40, 41, 43, 44, 45]);

async function ready(world) {
  const deadline = Date.now() + (world === "planet" ? 180_000 : 90_000);
  let previous;
  let reason = "waiting for the command bridge";
  while (Date.now() < deadline) {
    const status = game.status();
    if (!status.running) throw new Error("The game exited during startup");
    if (status.ready) {
      try {
        const observation = await inspect();
        const feet = observation.player.feet_m;
        const loaded = observation.location.ready && observation.world.resident_chunks > 0;
        if (loaded && previous && feet.every((value, axis) => Math.abs(value - previous[axis]) < 0.15)) return observation;
        previous = loaded ? feet : undefined;
        reason = "waiting for terrain and feet to settle";
      } catch (error) {
        previous = undefined;
        reason = error.message;
      }
    }
    await delay(750);
  }
  throw new Error("Terrain failed to settle within the startup budget: " + reason);
}

async function capture(name) {
  const result = await request({ op: "capture", name });
  if (result.status !== "written") throw new Error("Native capture stayed pending");
  return result.capture;
}

async function command(line) {
  const result = await request({ op: "command", line });
  if (result.needs_ui) throw new Error("Command requires game window: " + line);
  return result.replies;
}

async function equipTorch() {
  await command("/gamemode creative");
  const replies = await command("/give torch 1");
  const hands = await request({ op: "hands", equip_torch: true });
  if (hands.main_block !== "Torch") throw new Error("Torch equip did not select the torch: " + replies.join(" "));
  return hands;
}

async function torchReview(initial) {
  await equipTorch();
  await request({ op: "time", fraction: 0.52 });
  const position_m = initial.player.feet_m;
  for (const [side, swap] of [["main", false], ["offhand", true]]) {
    const hands = await request({ op: "hands", swap });
    if (hands[side + "_block"] !== "Torch") throw new Error("Torch missing from " + side);
    await request({ op: "camera", position_m, yaw: 0, pitch: -0.32 });
    await delay(650);
    remember({ world: "torch", side, pose: "rest", hands, capture: await capture("torch-" + side + "-rest") });
    await request({ op: "walk", seconds: 4, yaw: 0 });
    await delay(650);
    const motion = await request({ op: "walk" });
    remember({ world: "torch", side, pose: "walking", hands, motion,
      capture: await capture("torch-" + side + "-walking") });
    await finishWalk();
  }
}

async function finishWalk() {
  const deadline = Date.now() + 15_000;
  for (let attempt = 0; attempt < 20 && Date.now() < deadline; attempt++) {
    const walk = await observe({ op: "walk" });
    if (walk.status !== "walking") return walk;
    await delay(750);
  }
  throw new Error("Walk did not report completion within its budget");
}

async function checkpoint(world, label, walk, takeImage = false) {
  const observation = await inspect();
  const { enemies } = await observe({ op: "enemies", radius_m: 64 });
  const passive = enemies.filter(enemy => enemy.passive);
  const wildlife = passive.filter(enemy => !residentAndVehicleKinds.has(enemy.kind));
  const visibleRange = wildlife.filter(enemy => enemy.distance_m <= 28);
  let image;
  let captureError;
  if (takeImage) {
    try {
      image = await capture(world + "-" + label);
    } catch (error) {
      captureError = error.message;
    }
  }
  remember({ world, label, walk, seed: observation.world.seed, kind: observation.world.kind, generator: observation.world.generator,
    feet_m: observation.player.feet_m,
    grounded: observation.player.grounded, underwater: observation.player.underwater,
    health: observation.player.health,
    place: observation.location.name, flora: observation.location.flora, water: observation.location.water,
    look: observation.look?.block, wildlife: [...new Set(wildlife.map(enemy => enemy.name))],
    wildlife_count_28m: visibleRange.length, wildlife_count_64m: wildlife.length,
    other_passive_64m: passive.length - wildlife.length,
    foes_count_64m: enemies.length - passive.length, capture: image, capture_error: captureError });
  return observation;
}

async function explore(world, initial, prefix = "", prepare = true) {
  if (prepare && ["lightless", "gilded", "manyfold", "hall", "nether"].includes(world)) await equipTorch();
  await request({ op: "time", fraction: 0.52 });
  await command("/gamemode survival");
  await delay(1100);
  await checkpoint(world, prefix + "arrival", undefined, true);
  let heading = initial.player.yaw;
  const detours = [Math.PI / 2, -Math.PI / 2, Math.PI];
  // A long blind leg walks off Highfold's 30 m arrival island. Sample
  // around the island before comparing resident ecology there.
  const legSeconds = world === "highfold" ? 2.2 : 6;
  const galleryExit = deep && world === "lightless" ? initial.world.gallery_exit_m : undefined;
  let detour = 0;
  let stuck = 0;
  const legs = deep ? 10 : 4;
  const attempts = new Set();
  let current = initial.player.feet_m;
  let reached = 0;
  const guarded = deep && ["nether", "highfold", "lightless"].includes(world)
    && (await request({ op: "describe", system: "engine" })).walk?.avoid_hazards;
  for (let index = 0; index < legs; index++) {
    if (deep && world === "hall" && index === 1 && current[2] > 26 && current[2] < 34) {
      // The authored court leads west to the foundry, east to the cistern.
      heading = initial.world.seed % 2 ? -Math.PI / 2 : Math.PI / 2;
      detour = 0;
    }
    if (galleryExit && current[0] >= 26 && current[0] < galleryExit[0] && !detour) {
      heading = Math.atan2(galleryExit[0] - current[0], current[2] - galleryExit[2]);
    }
    const desired = heading + (detour ? detours[detour - 1] : 0);
    const yaw = Math.atan2(Math.sin(desired), Math.cos(desired));
    const direction = (Math.round(yaw * 4 / Math.PI) + 8) % 8;
    const key = current.map(value => Math.round(value / 3)).join(",") + ":" + direction;
    if (attempts.has(key)) {
      await checkpoint(world, prefix + "repeat-stop", { status: "repeated-heading", feet_m: current }, true);
      break;
    }
    attempts.add(key);
    const seconds = deep && world === "hall" && index === 0 ? 4.65
      : galleryExit && index === 0 ? 5.1 : legSeconds;
    await request({ op: "walk", seconds, yaw, jump: detour > 0, ...(guarded ? { avoid_hazards: true } : {}) });
    const walk = await finishWalk();
    stuck = walk.advance_m < 1.5 ? stuck + 1 : 0;
    const feet = walk.feet_m ?? current;
    current = feet;
    reached = Math.max(reached, Math.hypot(...feet.map((value, axis) => value - initial.player.feet_m[axis])));
    const stop = walk.status === "dead" || walk.status === "idle" || stuck >= 3;
    const observed = await checkpoint(world, prefix + "leg-" + (index + 1), walk,
      stop || index === legs - 1 || deep && index === 3);
    if (stop || observed.player.health <= 0) break;
    if (detour && walk.advance_m >= 1.5) {
      heading = yaw;
      detour = 0;
    }
    if (walk.status === "stalled" || walk.status === "hazard" || stuck) detour = Math.min(detour + 1, detours.length);
    else if (world === "highfold") heading += Math.PI / 2;
    else if (deep && index % 3 === 2 && !observed.look?.solid) heading += 0.45;
  }
  return reached;
}

async function highfoldIsland() {
  // The islands are disconnected. Use generated surface data to select one
  // separate landing and explicitly record the camera transfer.
  for (const radius_m of [58, 86, 115, 150]) {
    const { sites } = await observe({ op: "survey", radius_m });
    const target = sites.slice(1).find(site => site.biome !== "Coast" && site.surface_m[1] > 45);
    if (target) return target;
  }
}

async function manyfoldWaypoint(start, generator) {
  // The supported large shell is centred on Y=224, and gravity points outward.
  if (generator < 107) return;
  const { enemies } = await observe({ op: "enemies", radius_m: 64 });
  const options = enemies.filter(actor => !actor.passive
    && Math.hypot(...actor.position_m.map((value, axis) => value - start[axis])) >= 32).slice(0, 3);
  const block = position => observe({ op: "probe", position: position.map(Math.floor) });
  for (const { position_m: [x, y, z] } of options) {
    const radialY = y - 224;
    const radius = Math.hypot(x, radialY);
    if (radius < 1) continue;
    const up = [-x / radius, -radialY / radius];
    for (const offset of [-4, 4]) {
      const body = [[x, y, z + offset], [x + up[0], y + up[1], z + offset]];
      if ((await block(body[0])).block !== "Air" || (await block(body[1])).block !== "Air") continue;
      const { block: floor } = await block([x - up[0] * 0.75, y - up[1] * 0.75, z + offset]);
      if (!["Air", "Lava", "Water"].includes(floor)) return { surface_m: body[0], heading: offset < 0 ? 0 : Math.PI };
    }
  }
}

for (const [seed, world] of seeds.flatMap(seed => worlds.map(world => [seed, world]))) {
  try {
    // The active portal Nether uses HELL_BIOME_GENERATOR; standalone Nether keeps the legacy terrain.
    const generator = world === "nether" ? 159 : undefined;
    const launch = startEngineSession({ world: world === "torch" ? "superflat" : world,
      seed, scale: 1, view: world === "planet" ? 12 : 6, generator });
    const initial = await ready(world);
    remember({ world, seed, run: launch.run, generator: initial.world.generator });
    if (world === "torch") await torchReview(initial);
    else {
      const island = deep && world === "highfold" ? await highfoldIsland() : undefined;
      const reached = await explore(world, initial);
      const alive = (island || deep && world === "manyfold" && reached < 32) && (await inspect()).player.health > 0;
      const specified = world === "manyfold" && waypointValues
        ? { surface_m: waypointValues.slice(0, 3), heading: waypointValues[3], source: "supplied" } : undefined;
      const waypoint = alive && (island ?? specified ?? await manyfoldWaypoint(initial.player.feet_m, initial.world.generator));
      if (alive && !waypoint) remember({ world, seed, stage: "waypoint-unavailable" });
      if (waypoint) {
        await command("/gamemode creative");
        await request({ op: "camera", position_m: waypoint.surface_m, yaw: waypoint.heading ?? 0, pitch: -0.12 });
        const landing = await ready(world);
        remember({ world, seed, stage: "camera-transfer", target: waypoint, feet_m: landing.player.feet_m });
        await explore(world, landing, world === "highfold" ? "island-" : "sector-", false);
      }
    }
  } catch (error) {
    console.error(JSON.stringify({ world, seed, error: error.message, logs: game.status().logs.slice(-5).map(log => log.message) }));
    process.exitCode = 1;
  } finally {
    if (game.status().running) {
      try {
        await game.closeExperiment();
      } catch (error) {
        console.error(JSON.stringify({ world, error: error.message, stage: "closing" }));
        process.exitCode = 1;
        break;
      }
    }
  }
}
