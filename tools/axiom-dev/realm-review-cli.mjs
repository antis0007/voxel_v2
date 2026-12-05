// Capture the same spawn views across builds through the native workbench.
import { setTimeout as delay } from "node:timers/promises";
import { engineRequest, startEngineSession } from "./engine-service.mjs";
import * as game from "./game.mjs";
import { playtestWorlds } from "./playtest-worlds.mjs";

const requested = process.argv.slice(2);
const worlds = requested.length ? requested : [
  "hills", "gloaming", "highfold", "gilded", "lightless", "nether", "manyfold", "hall",
];

async function waitForWorld() {
  const deadline = Date.now() + 180_000;
  let reason = "Waiting for local terrain";
  let previous;
  while (Date.now() < deadline) {
    const state = game.status();
    if (!state.running) throw new Error(state.logs.slice(-5).map(log => log.message).join("\n"));
    if (state.ready) {
      try {
        const { data } = await engineRequest({ op: "inspect", sections: ["world", "player", "location"] });
        const position = data.player.feet_m.join(",");
        if (data.location.ready && data.world.resident_chunks > 0) {
          if (previous === position) return data;
          previous = position;
        } else {
          previous = undefined;
        }
      } catch (error) {
        reason = error.message;
        previous = undefined;
      }
    }
    await delay(750);
  }
  throw new Error("World did not become ready within three minutes. " + reason);
}

if (requested.length === 1 && requested[0] === "--help") {
  console.log("node tools/axiom-dev/realm-review-cli.mjs [world ...]\nSet AXIOM_DEV_EXE to select a built executable. Emits one JSON record per completed capture.");
  process.exit(0);
}

if (worlds.some(world => !playtestWorlds.includes(world))) {
  throw new Error("Use workbench world names, for example: realm-review-cli.mjs gloaming highfold");
}

for (const world of worlds) {
  try {
    const { run } = startEngineSession({ world, seed: 74, scale: 1, view: 12 });
    const { player } = await waitForWorld();
    const views = [
      { name: "spawn", position_m: player.feet_m, yaw: 0, pitch: 0 },
      { name: "reverse", position_m: player.feet_m, yaw: Math.PI, pitch: 0 },
    ];
    const [x, y, z] = player.feet_m;
    if (world === "gloaming") views.push({ name: "lookout", position_m: [x, y + 7, z], yaw: 0, pitch: -0.20 });
    if (world === "highfold") views.push({ name: "lookout", position_m: [x, y + 16, z], yaw: 0, pitch: -0.36 });
    for (const { name, ...pose } of views) {
      if (name === "lookout") await engineRequest({ op: "command", line: "/gamemode spectator" });
      await engineRequest({ op: "time", fraction: 0.68 });
      await engineRequest({ op: "camera", ...pose });
      await delay(1200);
      const { data: observation } = await engineRequest({ op: "inspect", sections: ["world", "player", "look"] });
      if (observation.player.feet_m.some((coordinate, axis) => Math.abs(coordinate - pose.position_m[axis]) > 0.3)) {
        throw new Error("Camera moved before the " + name + " capture");
      }
      const { data } = await engineRequest({ op: "capture", name: world + "-" + name });
      if (data.status !== "written") throw new Error("Native capture stayed pending");
      console.log(JSON.stringify({ world, view: name, run, observation, capture: data.capture }));
    }
  } catch (error) {
    console.error(JSON.stringify({ world, error: error.message, logs: game.status().logs.slice(-4).map(log => log.message) }));
    process.exitCode = 1;
  } finally {
    if (game.status().running) await game.closeExperiment();
  }
}
