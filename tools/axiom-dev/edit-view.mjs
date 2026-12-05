// Edit tab: a live picture of the running game with play controls. The picture is the engine's own
// downscaled frame, long-polled from /api/frame; every control is one existing engine op or command.
// It is an editor preview at a few frames per second, not the game window.
const token = location.hash.slice(1);
const headers = { "X-Axiom-Session": token };

const h = (tag, props = {}, ...kids) => {
  const element = Object.assign(document.createElement(tag), props);
  element.append(...kids.filter(kid => kid != null && kid !== false));
  return element;
};
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

async function call(route, body) {
  const response = await fetch(route, { method: body === undefined ? "GET" : "POST", signal: AbortSignal.timeout(20000),
    headers: body === undefined ? headers : { ...headers, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body) });
  const reply = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(reply.error || response.statusText);
  return reply;
}
const engine = request => call("/api/engine", request).then(reply => reply.data);
const command = line => engine({ op: "command", line: "/" + line });

const FRAME_MS = 200;      // at most five frames per second
const CAMERA_MS = 100;     // at most ten camera moves per second
const LOOK = 0.004;        // radians per pixel dragged

export function mountEdit(host) {
  let game = { running: false, ready: false }, seq = -1, stamp = 0, shown = 0, rateAt = performance.now(), rate = 0;
  let pose = null, cameraDue = false, cameraBusy = false, flying = false, url = "";
  const keys = new Set();

  const note = h("p", { className: "ev-note", role: "status" });
  const say = text => { note.textContent = text; };
  const guard = action => async () => { try { await action(); } catch (error) { say(error.message); } };

  const world = h("select", { title: "World type for a new session" }, ...["planet", "hills", "superflat"].map(name => h("option", { value: name }, name)));
  const seed = h("input", { type: "number", value: "2738958700", min: "0", max: "4294967295", title: "World seed" });
  const start = h("button", { className: "primary", onclick: guard(async () => {
    say("Starting; a planet takes about a minute to load.");
    await call("/api/engine/start", { world: world.value, seed: Number(seed.value), scale: 1, view: 6, shaders: "live" });
    // A new process starts with its HUD shown, in creative mode.
    pose = null; flying = false; seq = -1; plain.checked = false; mode.value = "creative";
    await poll();
  }) }, "Start");
  const stop = h("button", { onclick: guard(async () => { await call("/api/engine/close", {}); say("Session closed; captures remain."); await poll(); }) }, "Stop");
  const capture = h("button", { onclick: guard(async () => {
    const shot = await engine({ op: "capture", name: "edit-" + Date.now().toString(36) });
    say(shot.status === "written" ? "Saved " + shot.capture : "Capture still pending: " + shot.capture);
  }) }, "Capture");
  const time = h("input", { type: "range", min: "0", max: "24000", step: "100", value: "6000", title: "Time of day: 0 sunrise, 6000 noon, 12000 sunset" });
  const timeLabel = h("span", { className: "ev-dim" }, "6000");
  time.oninput = () => { timeLabel.textContent = time.value; };
  time.onchange = guard(() => command("time set " + time.value));
  const weather = h("select", { title: "Weather preset; the cloud field rebuilds at once" },
    ...["clear", "partly", "overcast", "storm", "winter"].map(name => h("option", { value: name }, name)));
  weather.onchange = guard(() => engine({ op: "weather_set", weather: weather.value }));
  const mode = h("select", { title: "Game mode" }, ...["creative", "spectator", "survival"].map(name => h("option", { value: name }, name)));
  mode.onchange = guard(async () => { await command("gamemode " + mode.value); flying = mode.value === "spectator"; });
  const plain = h("input", { type: "checkbox", title: "Hide the HUD and the first-person hands" });
  plain.onchange = guard(() => engine({ op: "frame_style", hud: !plain.checked, hands: !plain.checked }));
  const controls = [stop, capture, time, weather, mode, plain];

  const image = h("img", { alt: "Live frame of the running game", draggable: false });
  const empty = h("div", { className: "ev-empty" });
  const status = h("span", { className: "ev-dim" });
  const view = h("div", { className: "ev-view", tabIndex: 0, title: "Drag to look, wheel to move along the view, W A S D Space C to fly; Shift moves faster" }, image, empty);

  host.replaceChildren(h("div", { className: "ev" },
    h("div", { className: "ev-bar" },
      h("label", {}, "World ", world), h("label", {}, "Seed ", seed), start, stop, capture,
      h("label", {}, "Time ", time, timeLabel), h("label", {}, "Weather ", weather), h("label", {}, "Mode ", mode),
      h("label", {}, plain, " Plain picture"), status),
    view, note));

  function paint() {
    const live = game.running && game.ready;
    for (const control of controls) control.disabled = !live;
    start.disabled = game.running;
    empty.hidden = live && seq > 0;
    empty.textContent = !game.running ? "No game is running. Choose a world and press Start."
      : !game.ready ? "The game is starting." : "Waiting for the first frame.";
    const age = stamp ? (Date.now() - stamp) / 1000 : 0;
    view.classList.toggle("ev-stale", live && seq > 0 && age > 2);
    status.textContent = seq > 0 ? `frame ${seq} · ${rate.toFixed(1)} per second · ${age.toFixed(1)} s old` : "";
  }

  async function poll() {
    try { const s = await call("/api/game"); game = { running: s.running, ready: s.ready }; }
    catch (error) { game = { running: false, ready: false }; say(error.message); }
    if (!game.running) { seq = -1; stamp = 0; }
    paint();
  }

  const visible = () => !host.hidden && !document.hidden;

  async function frames() {
    for (;;) {
      if (!visible() || !game.running || !game.ready) { await sleep(500); continue; }
      const began = performance.now();
      try {
        const response = await fetch(`/api/frame?after=${seq}&width=960`, { headers, signal: AbortSignal.timeout(8000) });
        if (response.ok) {
          const next = Number(response.headers.get("X-Frame-Seq"));
          const blob = await response.blob();
          if (next !== seq) {
            const old = url;
            url = URL.createObjectURL(blob);
            image.src = url;
            if (old) URL.revokeObjectURL(old);
            seq = next; stamp = Date.now(); shown += 1;
          }
        } else if (response.status !== 403) {
          // A busy GPU or a world still loading: keep the last good frame and say why,
          // unless the game was just stopped, which the empty state already says.
          const reason = (await response.json().catch(() => ({}))).error || response.statusText;
          await poll();
          if (game.running) say(reason);
        }
      } catch (error) { say(error.name === "TimeoutError" ? "The game did not answer in time; showing the last frame." : error.message); }
      const now = performance.now();
      if (now - rateAt >= 2000) { rate = shown * 1000 / (now - rateAt); shown = 0; rateAt = now; }
      paint();
      await sleep(Math.max(0, FRAME_MS - (performance.now() - began)));
    }
  }

  // Camera: the pose is read from the game when an interaction begins, so two windows on one
  // session do not fight; the last write wins and both pictures follow.
  async function grab() {
    const player = (await engine({ op: "inspect", sections: ["player"] })).player;
    pose = { position_m: [...player.feet_m], yaw: player.yaw, pitch: player.pitch };
    if (!flying) {
      await command("gamemode spectator");
      flying = true; mode.value = "spectator";
      say("Switched to spectator so the camera stays where you put it.");
    }
  }
  async function pushCamera() {
    if (cameraBusy || !cameraDue || !pose) return;
    cameraBusy = true; cameraDue = false;
    try { await engine({ op: "camera", position_m: pose.position_m, yaw: pose.yaw, pitch: pose.pitch }); }
    catch (error) { say(error.message); }
    await sleep(CAMERA_MS);
    cameraBusy = false;
    if (cameraDue) pushCamera();
  }
  const moved = () => { cameraDue = true; pushCamera(); };
  function fly(forward, right, up) {
    if (!pose) return;
    const [sy, cy, sp, cp] = [Math.sin(pose.yaw), Math.cos(pose.yaw), Math.sin(pose.pitch), Math.cos(pose.pitch)];
    pose.position_m[0] += forward * sy * cp + right * cy;
    pose.position_m[1] += forward * sp + up;
    pose.position_m[2] += -forward * cy * cp + right * sy;
    moved();
  }

  let drag = null;
  view.onpointerdown = async event => {
    if (!(game.running && game.ready)) return;
    view.focus();
    view.setPointerCapture(event.pointerId);
    drag = { x: event.clientX, y: event.clientY };
    try { await grab(); } catch (error) { say(error.message); drag = null; }
  };
  view.onpointermove = event => {
    if (!drag || !pose) return;
    // The engine takes yaw within one turn either way; keep it wrapped to half a turn.
    const yaw = pose.yaw + (event.clientX - drag.x) * LOOK;
    pose.yaw = Math.atan2(Math.sin(yaw), Math.cos(yaw));
    pose.pitch = Math.max(-1.5, Math.min(1.5, pose.pitch - (event.clientY - drag.y) * LOOK));
    drag = { x: event.clientX, y: event.clientY };
    moved();
  };
  view.onpointerup = view.onpointercancel = () => { drag = null; };
  view.addEventListener("wheel", async event => {
    if (!(game.running && game.ready)) return;
    event.preventDefault();
    try { if (!pose) await grab(); } catch (error) { return say(error.message); }
    fly(-event.deltaY * (event.shiftKey ? 0.5 : 0.05), 0, 0);
  }, { passive: false });
  view.onkeydown = async event => {
    const key = event.key.toLowerCase();
    if (!["w", "a", "s", "d", " ", "c"].includes(key) || !(game.running && game.ready)) return;
    event.preventDefault();
    keys.add(key);
    try { if (!pose) await grab(); } catch (error) { say(error.message); }
  };
  view.onkeyup = event => keys.delete(event.key.toLowerCase());
  view.onblur = () => keys.clear();
  setInterval(() => {
    if (!keys.size || !pose) return;
    const step = keys.has("shift") ? 16 : 2;
    fly((keys.has("w") ? step : 0) - (keys.has("s") ? step : 0), (keys.has("d") ? step : 0) - (keys.has("a") ? step : 0),
      (keys.has(" ") ? step : 0) - (keys.has("c") ? step : 0));
  }, CAMERA_MS);
  view.addEventListener("keydown", event => { if (event.key === "Shift") keys.add("shift"); });
  view.addEventListener("keyup", event => { if (event.key === "Shift") keys.delete("shift"); });

  setInterval(() => { if (visible()) poll(); }, 2000);
  poll();
  frames();
  return { refresh: poll };
}
