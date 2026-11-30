#!/usr/bin/env python3
"""Look check: did the rendered picture move, and by more than the engine's own frame-to-frame noise?

    python -I scripts/look_check.py check [scene...] [--exe path] [--state dir]
    python -I scripts/look_check.py diff a.png b.png [--heat out.png]

`check` captures one still per scene (the static frame_bench scenes: same seed, generator, size, weather and
camera every time), twice with the same exe. The second set gives the noise floor: clouds move, streaming ends
at slightly different frames, and no two captures of this engine are bit-equal. The first set is then compared
with the set the last run accepted. A scene has moved when its difference is clearly above its own noise.
Moved scenes keep three images (before, after, heat map) under <state>/evidence, and the new set becomes the
accepted one, so one change is reported once. Prints one line: `[look-json] {...}`.

The measure is a blurred HyAB distance: both images go to linear light, get a small Gaussian blur (a stand-in
for what the eye resolves at one pixel, so sub-pixel shimmer does not count), then to CIELAB, and each pixel
scores |dL| + sqrt(da^2 + db^2). HyAB is the colour distance FLIP uses; this is not FLIP (no contrast
sensitivity filters, no edge term) and its numbers are not comparable with FLIP's. Reported per scene: mean,
median, 99th percentile, the share of pixels over 5 (a difference a viewer flipping between the two would
see) and, for a change, `hot`: the number of 32-pixel tiles that differ strongly where the noise pair was quiet.
Three ways to move, because three kinds of change hide from each other: the median catches a small shift of
the whole picture (3 % brighter moves every pixel a little and no pixel much), the mean and the share catch a
broad change, and the hot tiles catch a small local one (a 60-pixel patch is 0.3 % of the picture).

Needs a GPU and a desktop session, like the frame bench. No timing is taken, so it does not wait for quiet.
"""
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_STATE = ROOT / "target" / "axiom-dev" / "swarm" / "look"
# Scenes that hold the camera still. Clouds are in two of them and out of one on purpose: the cloud scenes are
# noisy and only show large changes, the cloudless one shows small changes in terrain, light and shadow.
DEFAULT_SCENES = ("hills-static", "hills-no-clouds", "superflat-static", "quarter-static")
SHOT = 2            # third periodic capture: 10 s into measuring, after streaming has settled
DURATION = "--benchmark-duration=11"
VISIBLE = 5.0       # HyAB above this reads as a different pixel
TILE = 32           # tile edge in pixels for the local test
RUN_TIMEOUT_S = 240


def frame_bench():
    """The scene table lives in frame_bench.py; loaded by path so there is one copy of each command line."""
    spec = importlib.util.spec_from_file_location("frame_bench", ROOT / "scripts" / "frame_bench.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules["frame_bench"] = module
    spec.loader.exec_module(module)
    return module


def blur(a, sigma=1.2, radius=3):
    """Separable Gaussian on an (H, W, 3) array; edges repeat."""
    taps = np.exp(-0.5 * (np.arange(-radius, radius + 1) / sigma) ** 2)
    taps /= taps.sum()
    for axis in (0, 1):
        pad = [(0, 0)] * 3
        pad[axis] = (radius, radius)
        p = np.pad(a, pad, mode="edge")
        out = np.zeros_like(a)
        for i, w in enumerate(taps):
            sl = [slice(None)] * 3
            sl[axis] = slice(i, i + a.shape[axis])
            out += w * p[tuple(sl)]
        a = out
    return a


def lab(path):
    rgb = np.asarray(Image.open(path).convert("RGB"), dtype=np.float32) / 255.0
    lin = np.where(rgb <= 0.04045, rgb / 12.92, ((rgb + 0.055) / 1.055) ** 2.4)
    lin = blur(lin)
    m = np.array([[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750], [0.0193339, 0.1191920, 0.9503041]], dtype=np.float32)
    xyz = lin @ m.T / np.array([0.95047, 1.0, 1.08883], dtype=np.float32)
    f = np.where(xyz > 0.008856, np.cbrt(xyz), 7.787 * xyz + 16.0 / 116.0)
    return np.stack([116.0 * f[..., 1] - 16.0, 500.0 * (f[..., 0] - f[..., 1]), 200.0 * (f[..., 1] - f[..., 2])], axis=-1)


def measure(a, b, heat=None):
    """Blurred HyAB between two PNGs: ({mean, med, p99, frac} or {error}, per-tile means or None)."""
    la, lb = lab(a), lab(b)
    if la.shape != lb.shape:
        return {"error": f"sizes differ: {la.shape[1]}x{la.shape[0]} and {lb.shape[1]}x{lb.shape[0]}"}, None
    d = np.abs(la[..., 0] - lb[..., 0]) + np.hypot(la[..., 1] - lb[..., 1], la[..., 2] - lb[..., 2])
    if heat:
        Path(heat).parent.mkdir(parents=True, exist_ok=True)
        level = np.clip(d / 25.0, 0.0, 1.0)
        # Black where equal, through red, to white at a HyAB of 25 and over.
        img = np.stack([np.clip(level * 2, 0, 1), np.clip(level * 2 - 1, 0, 1), np.clip(level * 2 - 1, 0, 1)], axis=-1)
        Image.fromarray((img * 255).astype(np.uint8)).save(heat)
    h, w = d.shape[0] // TILE * TILE, d.shape[1] // TILE * TILE
    tiles = d[:h, :w].reshape(h // TILE, TILE, w // TILE, TILE).mean(axis=(1, 3))
    return {"mean": round(float(d.mean()), 4), "med": round(float(np.median(d)), 4), "p99": round(float(np.percentile(d, 99)), 3),
            "frac": round(float((d > VISIBLE).mean()), 5)}, tiles


def hot_tiles(change_tiles, noise_tiles):
    """Tiles that differ strongly from the accepted still although the two captures of this exe agree there."""
    return int((change_tiles > 3 * noise_tiles + 4.0).sum())


def moved(change, noise):
    """Above the scene's own noise by a clear margin. The constants are a first setting, to be tuned on history."""
    return (change["med"] > 3 * noise["med"] + 0.3 or change["mean"] > 3 * noise["mean"] + 0.25
            or change["frac"] > 3 * noise["frac"] + 0.004 or change.get("hot", 0) >= 3)


def capture(bench, exe, scene, out):
    """One still of a scene into `out` (a .png path). Returns an error string or None."""
    args = [a for a in bench.scene_args()[scene]] + [DURATION, "--benchmark-capture-frames"]
    with tempfile.TemporaryDirectory(prefix="look-check-") as scratch:
        env = dict(os.environ, VOXEL_SAVE_DIR=scratch, VOXEL_CAPTURE_DIR=scratch)
        try:
            subprocess.run([str(exe), *args], cwd=ROOT, env=env, capture_output=True, text=True, errors="replace", timeout=RUN_TIMEOUT_S)
        except subprocess.TimeoutExpired:
            return f"no exit within {RUN_TIMEOUT_S} s"
        except OSError as error:
            return f"cannot start {exe}: {error}"
        shots = sorted(Path(scratch).glob("bench-*.png"))
        if not shots:
            return "the engine wrote no capture"
        # A slow start can lose the last shot; the latest one written is the most settled frame there is.
        pick = Path(scratch) / f"bench-{SHOT:03}.png"
        Path(out).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(pick if pick.exists() else shots[-1], out)
    return None


def check(exe, state, scenes):
    bench = frame_bench()
    unknown = [s for s in scenes if s not in bench.SCENES]
    if unknown:
        return {"ok": False, "note": "unknown scene: " + ", ".join(unknown)}
    if not exe.exists():
        return {"ok": False, "note": f"missing {exe}"}
    golden, work, evidence = state / "golden", state / "work", state / "evidence"
    stamp = time.strftime("%Y%m%d-%H%M%S")
    result = {"ok": True, "at": int(time.time() * 1000), "exe_mtime": int(exe.stat().st_mtime * 1000), "scenes": {}, "moved": [], "first": []}
    for scene in scenes:
        first, second, old = work / f"{scene}.a.png", work / f"{scene}.b.png", golden / f"{scene}.png"
        entry = {}
        for shot in (first, second):
            error = capture(bench, exe, scene, shot)
            if error:
                entry["error"] = error
                break
        noise_tiles = None
        if "error" not in entry:
            entry["noise"], noise_tiles = measure(first, second)
            if "error" in entry["noise"]:
                entry["error"] = entry["noise"].pop("error")
        if "error" in entry:
            result["scenes"][scene] = entry
            continue
        if not old.exists():
            result["first"].append(scene)
        else:
            heat = evidence / f"{stamp}-{scene}-heat.png"
            entry["change"], change_tiles = measure(old, first, heat)
            if "error" in entry["change"]:
                # A size change is a change of the capture set-up, not of the look: accept the new still quietly.
                entry["note"] = entry["change"].pop("error")
                entry.pop("change")
                heat.unlink(missing_ok=True)
                change_tiles = None
            if change_tiles is None:
                pass
            elif (entry["change"].update(hot=hot_tiles(change_tiles, noise_tiles)) or moved(entry["change"], entry["noise"])):
                before, after = evidence / f"{stamp}-{scene}-before.png", evidence / f"{stamp}-{scene}-after.png"
                shutil.copyfile(old, before)
                shutil.copyfile(first, after)
                entry["evidence"] = [str(p.relative_to(ROOT)).replace("\\", "/") for p in (before, after, heat)]
                result["moved"].append(scene)
            else:
                heat.unlink(missing_ok=True)
        golden.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(first, old)
        result["scenes"][scene] = entry
    return result


def main(argv):
    args = argv[1:]

    def take(name, fallback):
        if name in args:
            i = args.index(name)
            value = args[i + 1]
            del args[i:i + 2]
            return value
        return fallback

    if args and args[0] == "diff" and len(args) >= 3:
        heat = take("--heat", None)
        print(json.dumps(measure(args[1], args[2], heat)[0]))
        return 0
    if args and args[0] == "check":
        exe = Path(take("--exe", ROOT / "target" / "release-fast" / "minecraft_style_voxel_prototype.exe"))
        state = Path(take("--state", DEFAULT_STATE))
        result = check(exe, state, args[1:] or list(DEFAULT_SCENES))
        # A run that could not start still records when it was tried, so a caller's interval holds.
        result.setdefault("at", int(time.time() * 1000))
        state.mkdir(parents=True, exist_ok=True)
        (state / "look.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
        print("[look-json] " + json.dumps(result))
        return 0 if result.get("ok") else 1
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
