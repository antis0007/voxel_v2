# Water light review — 15 November 2026

## Implementation and acceptance

Acceptance: caustics follow the water's moving normals, remain filtered at a distance,
and disappear without sunlight. Above-water roofs and submerged opaque blocks must
occlude both focused bed light and water-column scattering, including off-screen
occluders. Retain the existing voxel material palette and authored magical effects.

The surface and bed share four gravity-wave bands with analytic slope and curvature.
Transverse phase modulation bends the wave fronts instead of producing endless
straight stripes. A bounded inverse Snell-law solve follows up to three distinct
refracted bundles; finite solar and pixel footprints limit their concentration.
The interface uses dielectric Fresnel reflection.

Sun visibility combines the existing cascaded shadow map at the water entry with
the existing resident voxel opacity traversal below it. The shared declarations
were moved without changing bindings or torch traversal behavior. No new render
targets or CPU-side binding changes were required.

Water-column scattering integrates RGB extinction on both the viewing and sunlight
paths, stops at the receiver or water exit, and uses forward scattering. It averages
unresolved ripple focusing in the volume: evaluating fine curvature at sparse volume
samples produced artificial broad stripes and unnecessary cost. Detailed focusing
remains on receiving surfaces. The final march has a fixed eight-sample budget.
Caustic receivers above the water use the undisplaced surface height associated
with the mesh's bed depth; using animated crest height created false dark voxel
grid lines when a reconstructed receiver fell below the solid floor. In addition,
the receiving floor row is cleared along the incoming light path before tracing:
the occupancy map represents whole voxels, unlike the rendered sub-voxel sand
relief. This bias is bounded by one voxel row and affects only the approximate
bed seen through the water surface. Actual underwater fragments retain their
original contact-shadow rays, as do volume-shadow samples and torches. Applying
the row bias to actual underwater fragments softened the pillar's contact shadow
in review, so that case was explicitly excluded. Above-water sub-voxel contact
shadows remain limited by the existing occupancy representation.

This is bounded real-time refraction, not unrestricted photon or path tracing.
Underwater occupancy shadows cover resident nearby voxels; above-water visibility
uses the existing shadow cascades. Extreme multi-fold paths can exceed the three
inverse-solve seeds. Cloud lighting follows the existing engine lighting inputs.

## Native verification

Artifacts: `target/caustics-light-review-20261116/`.
The frozen native executable is `review.exe`, SHA-256
`513256cda2a22ac871f569a01d8e5bb852330c0228ae27dca273a27c3ef97495`.
It loads real WGSL development overrides; this review is not a rebuilt launcher
package. Snapshots isolate this work from concurrent crystal-rendering changes.
`baseline/shaders` is the starting snapshot; `contact-final/shaders` is the final revision.
Benchmark manifests record every shader hash, executable hash, arguments and
environment. Current source also passed validation of all 28 composed WGSL programs;
see `final-source-validation.log`.

`tools/Review-WaterOcclusion.mjs` creates and closes a disposable native pool using
the engine workbench protocol. It checks water occupancy and completed captures.
Cases: open sun, off-screen half roof, upward shaft view, fully closed roof,
submerged pillar, above-water surface, and night. It never opens a player save.
The supported sand floor and submerged pillar are placed before the water fill.

`tools/Review-WaterLight.ps1` runs native fixed-camera benchmarks, with separate
timing-only and animated capture runs. Measurements use 1920×1080, view distance
5, generator 25, Hills, seed 2738958700, clear weather, noon, 20 seconds of warmup
and 12 seconds of measurement. Timing runs disable screenshot readback. Camera
arguments are x,z,height encoding,yaw,pitch, not Cartesian x,y,z.

Hardware: NVIDIA RTX 4090, Vulkan. These results do not establish performance on
entry-level GPUs. Concurrent desktop/GPU activity was not suspended; repeat runs
are retained because observed timing varied materially.

## Results

The eight-sample volume passed the seven-case native review in
`occlusion-verified/review.json`. Captures are in
`target/axiom-dev/engine-worlds/306db88215a3e84d/captures/`:

- Open sun: curved moving caustics remain on the sand; the submerged pillar casts
  a floor shadow.
- Half roof: the left side darkens even though the roof is outside the image.
- Shaft view: the water opening and shadowed volume remain continuous, with no
  broad curvature-driven bands observed in this view.
- Closed roof: direct bed focusing disappears and the pool becomes shaded.
- Roof removed: the pillar shadow and sunlit caustics return.
- Surface: water/reflection coloration remains consistent with the existing game.
- Night: sunlight caustics disappear.

The later receiving-floor-row correction is checked separately in the natural
shallow-water animation, `motion-release/frames/`, against `motion-baseline/frames/`
and the faulty `motion-final/frames/`. Timing-only final runs are
`timing-release-seabed` and `timing-release-surface`.
The first and last inspected animation frames (`bench-000.png`, `bench-005.png`)
show that the artificial grid has disappeared while reflections and wave motion
remain. These are native unmodified captures, not image-generated previews.

Earlier measurements are retained rather than hidden: the starting seabed's GPU
time changed from 3.822 ms (`timing-baseline-seabed`) to 10.811 ms
(`recheck-baseline-seabed`) without shader changes. The fourteen-sample candidate
reached 15.248 ms GPU time under later load. The eight-sample revision before the
last floor-row correction measured 14.451 ms underwater and 13.162 ms above water,
with frame p95 of 16.532 and 17.184 ms respectively. These are observations, not
an isolated-hardware claim about the exact incremental shader cost. One earlier
surface run also contained large frame stalls; do not claim a locked 60 FPS or
entry-level hardware acceptance from this session.

Final cloud-divisor-3 measurements (before the request to make maximum quality
automatic):

| Scene | Mean FPS | Mean GPU ms | Frame p95 ms | Frame p99 ms | Max frame ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Underwater | 69.33 | 13.758 | 15.492 | 16.485 | 452.208 |
| Above water | 106.02 | 8.059 | 16.080 | 18.493 | 419.611 |

## Automatic maximum-quality dev reviews

Fresh isolated Engine Workbench sessions now append native scene scale (100%)
and the highest supported cloud quality (divisor 2), after fixture defaults.
Benchmark mode fixes world quality and disables adaptive clouds. Session receipts
include launch arguments and `qualityRequested`; player preferences are untouched.
The water-review script has matching defaults, clears inherited minimum-preset
and render-isolation switches, records effective cloud quality in `quality.json`,
and fails if the effective divisor is worse than requested. Intentional lower
cloud quality remains available through explicit `-CloudDivisor` for matched A/B.

Maximum-quality A/B runs are `max-baseline-{seabed,surface}` and
`max-release-review-{seabed,surface}`. The final source's full native pool rerun
after limiting the proxy-bed bias is `occlusion-contact/review.json`; its separate
underwater timing run is `max-contact-seabed`. The above-water path is identical
to `release-review`.

All four maximum-quality runs reported effective cloud divisor 2, matching the
request, with no quality downgrade. Same frozen executable and scene settings:

| Revision / scene | Mean FPS | Mean GPU ms | Frame p95 ms | Frame p99 ms | Max frame ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Baseline / underwater | 132.93 | 6.939 | 9.737 | 10.786 | 289.046 |
| Final / underwater | 71.93 | 12.783 | 16.873 | 39.062 | 349.785 |
| Baseline / surface | 53.74 | 16.070 | 20.435 | 21.250 | 31.696 |
| Final / surface | 140.68 | 6.882 | 8.538 | 9.090 | 21.015 |
| Final contact correction / underwater | 74.42 | 12.806 | 14.688 | 15.760 | 220.480 |

The opposite swings between the two scenes reinforce the session's timing
instability. Do not describe these as a clean speedup or regression percentage.
Final rendering was functional at maximum supported shading quality. The last
underwater run's p99 is under 16.67 ms, but the worst-frame stall and variability
mean consistent 60 FPS is **not signed off**.
No lower-end GPU was available in this review.

`occlusion-max` completed all seven captures but its subsequent shutdown exceeded
the workbench's old five-second timeout. The owned-session shutdown now permits
up to thirty seconds for driver/pipe cleanup. A fresh maximum-quality startup and
shutdown passed, with `running_after: false`; receipt: `dev-quality-lifecycle.json`.
No unrelated game or user save was closed.

The final `occlusion-contact` run completed all seven cases and shutdown with
exit code 0. Its native captures are in
`target/axiom-dev/engine-worlds/63fabeac0cd17bcd/captures/`. Visual inspection retained
the off-screen roof shadow and pillar-side shadow, removed sunlight focusing
under the closed roof and at night, and preserved the surface appearance.
The final source passed all 28 composed WGSL validations
(`world_fnv1a64=33a0e7b285861279`).
