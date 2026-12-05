# Building and surface detail, generator 332

The existing world grids remain 1 m, 0.5 m and 0.25 m. This change improves
building on those grids; it does not introduce smaller subdivisions inside a
stored voxel or change the save or multiplayer formats.

## Building

- Grouped hand removal starts at the aimed face and extends inward. Placement
  extends outward from that face. Both retain signed grid alignment on the two
  tangent axes, and previews use the same target enumeration as edits.
- Large placement strokes inspect resident occupancy only while being planned.
  Unloaded cells wait for the existing budgeted edit admission, then occupancy
  is checked before collision handling, special placement or inventory use.
  The displayed material budget can therefore conservatively include unloaded
  cells that prove occupied and are skipped when admitted.
- Spheres enumerate occupied scanlines with one exactly sized cell allocation;
  cubes reserve their complete volume. Neither edit shapes nor cell order are
  truncated. Wand traversal reads each candidate's exposed face once.

## Terrain and caches

New worlds default to 332, inheriting the 330 surface and foliage features.
The separate opt-in 331 river-routing experiment is not enabled. Existing
worlds keep their saved generator version.

After regional terrain shaping, planetary surfaces gain fixed body-space
noise bands at 6, 3, 1.5 and 0.75 metres. Finer grids resolve progressively more
of the same fields. Each band fades between footprints of 0.2 and 0.5 times
its wavelength; footprints of 3 m or more skip this layer entirely. The shared
ground sampler serves both voxels and distant terrain. The layer does not
alter the continent or mountain-scale solve.

Relief is weaker in soil and stronger on exposed slopes. Water, river beds,
shore margins, active calderas and graded outlooks are protected. Authored
site shaping downstream retains authority. Analytic noise derivatives supply
local slope energy without additional terrain queries; this is an estimate,
not an exact derivative of the terrain eligibility masks.

Worker caches rotate two generations within the previous total entry limits,
retaining reused columns and vegetation instead of discarding everything on
overflow. Nested canonical-scale sampling cannot store results under the wrong
world key. Shared footprint promotions now respect their generation limit.
History-based terrain also skips four province noise fields whose results it
previously discarded.

## Evidence and remaining verification

Source inspection found whole-volume synchronous placement reads, wholesale
worker-cache eviction and discarded province-noise evaluations. The acceptance
conditions are bounded retained cache entries, shared preview/edit geometry,
unchanged historical terrain formulas, and compilation of the game.

The implementation has passed an offline compile check. Tests, benchmarks and
the game were not run, following the repository's no-testing instruction.
Visual appearance, frame-time improvement, distant transitions, fine-scale
survival building and save/reload behavior remain unverified in gameplay.
