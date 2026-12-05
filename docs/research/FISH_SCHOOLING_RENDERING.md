# Fish schooling and rendering review — 2026-11-15

## Research and decisions

- [de Lamo, Miguel and Pastor-Satorras, 2026](https://arxiv.org/html/2609.37637v1):
  a recent review emphasizes selective, nonreciprocal social interactions,
  speed-dependent leadership and transient turning cascades. We use modest
  speed-weighted attention and a field of view, not a claim to reproduce the
  paper's empirical model or critical dynamics. Avoid a permanently fixed leader.
- [Liu, Kayar and Perlin, Parallel Computing 2024](https://arxiv.org/abs/2311.15088):
  GPU agents and SPH can exchange forces. This is relevant future coupling work,
  but replacing this game's water solver with SPH for decorative fish would be
  unjustified. The present school never creates water, terrain or physical forces.
- [NVIDIA spatial subdivision](https://developer.nvidia.com/gpugems/gpugems3/part-v-physics-simulation/chapter-32-broad-phase-collision-detection-cuda):
  sorted cell/object lists reduce candidate interactions and improve spatial
  access. This is established GPU infrastructure, not a new 2026 algorithm.
  Use coherent neighbor grids and indirect instancing when population scale
  justifies them; benchmark that crossover on low-end hardware first.
- [WebGPU compute-boids sample](https://webgpu.github.io/webgpu-samples/samples/computeBoids/):
  useful compute/render separation reference, not proof that a GPU flocking demo
  meets this game's terrain, persistence, art or conservation requirements.

## Implemented bounded local presentation

`mesh/models/aquatic/school.rs` keeps at most 27 school cells, up to six fish each.
Per-school neighbor work is at most 30 directed pairs per update, not a global
all-pairs search. There are no interactions across school boundaries yet.
Separation, cohesion, alignment, field-of-view attention and resident wet probes
drive bounded acceleration. A read-old/write-new update avoids iteration-order
bias. Updates run at 20 Hz with at most four catch-up steps, and the renderer
interpolates poses. Tail phase follows actual speed; bank follows turning.

This is a bounded rendering cache, **not authoritative fauna**. Its lifetime is
local to the rendered area and it is not saved or replicated. Reopening the same
seed does not restore individual fish histories. It cannot supply fish drops,
predation energy or population counts. Those belong to the existing world-owned
resident/ecology services before these fish become interactable animals.
No new natural enemy spawns or changes to land-animal art are included.

The fish rig retains faceted geometry and the authored creature material:
tapered cross sections, countershading, small flush eyes, paired fins and a
forked tail. Shared body rings flex continuously without per-fish skeletons.
Near geometry is 46 triangles; far geometry is 20, compared with the previous
34 at every distance. This trades a little near geometry for a better silhouette
and reduces far geometry by 41%; it is **not a measured FPS improvement**.
Only two body proportions are implemented, not a finished species catalog.

Caustics now use narrower, pixel-footprint-filtered ridges with bounded highlight
energy and depth-dependent sunlight absorption. Unresolved focusing returns a
soft mean before ripple/noise work. Existing distant underwater horizon/ripple
stretch protection is retained. Artistic underwater acceptance remains required.

## Acceptance and next scale

Compile Rust and all composed shaders. Inspect fish motion, terrain clearance,
population appearance on cell boundaries, caustics near/far and deep-water
darkness in the native renderer. Compare identical cameras, seeds and frame-time
tails on weaker hardware before making speed claims. No automated tests or CI
are added or run by this task.

Next: world-owned persistent population IDs and authority; biome/depth/food
budgets; selective predator response; current advection; cross-school neighbors;
batched instance rendering and GPU grids only after profiling. Preserve the
game's matter/energy accounting when animals interact, reproduce or die.
`--aquatic-art-export=PATH` exports native rig motion samples headlessly; those
samples validate neither live flocking nor native shader appearance.

## Local evidence

- Isolated native build and composed shader validation passed. The live checkout
  has concurrent water-droplet and seabed work; the snapshot excludes that work.
- `target/axiom-dev/aquatic-art/receipt.json`: 128 native rig samples, 46/20
  triangles, exact fish-function and schooling-source checks. The separate
  seabed module is intentionally outside this rig-only artifact's source gate.
- `target/axiom-dev/aquatic-art/native-review-aligned/`: native captures and log,
  exit 0. The snapshot's older shader caller was aligned to the current
  `uw_haze`/geometry-fade contract using a private shader override. The initial
  `native-review` capture mixed incompatible caller semantics and is rejected.
- Aligned run: RTX 4090, 1280x720, 133.44 average FPS, 12.671 ms p95. It is an
  eight-second candidate observation, not a matched optimization comparison or
  weaker-hardware acceptance. Do not compare its numbers with the rejected run.
- Fish geometry and in-water palette inspected. This view is too deep for
  shallow caustic highlight acceptance; shallow near/far review remains open.
