# QOL-22: Bed visual quality and material readability

Status: open planning task, not an implemented or verified improvement.
Source: Andy's November 16, 2026 request and supplied in-game screenshot, inspected directly. This is an original Axiom quality requirement, not a claim about a mod mechanic. Related QOL-06 owns rest mechanics; do not duplicate it.

## Observed problem

In the supplied city view the foreground bed reads as a red rectangular block with strong plank-like bands across its visible top and side. Pillow, soft bedding and supporting frame are not clearly distinguishable at this pose. Nearby walls occlude part of the object; this image does not establish whether unseen parts exist, which mesh/material route rendered it, or whether every bed variant has the same problem. The HUD shows X 8261, Y 28, Z -11506, but seed, generator, build and camera orientation are unknown.

## Bounded implementation brief

Inspect the actual placed/generated bed rendering path before changing assets. `assets/materials.ron` contains the existing Bed entry, but is only an investigation lead, not proof of the screenshot's rendering cause. Reuse the existing bed identity and model/material path. Route building/model work to P08 and material rendering to R13; consult QOL-06 for rest behavior. Do not solve this with a second bed system or unrelated world-wide shader change.

Give the bed a deliberate original voxel silhouette: distinguish a pillow/head end, mattress and blanket from a supporting wood frame. Bedding should read as textile, not red-tinted wood or masonry. Use restrained voxel-scale seams, a folded edge and material/value separation rather than busy procedural noise. Keep the authored pixel/voxel direction and color pipeline; do not copy another game's bed art. Inspect all currently authored orientations and variants before declaring coverage.

## Acceptance evidence required before playable/verified

1. Reproduce the complaint on an identified executable and disposable review world. Record build, seed, generator, voxel scale, lighting and camera. If the original world is unavailable, explicitly label the replacement scene, not an exact reproduction.
2. Capture and inspect same-pose before/after PNGs via the existing visual-review tooling with unique labels: unobstructed close-up top/side/head views, ordinary standing interaction distance, and a representative furnished city room. Pillow, bedding and frame must be recognizable without a caption; the visible blanket must no longer resemble continuous red planks.
3. Check daylight and dim interior lighting, supported voxel scales, orientations and generated versus player-placed beds. No clipping, z-fighting, floating support, noisy seams or misleading selection outline. Report unsupported/uninspected cases explicitly.
4. Preserve existing material/item IDs, saves, recipes, placement/breaking, collision, sleep and respawn semantics. Keep host/guest presentation consistent; no new save bump or generator-default change in this visual task. Capture functional checks only when authorized, not inferred from compilation.
5. Report geometry/material and frame-time impact against the same scene if changed. Do not claim a performance win from missing geometry or call it verified using only headless factory checks.

## Scope and execution guardrails

Task creation only in this change. No assets, engine code, build, tests, live world or agent queue have been changed or run. Follow repository permission rules before future tests/builds/captures. Preserve user saves and concurrent work. Keep the row open until appropriate evidence exists; source inspection is not visual acceptance.