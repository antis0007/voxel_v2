#!/usr/bin/env python3
"""Look measures: the owner's hard picture rules as numbers. Read-only on images.

    python -I tools/axiom-dev/look-measures.py after.png [--before before.png] [--heat out.png] [--json]
    python -I tools/axiom-dev/look-measures.py --set <captures-dir> <prefix>     one line per image

Rules checked, each with its number:
  exposure  no blown-out picture: share of pixels clipped to white, and share with one channel at its limit
            (a channel at its limit bends the hue of a highlight even when the pixel is not white).
  banding   no posterised bands: steps in the sky where the tone sits flat, jumps, and sits flat again.
  hue       no hue shift or tint in sky or cloud (needs --before): change of sky hue and chroma by height,
            and change of the tint of the brightest cloud.
  change    how far the picture moved overall, by the same blurred difference `scripts/look_check.py` uses.

The limits are first settings, to be tuned on the owner's verdicts. A pass says a rule was not broken; it
says nothing about whether the picture is good.
"""
import importlib.util
import json
import sys
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
WHITE_LIMIT = 0.005     # share of the frame at white; the sun's own disc is about 0.001
CHANNEL_LIMIT = 0.02    # share of the frame with any channel at 255
BAND_LIMIT = 2          # flat-jump-flat steps tolerated in the sky
HUE_LIMIT_DEG = 3.0     # sky hue change between before and after
CHROMA_LIMIT = 0.15     # relative sky chroma change
CLOUD_TINT_LIMIT = 1.5  # change of cloud a*, b* (CIELAB units)
STRIPS = 16


def look_check():
    spec = importlib.util.spec_from_file_location("look_check", ROOT / "scripts" / "look_check.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def load(path):
    return np.asarray(Image.open(path).convert("RGB"), dtype=np.float32)


def luma(rgb):
    return rgb @ np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)


def sky_rows(y):
    """Rows from the top down to where texture sets in for good: sky and cloud, not ground.
    One busy row is a band edge or a cloud rim; eight in a row is ground."""
    detail = np.abs(np.diff(y, axis=1, prepend=y[:, :1])) + np.abs(np.diff(y, axis=0, prepend=y[:1]))
    busy = ((detail < 4.0).mean(axis=1) < 0.5).astype(np.int32)
    run = np.convolve(busy, np.ones(8, dtype=np.int32), mode="valid")
    solid = np.nonzero(run == 8)[0]
    return int(solid[0]) if solid.size else y.shape[0]


def exposure(rgb):
    white = float((rgb.min(axis=2) >= 250).mean())
    channel = float((rgb.max(axis=2) >= 255).mean())
    y = luma(rgb)
    return {"white_share": round(white, 5), "channel_share": round(channel, 5),
            "luma_p1_p50_p99": [round(float(np.percentile(y, p)), 1) for p in (1, 50, 99)],
            "pass": white <= WHITE_LIMIT and channel <= CHANNEL_LIMIT}


def banding(rgb):
    """Counts flat-jump-flat steps in strip profiles of the sky. A smooth gradient averaged over a strip
    changes by fractions of a level per row; a posterised one holds a level, then jumps by more than one."""
    y = luma(rgb)
    rows = sky_rows(y)
    width = y.shape[1] // STRIPS
    steps, where = 0, []
    for s in range(STRIPS):
        strip = y[:rows, s * width:(s + 1) * width]
        if strip.shape[0] < 40:
            continue
        profile, spread = strip.mean(axis=1), strip.std(axis=1)
        last = -99
        for r in range(10, strip.shape[0] - 10):
            above, below = profile[r - 9:r - 1], profile[r + 2:r + 10]
            jump = abs(float(below.mean() - above.mean()))
            flat = np.ptp(above) < 0.5 and np.ptp(below) < 0.5
            if jump >= 1.5 and flat and spread[r - 9:r + 10].max() < 1.5 and r - last > 6:
                steps += 1
                last = r
                if len(where) < 6:
                    where.append([s * width + width // 2, r, round(jump, 1)])
    return {"steps": steps, "sky_rows": rows, "first_steps_x_y_levels": where, "pass": steps <= BAND_LIMIT}


def lab_of(rgb):
    v = rgb / 255.0
    lin = np.where(v <= 0.04045, v / 12.92, ((v + 0.055) / 1.055) ** 2.4)
    m = np.array([[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750], [0.0193339, 0.1191920, 0.9503041]], dtype=np.float32)
    xyz = lin @ m.T / np.array([0.95047, 1.0, 1.08883], dtype=np.float32)
    f = np.where(xyz > 0.008856, np.cbrt(xyz), 7.787 * xyz + 16.0 / 116.0)
    return np.stack([116.0 * f[..., 1] - 16.0, 500.0 * (f[..., 0] - f[..., 1]), 200.0 * (f[..., 1] - f[..., 2])], axis=-1)


def colour(rgb):
    """Sky hue angle and chroma in three height bands, and the tint of the brightest cloud."""
    lab = lab_of(rgb)
    rows = sky_rows(luma(rgb))
    bands = []
    for i in range(3):
        part = lab[rows * i // 3:rows * (i + 1) // 3].reshape(-1, 3)
        # Open sky: neither the brightest cloud nor a near-black night.
        part = part[(part[:, 0] > 8) & (part[:, 0] < 80)]
        if part.shape[0] < 500:
            bands.append(None)
            continue
        a, b = float(np.median(part[:, 1])), float(np.median(part[:, 2]))
        bands.append({"hue_deg": round(float(np.degrees(np.arctan2(b, a))) % 360, 1), "chroma": round(float(np.hypot(a, b)), 2)})
    sky = lab[:rows].reshape(-1, 3)
    cloud = sky[sky[:, 0] > 88]
    tint = [round(float(np.median(cloud[:, 1])), 2), round(float(np.median(cloud[:, 2])), 2)] if cloud.shape[0] > 500 else None
    return {"sky_bands_top_to_horizon": bands, "cloud_ab": tint}


def hue_shift(before, after):
    worst_hue, worst_chroma = 0.0, 0.0
    for b, a in zip(before["sky_bands_top_to_horizon"], after["sky_bands_top_to_horizon"]):
        if not b or not a or min(b["chroma"], a["chroma"]) < 2.0:
            continue  # a grey sky has no hue to shift
        worst_hue = max(worst_hue, abs((a["hue_deg"] - b["hue_deg"] + 180) % 360 - 180))
        worst_chroma = max(worst_chroma, abs(a["chroma"] - b["chroma"]) / b["chroma"])
    tint = 0.0
    if before["cloud_ab"] and after["cloud_ab"]:
        tint = float(np.hypot(after["cloud_ab"][0] - before["cloud_ab"][0], after["cloud_ab"][1] - before["cloud_ab"][1]))
    return {"sky_hue_shift_deg": round(worst_hue, 2), "sky_chroma_change": round(worst_chroma, 3), "cloud_tint_change": round(tint, 2),
            "pass": worst_hue <= HUE_LIMIT_DEG and worst_chroma <= CHROMA_LIMIT and tint <= CLOUD_TINT_LIMIT}


def measure(path, before=None, heat=None):
    rgb = load(path)
    out = {"image": str(path), "exposure": exposure(rgb), "banding": banding(rgb), "colour": colour(rgb)}
    if before:
        out["hue"] = hue_shift(colour(load(before)), out["colour"])
        change, _ = look_check().measure(str(before), str(path), heat)
        out["change"] = change
    out["pass"] = all(part.get("pass", True) for part in out.values() if isinstance(part, dict))
    return out


def line(result):
    e, b = result["exposure"], result["banding"]
    text = (f"{Path(result['image']).stem:28s} {'pass' if result['pass'] else 'FAIL'}  white {e['white_share'] * 100:5.2f}%  "
            f"channel {e['channel_share'] * 100:5.2f}%  band steps {b['steps']:3d}")
    if "hue" in result:
        h = result["hue"]
        text += f"  hue {h['sky_hue_shift_deg']:4.1f} deg  chroma {h['sky_chroma_change'] * 100:4.1f}%  cloud tint {h['cloud_tint_change']:4.2f}"
    return text


def main(argv):
    as_json = "--json" in argv
    args = [a for a in argv if a != "--json"]
    if args[:1] == ["--set"] and len(args) == 3:
        results = [measure(p) for p in sorted(Path(args[1]).glob(args[2] + "*.png"))]
    elif args and not args[0].startswith("--"):
        take = lambda flag: args[args.index(flag) + 1] if flag in args else None
        results = [measure(args[0], take("--before"), take("--heat"))]
    else:
        print(__doc__)
        return 2
    print(json.dumps(results, indent=1) if as_json else "\n".join(line(r) for r in results))
    return 0 if all(r["pass"] for r in results) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
