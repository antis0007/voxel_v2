# Vertical realms review — 2026-11-16

## Acceptance and compatibility

The requested pass addresses unreadable Gloaming shade, rectangular Highfold water cutoffs, larger and more diverse islands and branching trees, and a genuinely vertical Hell with perforated shelves and dungeon-like terrain. Acceptance requires native views and movement, not only source or shader compilation. Older saved generators retain their terrain; new Highfold/Gloaming worlds use 349 and newly built Hell gates use 350. Lighting corrections also apply to existing realms.

## Implementation

- Gloaming foliage now uses the common leaf classification in both generated and resident sky-occlusion paths. Previously its cutout leaves counted as a solid roof. Diffuse canopy fill, exposure and fog range increase while structural roofs remain occluders. Removed a second hard-coded 125–195 m fade that erased distant crowns independently of configured fog.
- Highfold uses a 192 m regional layout with roughly 46–128 m island radii, rotated outlines, broad woodland, alpine spines, crescents, terraces, split peaks and basin relief. Some bodies overlap vertically; broad tunnels retain load-bearing roofs. The arrival area remains protected.
- Highfold trees have tapered trunks, buttresses, five forks and offset crown clusters, a conifer minority and young trees. Groves, meadows and crags differ in density. Native inspection caught exposed trunk tips and a crown sampling envelope that was too small; both were corrected.
- Highfold's distant sea is a water-material mesh beneath the islands. Fine tiles yield to GPU-published water-level chunks; coarse tiles meet their exact perimeter. This avoids enabling the ordinary heightfield horizon, which would fill the air beneath floating islands.
- Hell has four suspended strata around 83, 164, 248 and 340 m, varied shelf footprints, open clefts, 3-D pores, through-shafts, regular dungeon floors and corridors, and occasional hollow spiral stair spines. Upper chunks participate in visibility planning instead of being discarded by single-surface heightfield assumptions.
- The first Hell capture showed overly rounded shelves and repetitive exposed crystals. The second revision introduces rotated clefts and crag relief, strengthens perforations, makes dungeon floors independent of curved undersides, and reduces exposed crystals.

## Evidence so far

First complete native candidate: `target/vertical-realms-review/candidate.exe`, SHA256 `c078cd6a1871558e896e1b1f6985eb7100fe60cedd1b666a24ada1d2f1140df6`. Build receipt: `build.log`; native receipts: `native.log` in the same review directory. Seed 74, one-metre voxels, view 10, generators 349/350. Fifteen camera views completed across three realms, including Hell at 95, 190, 295 and 405 m. The images were inspected and informed the second revision described above.

First-pass capture directories:

- Gloaming: `target/axiom-dev/engine-worlds/bf3007dee27f2de7/captures/`.
- Highfold: `target/axiom-dev/engine-worlds/8ac6ed557e876749/captures/`.
- Hell: `target/axiom-dev/engine-worlds/2637f79292613e8f/captures/`.

Generator registry audit: 226 rows, no stale index. Independent shader validation: 28 composed programs, world FNV `895a401d8dec2420`; receipt `target/vertical-realms-review/shader-validation.log`.

Concurrent work changed shared dependencies during isolated preview attempts. Failed preview compiler logs are retained; those attempts are not visual evidence. Two minimal integration repairs were made to power-line code: capture the iterator receiver by move and consume the newly added third span field.

## Limits

Preview application code is compiled without optimization while its dependencies are optimized. Frame rates from this build are not release performance evidence. Native images and short walks do not establish full survival progression, all-seed quality, planet-face seam continuity, old-save reload or weak-hardware performance. No automated test suite or hosted CI was run. No new waterfalls, upper-layer encounter system or new transport mechanics are claimed.

## Second native pass

Full Cargo build passed in 14m (including the shared build queue): `build-2.log`, 28 validated shaders, world FNV `542611647364bf0c`. Executable `final.exe` SHA256 `60d00cbdf7884de6fc4ba49dab0ec49d899bc553f4743912197e06816d5ca354`. `native-final.log` completed all three realms with exit 0.

- Gloaming captures: `target/axiom-dev/engine-worlds/ce9bcccff3979152/captures/`. The hard short fade is gone and the ground/shrine is readable. Elevated inspection revealed the actual resident forest boundary; a further shader correction now closes against horizontal streaming range and uses the rendered sky, rather than a different atmosphere approximation. That correction still requires the third build/review.
- Highfold captures: `target/axiom-dev/engine-worlds/0403b4de132d679f/captures/`. Branching trees no longer have the previously exposed trunk tips. The near sea-level view has continuous animated water to the horizon. The far sea pose intersected an island keel and is invalid evidence; the review script now probes camera clearance first. The same streaming-range correction will hide distant clipped island edges while leaving sea coverage intact.
- Hell captures: `target/axiom-dev/engine-worlds/d9582aa7b6fe51bd/captures/`. The revised shelves show clefts, ridges, layered undersides and much less crystal repetition. The 190 m camera is now close to a new ridge; the 295 m view exposes the full suspended strata.
- Arrival walks advanced 18.71 m in Gloaming, 22.13 m in Highfold and 13.25 m in Hell. The separate initial stair attempt had flight enabled and is **not** physical traversal evidence. A normal-gravity repetition is pending.

Temporary dependency copying exhausted available space before one launch. Only this review's temporary `deps` directory was removed; space recovered and the second native pass then ran successfully. No user saves or unrelated build directories were removed.

Normal-gravity stair repetition passed (`native-stairs.log`, exit 0): flight false and grounded before/after; feet rose from 194 to 198 m along the curved stair, health remained 100. Inspected close and walking captures in `target/axiom-dev/engine-worlds/febba31a7d53a4f0/captures/`. This verifies a local climb, not the entire 329 m stair or every connection to an island.

Final boundary captures completed in `native-accepted.log` (exit 0), using
`accepted.exe`, SHA256 `2b6033755f1d89a53f46299265d57073ef09412923a47cbaf2040be37481c1b4`.
Gloaming `51bf6292359122cd` and Highfold `993af34f16e2f05f` reported no captured
engine errors. Ground readability is improved, but the elevated Gloaming view
still exposes faint distant tree outlines. Highfold's sea coverage is continuous
in the near view; the far sea camera remains dark and is not valid open-water
evidence, despite Air probes. The elevated archipelago view shows obvious
dither at the resident boundary. These are remaining visual defects, not accepted
final quality. The new texture/creature request does not erase these limits.

Fresh-package build passed in 5m01s (`build-4.log`), with 28 validated shader programs and world FNV `b7ecf4d4695e337f`. The updated registry contains 228 rows and is synchronized. The final boundary shader uses horizontal resident range for forest/island terrain, excludes water material 8 so the continuous sea survives, and avoids substituting a mismatched sky approximation for these realms.

The third ordinary Cargo attempt failed by reusing stale engine libraries (missing the newly defined generator constants and other current APIs). File and run timestamps moved backward during the session. The follow-up build uses per-engine-package optimization overrides to force distinct fresh artifacts without cleaning shared caches or changing repository profile settings. `build-4-arguments.json` records the exact configuration.

An additional seed-137 native pass completed (`native-seed137.log`, exit 0). Inspected Highfold's different wooded archipelago at `target/axiom-dev/engine-worlds/524d367e45b8b4ac/captures/highfold-archipelago.png`, and a close upper-Hell shelf/stair view at `target/axiom-dev/engine-worlds/ae7e7335a1e97628/captures/nether-upper-vaults.png`. This is a two-seed sample, not an exhaustive generation-quality claim.
