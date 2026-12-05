# Axiom Dev as an Editor: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Axiom Dev becomes the place where the game is built: you see the running world, change a value, a table or a shader, and see the result in seconds, with the agent swarm and an AI partner working in the same window.

**Architecture:** One local server (`tools/axiom-dev/server.mjs`, port 43170) stays the only front door. The running game stays a child process driven over its existing stdin protocol (`--axiom-dev-stdin`, ops in `crates/app/src/dev_panel/engine.rs`). The swarm supervisor stays its own process, but the panel reads and controls it natively through the existing proxy instead of showing it in an iframe. A new default tab, **Edit**, holds a live viewport, an outline, an inspector, a content browser and a console. A second new tab, **Look**, runs picture work: poses, references, live shader edits and before/after pairs waiting for the owner's verdict.

**Tech Stack:** Plain ES modules and CSS served as-is (no framework, no build step: keep it), Node 22, the Rust engine ops, Python for image measures (`scripts/look_check.py` already exists).

**Status:** approved by the owner on 2026-11-28. Tests are not approved; none are added unless the owner says so.

**Source of this plan:** owner direction 2026-11-28 ("a web interface separated from the swarm", "the node view is a neat gimmick but not usable for real development", "make the sky, autonomous visual and artistic self improvement and live shader work with AI much better") and a read-only audit of the tool the same day.

## What the audit found

- The panel never talks to the swarm except through an iframe tab. The header and the Live work dock showed nothing about it. *(Fixed 2026-11-28: header chip and a swarm section in the dock.)*
- One unreadable record file made the status call fail on every 3 s poll, so the header read "Connection lost" even with the server up. *(Fixed 2026-11-28: a damaged record is reported as its own state.)*
- There is no live view of the game. The only picture is an on-demand screenshot.
- A playtest can be started but not stopped from the panel.
- The engine can move the camera, reload shaders and reload three content tables, but nothing in the panel calls any of these.
- A session only reads shaders from the working tree if the server process happened to be started with an environment variable. *(Fixed 2026-11-28: session option `"shaders": "live"`; CLI commands `shader` and `look`.)*
- The Graph tab's reference map is read-only; it shows relations but edits nothing.
- A look check exists (`scripts/look_check.py`, `tools/axiom-dev/swarm-look.mjs`): fixed scenes, two captures, a difference above noise raises a row with before, after and heat map. It detects that the picture moved. It does not help make the picture better.

## Global Constraints

- No framework and no build step. New UI is ES modules in `tools/axiom-dev/`, using the existing `node()` / `el()` helpers and CSS files.
- One front door: nothing new listens on a port. New server routes go in `server.mjs` behind the existing session-token check.
- Engine ops are added to the `Request` enum in `crates/app/src/dev_panel/engine.rs` with serde tags, reply shape unchanged. Review and capture fixtures do not go into shipping modules.
- No new `env::var` configuration in the engine. The session JSON carries options.
- A look is never landed by a model. Models propose, measure and filter; the owner accepts or rejects from an image pair. This is the rule `swarm-look.mjs` already states and it stays.
- Hard picture rules from the owner are machine checks, not opinions: no posterised bands, no hue shift in sky or cloud colour, no blown-out exposure. A candidate that fails one never reaches the owner.
- Shader experiments run from a private copy of the shader folder, never by editing the working tree in place: a half-edited shader in the tree stops every other session at startup.
- Tests: none are added unless the owner approves them with this plan. Each task ends with something run and looked at.
- Player-visible text follows `crates/app/src/egui_ui/UI_RULES.md`; this plan adds none (the panel is a dev tool).

## Review Focus

1. Game not running: every Edit and Look control must say so and offer Start, never spin or throw.
2. Two browser windows on one panel: both show the same session; a camera move in one does not fight the other (last write wins, both refresh).
3. A shader that fails to compile: the old pipeline keeps drawing, the error text appears in the console with file and line, and the experiment is marked failed, not captured.
4. The swarm is paused, stopped or restarting: the swarm panel shows that state and its controls stay usable; the rest of the panel is unaffected.
5. A capture that never finishes (GPU busy with a peer's review): the viewport shows the last good frame with its age, not a blank.

---

### Task 1: Edit tab with a live viewport and play controls

**Files:**
- Create: `tools/axiom-dev/edit-view.mjs`, `tools/axiom-dev/edit-view.css`
- Modify: `tools/axiom-dev/index.html` (tab button, panel container), `tools/axiom-dev/app.mjs` (tab order, default tab), `tools/axiom-dev/server.mjs` (routes), `tools/axiom-dev/game.mjs` (stop), `tools/axiom-dev/engine-service.mjs`
- Modify: `crates/app/src/dev_panel/engine.rs` (op `frame`)

**Interfaces:**
- Engine op `{"op":"frame","max_width":640}` → writes `captures/_live.jpg` (overwritten in place through a temporary file) and replies `{"frame":"<path>","seq":<n>,"width":..,"height":..}`. It reuses the capture path at reduced size; it never queues more than one pending frame.
- Server: `GET /api/frame?after=<seq>` (long-poll up to 2 s, returns the JPEG with header `X-Frame-Seq`), `POST /api/stop` (stops an ordinary playtest; today only disposable sessions can be closed).
- Client: `mountEdit(host)`; viewport element requests frames in a loop while the tab is visible and the game is ready, at most 5 per second.

- [ ] **Step 1:** Add the `frame` op and the two routes. Run a session, call `/api/frame` twice, confirm the sequence number rises and the image changes when the camera turns.
- [ ] **Step 2:** Build the Edit tab layout: viewport centre, outline left, inspector right, console bottom; splitters remember their sizes like the Live work dock does.
- [ ] **Step 3:** Toolbar: Start (world, seed, scale, shaders live), Stop, Capture, time-of-day slider (`command time set`), weather (`command weather`), game mode. Each is one existing op or command.
- [ ] **Step 4:** Mouse in the viewport: drag turns the camera, wheel moves along the view, WASD moves while the viewport has focus. All through the existing `camera` op, throttled to 10 per second. The session is put in spectator mode on first drag, with a notice.
- [ ] **Step 5:** Make Edit the default tab. Catalog, Workspace, Playtest stay; Graph is renamed "Reference map" and moves after Backlog.
- [ ] **Step 6:** Run it; fly from the ground to above the clouds using only the viewport. Report frame rate seen and any stall.

Expected and acceptable: 2 to 5 frames per second. This is an editor preview, not the game. If the measured rate is below 2, stop and report before building on it (the next option is sharing the game's own window, which is a different task).

### Task 2: Inspector that edits and hot-reloads

**Files:**
- Create: `tools/axiom-dev/edit-inspector.mjs`
- Modify: `crates/app/src/dev_panel/engine.rs` (`ReloadTable` covers more tables), the content crate loaders it calls
- Modify: `tools/axiom-dev/game.mjs` (sessions get the asset dev directory the same opt-in way as shaders)

**Interfaces:**
- Engine: `reload_table` accepts every table that has a loader able to swap at run time. Step 1 produces the list; tables that cannot swap safely (save-coupled ones) are refused with the reason.
- Client: selecting a file in the content browser or a thing in the outline shows its fields (the existing `inspector.mjs` field view); Save writes through the existing `/api/save`, then calls `reload_table`, then shows "live" or the engine's error.

- [ ] **Step 1:** List every `assets/*.ron` table with: loader, whether a running world can swap it, and why not when not. Write the list into the tool's `ENGINE_WORKBENCH.md`.
- [ ] **Step 2:** Extend `reload_table` to the swappable ones. Keep the old table on any error.
- [ ] **Step 3:** Wire Save → reload → status in the inspector. Tuning fields from the existing `describe` and `tune` ops appear in the same inspector with sliders and their bounds.
- [ ] **Step 4:** Change one value in a swappable table with the game running; see it take effect without restart. Report which tables were tried.

### Task 3: Outline, content browser and console

**Files:**
- Create: `tools/axiom-dev/edit-outline.mjs`, `tools/axiom-dev/edit-console.mjs`
- Modify: `tools/axiom-dev/edit-view.mjs`

- [ ] **Step 1: Outline.** A tree of what the running world holds, from existing read ops: world and its systems switches (`systems`), star-system bodies (`bodies`), megastructure contacts, nearby sites and machines (`machines`, `survey`), enemies. Selecting an item shows it in the inspector; double-click moves the camera there.
- [ ] **Step 2: Content browser.** The existing file list (`/api/files`) as a tree with search, opening files in the inspector or the Workspace editor. The reference map becomes a "show relations" button on a selected asset, opening the map focused on it.
- [ ] **Step 3: Console.** The game log (already served by `/api/game`, last 120 lines), shader reload results, engine replies to the last ops, with a command line that sends `command <line>`.
- [ ] **Step 4:** Run it: find a machine in the outline, jump to it, change its recipe table, see the log line.

### Task 4: Swarm inside the panel

**Files:**
- Create: `tools/axiom-dev/swarm-panel.mjs`
- Modify: `tools/axiom-dev/app.mjs` (the Swarm tab mounts the module instead of the iframe; the old board stays reachable as "classic")

- [ ] **Step 1:** Native board from `/swarm/state` and `/swarm/events`: workers with their live activity, queue with pin, unpin, park and retry buttons (existing `/swarm/ctl/*`), results with status, and the settings the supervisor accepts (`/ctl/set`, including the two Google model slots added 2026-11-28).
- [ ] **Step 2:** Each result row links to its diff (`/swarm/diff/<id>`), its log, and, when it has them, its look-check images.
- [ ] **Step 3:** "New row" form: label, area, notes, files. It posts to a new server route that calls `appendInitiativeRows`, and shows the feeder's refusal reason when a row is refused (today a refused row vanishes silently).
- [ ] **Step 4:** Run it: pin a row and park it from the panel; confirm in the supervisor's event list.

### Task 5: Look tab — poses, references and live shader experiments

**Files:**
- Create: `tools/axiom-dev/look-view.mjs`, `tools/axiom-dev/look-service.mjs`, `tools/axiom-dev/look-measures.py`
- Create: `assets/dev/look_poses.ron` is **not** used (dev data does not go in shipped assets); poses live in `tools/axiom-dev/look/poses.json`
- Modify: `tools/axiom-dev/server.mjs` (routes), `tools/axiom-dev/game.mjs` (a session may name a private shader directory under `target/axiom-dev/look/`)

**Interfaces:**
- Pose: `{id, world, seed, position_m, yaw, pitch, time, weather, note}`. A starter set is written for the sky: zenith, sun at 5, 20 and 60 degrees, anti-sun horizon, dusk and dawn, overcast, storm, high altitude, orbit, plus the megastructure reveal poses.
- Experiment: a private copy of the shader folder (`target/axiom-dev/look/<id>/shaders`), a list of edits, and per pose a before image, an after image and the measures.
- Routes: `POST /api/look/experiment` (create from the tree), `POST /api/look/experiment/<id>/apply` (reload from its folder, capture every selected pose), `POST /api/look/experiment/<id>/verdict` (`keep` or `reject`, with a note), `POST /api/look/experiment/<id>/promote` (copy its shaders into the working tree; only after `keep`).

- [ ] **Step 1: Pose runner.** For one pose: set time, weather and camera, wait for the frame to settle, capture. Run the starter set and build one contact sheet. Report how long the set takes.
- [ ] **Step 2: Measures** (`look-measures.py`, read-only on images): luminance histogram and clipped share; banding score (count of long constant runs in the smoothed sky gradient); hue of the sky along a vertical strip and along the day, to flag a hue shift between before and after; a noise-aware difference map (the method `look_check.py` already uses). Each measure prints a number and a pass or fail against the owner's rules.
- [ ] **Step 3: Experiments.** Create, edit files in the private folder, apply, see before and after for every pose side by side with a slider, with the measures beside them.
- [ ] **Step 4: Reference board.** The owner's sky photographs (`assets/source/reference`) shown beside the matching pose (matched by sun height and cover, chosen by hand once and stored with the pose).
- [ ] **Step 5: Verdict queue.** Experiments that pass every hard rule wait in a queue; the owner sees pairs and presses keep or reject with an optional note. Promote is enabled only on keep.
- [ ] **Step 6:** Run one experiment end to end on a harmless change (a cloud brightness constant), reject it, and confirm the working tree is untouched.

### Task 6: AI partner for shaders and autonomous look proposals

**Files:**
- Create: `tools/axiom-dev/look-agent.mjs`
- Modify: `tools/axiom-dev/look-view.mjs` (chat column), `tools/axiom-dev/agent-runner.mjs` (a look lane with a fixed tool contract)

**Interfaces:**
- The look agent may: read shader files, edit files inside one experiment folder, call apply, read the measures and view the contact sheets. It may not edit the working tree, promote, or record a verdict.
- Brief given to it for each run: the owner's goal in their words, the hard rules, the pose set, the reference images for those poses, and the notes from the last 20 verdicts (kept and rejected, with the owner's reasons).

- [ ] **Step 1: Pairing.** A chat column in the Look tab. The owner says what they want ("softer cloud edges at dusk"); the agent makes one experiment, applies it, and replies with the pair and the measures. Each further message refines the same experiment.
- [ ] **Step 2: Compile loop.** A shader error from the reload goes straight back to the agent with file and line; it fixes and reapplies, at most five times, then stops and reports.
- [ ] **Step 3: Autonomous proposals.** A background lane that, when the GPU is free and the queue holds fewer than five waiting experiments, picks the pose whose measures are worst against the references, proposes one change, and queues it only if every hard rule passes on every pose. It never promotes.
- [ ] **Step 4: Learning from verdicts.** Every verdict and note is appended to `tools/axiom-dev/look/verdicts.jsonl`. The brief always carries the recent ones. A weekly summary lists what the owner tends to keep and reject, for the owner to read and correct.
- [ ] **Step 5:** Run one paired session and let the autonomous lane produce three proposals. Report how many passed the hard rules and what the owner decided.

What this deliberately does not do: score beauty. The measures enforce the owner's stated rules and catch regressions; taste stays with the owner, and the loop's job is to bring good candidates to that decision quickly and remember the answers.

---

## Order

1. Task 1 (viewport) and Task 4 (swarm panel) are independent and come first: together they answer both of the owner's complaints.
2. Task 5 steps 1 and 2 (pose runner and measures) next: they are the base of all picture work and are useful from the command line before any UI exists.
3. Tasks 2 and 3 (inspector, outline, console).
4. Task 5 steps 3 to 6, then Task 6.

Engine-side pieces (ops `frame`, wider `reload_table`) are swarm rows: they are observable in the running engine. Panel modules are built in the main session: the swarm refuses rows whose files are all tools or documents, and a UI must be looked at.

## Already done on 2026-11-28 (not tasks)

- Swarm chip in the header; swarm workers, queue, spend and usage in the Live work dock (`forge-shell.mjs`).
- A damaged parity record no longer fails the whole status call (`parity-work.mjs`).
- Session option `"shaders": "live"`; CLI `shader` (reload and report the compile result) and `look <name>` (reload, then capture) in `engine-cli.mjs`.
- `/ctl/set` on the supervisor accepts the two Google model slots (`swarm.mjs`).
