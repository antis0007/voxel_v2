# Moons and planets

<!-- axiom-system-board -->

Bodies of the star system other than home: where they are, how the player is
handed to their ground, and what stands for them on screen at each distance.

- [[assets/star_systems.ron|Bodies, orbits and spins]]
- [[assets/planets.ron|Per-world physical constants]]
- [[crates/space/src/influence.rs|Spheres of influence]]
- [[crates/worldgen/src/moon.rs|Crater heightfield of an airless body]]
- [[crates/app/src/planet/influence.rs|Anchor: player state in the body's frame]]
- [[crates/app/src/planet/ground_mesh.rs|Ground mesh, baked crater shadows, fade range]]
- [[crates/app/src/planet/bodies.rs|Dev report and stand-on-a-body teleport]]
- [[crates/app/src/shaders/world_shader.wgsl|Body ground lane: `BODY_GROUND_LANE`, `body_ground`]]
- [[crates/app/src/shaders/celestial_bodies.wgsl|Sky discs of the moon and the giant]]
- [[crates/app/src/planet/review.rs|Native capture route]]
- [[tools/axiom-dev/ENGINE_WORKBENCH.md|`bodies` workbench command]]

## What draws a body

| Distance from its centre | Drawn by |
| --- | --- |
| Beyond 3.0 sphere-of-influence radii | Sky disc, a 32-texel sprite (`cel_moon`) |
| 3.0 to 2.7 radii | Ground mesh dithers in over the disc |
| Inside 2.7 radii | Ground mesh only; `planet::hide_meshed_bodies` removes the disc |

The mesh is a polar patch around the point under the eye. It reaches past the
horizon at every height, so it is the whole visible body. Ring spacing follows
the eye's height: a 0.5 m first ring when walking, about 1 % of the altitude in
flight. One patch is cached per altitude level (steps of 1.25) and snapped
centre.

Vertices are eye-relative metres with `ao_strength = 10 + sun visibility` (lane from 8). The
world shader draws that lane without the home planet's chart projection and
without terrain lighting: vacuum sun, home-shine on the night side, a body-fixed
pixel pattern. Before this lane the patch went through `planet_project`, which
wrapped it around the home sphere (a flat disc wider than the moon) and lit it
as roofed terrain (uniform navy).

## What the ground is made of

`moon.rs` gives height, brightness and lava-plain share for a direction:

- Lava plains: dark, nearly flat, sunk in broad basins. The rest is highland.
- Highland relief: ten octaves of rolling ground, plus ridged mountain ranges where a slow mask allows.
- Craters in five size classes, 1.5 m to 270 m in radius. Each has an age: young ones are deep with a
  bright streaked apron, old ones shallow. Rims wander from a circle. The largest have a central peak.
- Boulders: a body-fixed lattice, thin everywhere and thick in boulder fields (`rocks_near`).

A mesh sample spacing is passed down, and relief or craters the mesh cannot resolve fade out. A crater
needs about 2.5 samples across its radius; with fewer its far wall was one strip of triangles, drawn by
a low sun as a straight black bar.

The mesh carries colour per vertex (regolith or basalt by lava share, times brightness). The shader adds
what is smaller than the mesh, all body-fixed: 5 cm pixel grain, smooth clumps read at texel centres,
pebbles, and craterlets drawn as a dark floor in a pale rim. Boulders are flat-faced meshes built with
the patch, drawn out to 18 m plus 90 m per metre of size. They have no collision and cast no shadow.

Sun visibility is baked per vertex by marching the patch's own relief toward the
sun, and rebaked when the sun has moved 0.004 rad in body axes. Heights and the
march run on a `body-ground` worker thread; the previous patch is drawn until
the next one arrives, so walking never waits on a rebuild.

An anchored player's eye is taken from the anchor, not from the chart position:
the chart position is written at the step's tick and the moon sweeps metres per
tick through the chart. Anchored steps also relax the ledge camera spring
(`settle_step_camera` in `player.rs`); it used to hold its last offset and could
park the camera under the ground.

## Checks

```powershell
# Live session on a Planet world
node tools/axiom-dev/engine-cli.mjs bodies
node tools/axiom-dev/engine-cli.mjs bodies moon 600 day

# Native captures: far, fall, surface, sky, walk
$env:VOXEL_PLANET_FLIGHT_REVIEW='1'; $env:VOXEL_PLANET_MOON_REVIEW='1'
<exe> --benchmark-world=planet --benchmark-seed=2738958700 --benchmark-review-time=0.4 --benchmark-duration=40
```

Any pose, one capture each (`id,height_m,side,pitch`; side `stay` keeps the place and re-aims):

```powershell
$env:VOXEL_PLANET_BODY_REVIEW='moon,0,day,-0.1;moon,0,stay,-0.9;moon,600,day,-0.6;moon,5000,day,-1.4'
$env:VOXEL_BODY_GROUND_DEBUG='1'   # patch state on stderr once a second
```

Unit tests: `planet::ground_mesh::tests`, `planet::influence::tests`.

## Open

- The ground is a height function, not voxels: nothing can be dug or built there.
- The sky disc's craters are its own pattern, so features change at the 3-radii handoff.
- The disc is drawn in the camera's up frame, not the body's axes.
- Only the moon is landable. The giant has no surface, and a second landable
  body needs a row in `star_systems.ron` and a name from the owner.
- No eclipse by home on the mesh; hell moons get no baked shadows.
- Boulders have no collision and no ground shadow.
- Craterlets and pebbles are tone only: the shader has no body-fixed tangent to tilt a normal with.
