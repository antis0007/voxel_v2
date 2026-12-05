#!/usr/bin/env python3
"""Identity bench: does each biome read as its own place? Fixed poses, fixed light, numbers and a contact sheet.

    python -I scripts/identity_bench.py survey  [--exe path] [--seed N]
    python -I scripts/identity_bench.py capture [--exe path] [--seed N] [--conditions noon,golden,overcast]
                                                [--biomes "Desert,Meadow"] [--force]
    python -I scripts/identity_bench.py measure [--seed N] [--threshold 12]
    python -I scripts/identity_bench.py sheet   [--seed N]
    python -I scripts/identity_bench.py run     [all of the above, in order; same options]
    every command but survey also takes [--pose vista|ground]; outputs are named by pose

Phase 0 of docs/superpowers/specs/2026-11-30-biome-identity-traversal-design.md (section 7.4). Tools only: it uses
flags the game already has and changes nothing in the game.

survey   runs `--terrain-survey` on the Hills world and keeps one point per biome: the first grass turf point the
         survey lists (so the view shows the biome floor, not a site or a bank), else the biome's nearest column.
--pose   vista (default): 60 m south of the point, 30 m up, looking north and down, above the canopy, the biome
         as a place. ground: 28 m south, 6 m up, the floor at walking height (trees can block it).
capture  one still per biome and condition through the fixed-pose review path (`--benchmark-terrain-camera`,
         `--benchmark-review-time`, `--benchmark-weather`, static motion). Existing stills are kept unless
         --force, so a stopped run resumes. The exe is copied first, so a peer's build cannot replace it mid-run,
         and one save directory is kept across runs so the pipeline cache survives (a fresh one recompiles for
         about 30 s every launch). The player's own save folder and play log are never touched.
measure  per still: median ground and sky colour in CIELAB, ground chroma, value spread and texture density,
         plus the owner's hard picture rules from tools/axiom-dev/look-measures.py (exposure, banding). Per
         condition: each biome's nearest neighbour by ground colour distance (CIE76 delta E of the medians).
         Pairs closer than --threshold read as the same place at a glance. Prints one `[identity-json]` line.
sheet    a contact sheet: one row per biome, one column per condition, nearest-neighbour distance on each cell.

The numbers say whether biomes differ and whether a hard rule broke. They do not say a biome looks good; the
owner judges that from the sheet. The held item (right of the lower frame) is masked out of the ground measure.
Needs a GPU and a desktop session, like look_check.
"""
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_EXE = ROOT / "target" / "release-fast" / "minecraft_style_voxel_prototype.exe"
DEFAULT_SEED = 2738958700
STATE_ROOT = ROOT / "target" / "axiom-dev" / "identity"
# Review clock: sun height is sin((t - 0.25) * tau) * 0.972, so 0.5 is noon and 0.725 has the sun about 10 degrees
# up in the west. The camera looks north, so golden light comes from the left.
CONDITIONS = {
    "noon": ("0.5", "clear"),
    "golden": ("0.725", "clear"),
    "overcast": ("0.5", "overcast"),
}
# Camera poses relative to the surveyed point; the camera stands south of it and looks north.
# vista: the biome as a place, seen from above its trees (the "readable at 500 m" view, and clear of canopy).
# ground: the biome floor at walking height. Regions are fixed shares of the frame height for that pose: ground from
# `ground_from` down, sky above `sky_to`. Texture-based horizon finding missed smooth ground at low sun and overcast.
POSES = {
    "vista": {"back_m": 60.0, "clearance_m": 30.0, "pitch": -0.30, "ground_from": 0.45, "sky_to": 0.10},
    "ground": {"back_m": 28.0, "clearance_m": 6.0, "pitch": -0.10, "ground_from": 0.62, "sky_to": 0.15},
}
DEFAULT_POSE = "vista"
SHOT = 2            # third periodic capture, about 10 s into measuring, as look_check takes it
RUN_TIMEOUT_S = 300
VIEWMODEL = (0.68, 0.55)   # mask x beyond this share of the width, below this share of the height
THUMB = (320, 180)
DEFAULT_THRESHOLD = 12.0

SURVEY_POINT = re.compile(r"^\[terrain-survey\] (?P<name>[^:]+?): x=(?P<x>-?\d+) z=(?P<z>-?\d+) height_m=(?P<h>-?[\d.]+)")
SURVEY_TURF = re.compile(r"^\[terrain-survey\] (?P<name>.+?) turf: (?P<points>.*)$")


def look_measures():
    """The picture rules live in look-measures.py; loaded by path so there is one copy of each rule."""
    spec = importlib.util.spec_from_file_location("look_measures", ROOT / "tools" / "axiom-dev" / "look-measures.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def option(args, flag, default=None):
    return args[args.index(flag) + 1] if flag in args and args.index(flag) + 1 < len(args) else default


def state_dir(seed):
    return STATE_ROOT / str(seed)


def slug(name):
    return re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")


def run_game(exe, args, save_dir, capture_dir=None, timeout=RUN_TIMEOUT_S):
    env = dict(os.environ, VOXEL_SAVE_DIR=str(save_dir))
    if capture_dir:
        env["VOXEL_CAPTURE_DIR"] = str(capture_dir)
    try:
        done = subprocess.run([str(exe), *args], cwd=ROOT, env=env, capture_output=True, text=True,
                              errors="replace", timeout=timeout)
    except subprocess.TimeoutExpired:
        return None, f"no exit within {timeout} s"
    except OSError as error:
        return None, f"cannot start {exe}: {error}"
    return done.stdout, None


def staged_exe(exe, state):
    """Copy the exe beside the state so a peer's rebuild cannot swap it mid-run; record what was copied."""
    exe = Path(exe)
    if not exe.exists():
        raise SystemExit(f"no exe at {exe}")
    target = state / "bench.exe"
    stat = exe.stat()
    stamp = {"source": str(exe), "mtime": stat.st_mtime, "size": stat.st_size}
    record = state / "exe.json"
    if not target.exists() or not record.exists() or json.loads(record.read_text()) != stamp:
        state.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(exe, target)
        record.write_text(json.dumps(stamp))
    return target


def survey(exe, seed):
    state = state_dir(seed)
    bench = staged_exe(exe, state)
    out, error = run_game(bench, ["--benchmark-world=hills", f"--benchmark-seed={seed}", "--terrain-survey"],
                          state / "save", timeout=240)
    if error:
        raise SystemExit(f"survey failed: {error}")
    nearest, turf = {}, {}
    for line in out.splitlines():
        if m := SURVEY_TURF.match(line):
            pts = [tuple(int(v) for v in p.split(",")) for p in re.findall(r"\((-?\d+,-?\d+)\)", m["points"])]
            if pts:
                turf[m["name"]] = pts
        elif (m := SURVEY_POINT.match(line)) and m["name"] not in ("Frost hedron", "Toxic hedron", "Shock hedron"):
            nearest[m["name"]] = (int(m["x"]), int(m["z"]))
    if not nearest:
        raise SystemExit("survey printed no biomes; is this exe current?")
    poses = {}
    for name, point in sorted(nearest.items()):
        x, z = turf.get(name, [point])[0]
        poses[name] = {"point": [x, z], "source": "turf" if name in turf else "nearest"}
    (state / "poses.json").write_text(json.dumps({"seed": seed, "world": "hills", "poses": poses}, indent=1))
    print(f"[identity] {len(poses)} biome poses -> {state / 'poses.json'}")
    return poses


def load_poses(seed):
    path = state_dir(seed) / "poses.json"
    if not path.exists():
        raise SystemExit(f"no poses yet; run `survey` first ({path})")
    poses = json.loads(path.read_text())["poses"]
    # Stills from before pose kinds existed were ground stills; keep them under that name.
    for name in poses:
        for cond in CONDITIONS:
            old = state_dir(seed) / "shots" / slug(name) / f"{cond}.png"
            new = shot_path(seed, name, "ground", cond)
            if old.exists() and not new.exists():
                old.rename(new)
    return poses


def shot_path(seed, name, pose, cond):
    return state_dir(seed) / "shots" / slug(name) / f"{pose}-{cond}.png"


def camera(point, pose):
    p = POSES[pose]
    x, z = point
    return f"{x},{z + p['back_m']:g},{p['clearance_m']:g},0,{p['pitch']:g}"


def capture(exe, seed, conditions, biomes, force, pose):
    state = state_dir(seed)
    poses = load_poses(seed)
    bench = staged_exe(exe, state)
    names = [b for b in poses if not biomes or b in biomes]
    failures = []
    for name in names:
        for cond in conditions:
            time_of_day, weather = CONDITIONS[cond]
            out = shot_path(seed, name, pose, cond)
            if out.exists() and not force:
                continue
            scratch = state / "frames"
            shutil.rmtree(scratch, ignore_errors=True)
            scratch.mkdir(parents=True)
            args = ["--benchmark-world=hills", f"--benchmark-seed={seed}", "--benchmark-motion=static",
                    f"--benchmark-terrain-camera={camera(poses[name]['point'], pose)}", f"--benchmark-review-time={time_of_day}",
                    f"--benchmark-weather={weather}", "--benchmark-width=1280", "--benchmark-height=720",
                    "--benchmark-warmup=6", "--benchmark-duration=11", "--benchmark-capture-frames"]
            _, error = run_game(bench, args, state / "save", scratch)
            shots = sorted(scratch.glob("bench-*.png"))
            if error or not shots:
                failures.append(f"{name}/{cond}: {error or 'no capture written'}")
                print(f"[identity] FAIL {name} {cond}: {error or 'no capture written'}", flush=True)
                continue
            pick = scratch / f"bench-{SHOT:03}.png"
            out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(pick if pick.exists() else shots[-1], out)
            print(f"[identity] {name} {pose} {cond} -> {out.relative_to(ROOT)}", flush=True)
    return failures


def ground_mask(shape, pose):
    h, w = shape
    mask = np.zeros((h, w), dtype=bool)
    mask[int(h * POSES[pose]["ground_from"]):, :] = True
    mask[int(h * VIEWMODEL[1]):, int(w * VIEWMODEL[0]):] = False
    return mask


def describe(lm, path, pose):
    rgb = lm.load(path)
    lab = lm.lab_of(rgb)
    y = lm.luma(rgb)
    rows = max(int(y.shape[0] * POSES[pose]["sky_to"]), 1)
    ground = ground_mask(y.shape, pose)
    out = {"exposure": lm.exposure(rgb), "banding": lm.banding(rgb)}
    if ground.sum() < 2000:
        out["ground"] = None
    else:
        g = lab[ground]
        med = np.median(g, axis=0)
        detail = np.abs(np.diff(y, axis=1, prepend=y[:, :1]))[ground]
        out["ground"] = {"lab": [round(float(v), 2) for v in med],
                         "chroma": round(float(np.hypot(med[1], med[2])), 2),
                         "hue_deg": round(float(np.degrees(np.arctan2(med[2], med[1]))) % 360, 1),
                         "value_spread": round(float(np.percentile(g[:, 0], 90) - np.percentile(g[:, 0], 10)), 2),
                         "texture": round(float((detail > 6.0).mean()), 3)}
    sky = lab[:rows].reshape(-1, 3)
    out["sky"] = {"lab": [round(float(v), 2) for v in np.median(sky, axis=0)]} if sky.shape[0] > 2000 else None
    out["pass"] = out["exposure"]["pass"] and out["banding"]["pass"]
    return out


def delta_e(a, b):
    return float(np.linalg.norm(np.asarray(a) - np.asarray(b)))


def measure(seed, threshold, pose):
    lm = look_measures()
    state = state_dir(seed)
    poses = load_poses(seed)
    results = {}
    for name in poses:
        for cond in CONDITIONS:
            path = shot_path(seed, name, pose, cond)
            if path.exists():
                results.setdefault(name, {})[cond] = describe(lm, path, pose)
    summary = {"seed": seed, "pose": pose, "threshold": threshold, "conditions": {}}
    for cond in CONDITIONS:
        have = {n: r[cond]["ground"]["lab"] for n, r in results.items() if cond in r and r[cond]["ground"]}
        near = {}
        for n, lab in have.items():
            others = [(delta_e(lab, o), m) for m, o in have.items() if m != n]
            if others:
                d, m = min(others)
                near[n] = {"nearest": m, "delta_e": round(d, 2)}
                results[n][cond]["nearest"] = near[n]
        close = sorted({tuple(sorted((n, v["nearest"]))) + (v["delta_e"],) for n, v in near.items() if v["delta_e"] < threshold},
                       key=lambda t: t[2])
        broken = [n for n, r in results.items() if cond in r and not r[cond]["pass"]]
        if have:
            summary["conditions"][cond] = {
                "biomes": len(have),
                "median_nearest_delta_e": round(float(np.median([v["delta_e"] for v in near.values()])), 2) if near else None,
                "pairs_below_threshold": [[a, b, d] for a, b, d in close],
                "hard_rule_failures": broken,
            }
    (state / f"measures-{pose}.json").write_text(json.dumps({"summary": summary, "biomes": results}, indent=1))
    print("[identity-json] " + json.dumps(summary, separators=(",", ":")))
    return summary


def sheet(seed, pose):
    state = state_dir(seed)
    poses = load_poses(seed)
    measures = state / f"measures-{pose}.json"
    data = json.loads(measures.read_text())["biomes"] if measures.exists() else {}
    conds = [c for c in CONDITIONS if any(shot_path(seed, n, pose, c).exists() for n in poses)]
    names = [n for n in poses if any(shot_path(seed, n, pose, c).exists() for c in conds)]
    if not names:
        raise SystemExit("no stills yet; run `capture` first")
    label_w, head_h, pad = 170, 24, 4
    tw, th = THUMB
    canvas = Image.new("RGB", (label_w + len(conds) * (tw + pad), head_h + len(names) * (th + pad)), (18, 20, 24))
    draw = ImageDraw.Draw(canvas)
    for j, cond in enumerate(conds):
        draw.text((label_w + j * (tw + pad) + 6, 6), cond, fill=(220, 220, 220))
    for i, name in enumerate(names):
        top = head_h + i * (th + pad)
        draw.text((6, top + th // 2 - 6), name, fill=(220, 220, 220))
        for j, cond in enumerate(conds):
            path = shot_path(seed, name, pose, cond)
            left = label_w + j * (tw + pad)
            if not path.exists():
                continue
            canvas.paste(Image.open(path).convert("RGB").resize(THUMB, Image.LANCZOS), (left, top))
            info = data.get(name, {}).get(cond, {})
            near = info.get("nearest")
            text = f"nearest {near['nearest']} dE {near['delta_e']}" if near else ""
            if info and not info.get("pass", True):
                text += "  RULE"
            if text:
                draw.rectangle([left, top + th - 16, left + tw, top + th], fill=(0, 0, 0))
                draw.text((left + 4, top + th - 15), text, fill=(255, 210, 120) if "RULE" in text else (230, 230, 230))
    out = state / f"sheet-{pose}.png"
    canvas.save(out)
    print(f"[identity] contact sheet -> {out}")
    return out


def main(argv):
    if not argv or argv[0] not in ("survey", "capture", "measure", "sheet", "run"):
        print(__doc__)
        return 2
    command, args = argv[0], argv[1:]
    exe = option(args, "--exe", str(DEFAULT_EXE))
    seed = int(option(args, "--seed", DEFAULT_SEED))
    conditions = [c.strip() for c in option(args, "--conditions", ",".join(CONDITIONS)).split(",") if c.strip()]
    unknown = [c for c in conditions if c not in CONDITIONS]
    if unknown:
        raise SystemExit(f"unknown condition: {', '.join(unknown)} (known: {', '.join(CONDITIONS)})")
    biomes = {b.strip() for b in option(args, "--biomes", "").split(",") if b.strip()}
    threshold = float(option(args, "--threshold", DEFAULT_THRESHOLD))
    pose = option(args, "--pose", DEFAULT_POSE)
    if pose not in POSES:
        raise SystemExit(f"unknown pose: {pose} (known: {', '.join(POSES)})")
    failures = []
    if command in ("survey", "run") and (command == "survey" or not (state_dir(seed) / "poses.json").exists()):
        survey(exe, seed)
    if command in ("capture", "run"):
        failures = capture(exe, seed, conditions, biomes, "--force" in args, pose)
    if command in ("measure", "run"):
        measure(seed, threshold, pose)
    if command in ("sheet", "run"):
        sheet(seed, pose)
    if failures:
        print(f"[identity] {len(failures)} capture(s) failed: " + "; ".join(failures))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
