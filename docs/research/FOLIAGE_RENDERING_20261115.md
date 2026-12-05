# Tree surface rendering research and implementation

Research date: 2026-11-15. Reference world: generator 310, Hills, seed 424242.

## Acceptance and compatibility

Leaves should have recognizable species-specific blades, overlapping depth,
lighting-responsive folds and veins, and restrained backlit margins. Bark relief
must follow its visible plates and growth rings. Ground and canopy views must
retain the authored rainforest density at 1 m and 0.25 m voxel sizes. Preserve
palm frond geometry, world generation, saves, collision and light propagation.
No claim of beating all Minecraft shader packs, or running at a fraction of
Minecraft's cost, is justified without a matched renderer benchmark.

## Research findings

| Primary source | Finding | Decision for AXIOM |
| --- | --- | --- |
| [shaderLABS LabPBR](https://shaderlabs.org/wiki/LabPBR_Material_Standard) | Material normals, height, smoothness and scattering are separate signals. | Separate baked pigment/height from blade normals/thinness/coverage. This is an internal packing, not LabPBR format compatibility. |
| [Photon material implementation](https://github.com/sixthsurge/photon/blob/main/shaders/include/surface/material.glsl) | Leaves receive a distinct roughness, reflectance, sheen and scattering response. | Use actual blade normals in the existing lighting, with conservative roughness. |
| [Photon diffuse lighting](https://github.com/sixthsurge/photon/blob/main/shaders/include/lighting/diffuse_lighting.glsl) | Scattering is integrated with visibility, shadows and ambient lighting. | Keep transmission gated by sunlight, shadow visibility and canopy occlusion. |
| [Photon parallax implementation](https://github.com/sixthsurge/photon/blob/main/shaders/include/surface/parallax.glsl) | Full parallax occlusion mapping marches through height samples, with a separate shadow loop. | A shallow offset was evaluated, then removed in the approved pixel-art direction: fixed painted silhouettes and two samples were preferred. No POM or geometric displacement is claimed. |
| [Crytek / GPU Gems 3, chapter 16](https://developer.nvidia.com/gpugems/gpugems3/part-iii-rendering/chapter-16-vegetation-procedural-animation-and-shading-crysis) | Small thickness maps support convincing leaf transmission; broad motion and detail bending are distinct. | Bake darker veins and thinner margins; retain the existing bounded wind system. |
| [Castaño, Computing Alpha Mipmaps](https://www.ludicon.com/castano/blog/articles/computing-alpha-mipmaps/) | Ordinary filtered alpha plus a fixed cutoff changes coverage and can make distant foliage disappear. | Retain area-averaged coverage, then close unresolved pores into shaded leaf mass. This intentionally preserves crown density rather than preserving sparse card coverage. |
| [Toksvig, Mipmapping Normal Maps](https://download.nvidia.com/developer/SDK/Individual_Samples/MEDIA/docPix/docs/Mipmapping_Normal_Maps.pdf) | Normal variance needs to influence highlight width when details are minified. | Preserve existing derivative-based filtering and add a conservative lost-slope variance floor. Packed XY normals do not provide exact Toksvig moments. |
| [Wyman and McGuire, Hashed Alpha Testing](https://research.nvidia.com/publication/2017-02_hashed-alpha-testing) | Hashing the cutoff preserves distant alpha detail but introduces noise. | Avoid adding stochastic grain to this single-sample renderer; resolve visible pores nearby and smoothly retain opaque distant crowns. |
| [Pettineo, To Early-Z, or Not To Early-Z](https://therealmjp.github.io/posts/to-earlyz-or-not-to-earlyz/) | Discard delays depth writes, but many desktop GPUs still perform early rejection. A masked depth prepass followed by depth-equal shading can help. | Keep existing front-to-back submission. Do not assume all early depth rejection is disabled or that an extra prepass must win. |
| [Burns and Hunt, The Visibility Buffer](https://jcgt.org/published/0002/02/04/paper.pdf) | Visibility can be stored separately from material shading, reducing intermediate storage and hidden-surface work. | Keep the foliage material interface independent of mesh production so a future visibility pass can reuse it. A visibility-buffer renderer is not implemented by this surface pass. |
| [Epic, Nanite Foliage](https://dev.epicgames.com/documentation/unreal-engine/nanite-foliage) | Masking, aggregate detail and distant simplification require different strategies; its new foliage pipeline combines assemblies, voxels and skinning. | Keep dense crown occupancy separate from bounded near-surface detail. Nanite-specific cost claims do not establish costs in AXIOM. |

The user-supplied Cinevva overview is useful as a list of techniques to investigate.
Its universal claims about early-Z, every modern engine, 8–15x overdraw and 4–6x
speedups are not measurements of this engine. The early-Z source is by Matthew
Pettineo. The linked primary sources above determine the decisions here.

### Applying the supplied overdraw stack

| Technique | Current disposition |
| --- | --- |
| Front-to-back ordering | Already present for resident chunks and shadow casters; preserve it. |
| Avoid hidden interior leaves | Already culled by the mesher; retain this major geometry saving. |
| Cheap visible-pixel materials | Bake the botanical construction; use filtered packed maps and thin transmission. |
| Near detail versus distant mass | Bounded foliage fringes complement dense crown meshes; distant detail fades by projected footprint. |
| Masked depth prepass | Not added. Terrain and leaves share chunk meshes; an additional geometry pass needs an isolated cost comparison and identical coverage/wind functions. |
| Hashed alpha / alpha-to-coverage | Not added. Hashed alpha adds noise; alpha-to-coverage needs multisampling to provide useful coverage levels. |
| GPU cluster culling / visibility buffer | Renderer-scale work, separate from this material implementation. Existing visibility/frustum and cave connectivity culling remain in use. |
| Octahedral tree impostors | Not added. Existing horizon vegetation owns the far-field representation; an atlas must not silently replace its generation or edit behavior. |
| Distance-field tree shadows | Not added. Current geometry and cached shadow infrastructure remain authoritative. |

## Engine evidence and implementation

- The world pass uses reversed depth, depth writes, single-sample HDR and backface
  culling. `streaming/visibility.rs` already sorts the main draw list by forward
  depth. There is no new masked main-view prepass in this change.
- Leaf-to-leaf interior faces remain culled. Adding all interior faces would
  increase geometry with crown volume; the atlas itself adds no geometry.
- `render/foliage_atlas.rs` bakes the approved 64-pixel botanical artwork once. Linear RGBA8
  layers contain pigment, and normal XY plus thinness and coverage.
  A complete mip chain avoids evaluating the botanical construction per fragment.
- The final tiles, profiles and bounded silhouette fans were integrated with
  the user's concurrent "Implement leaves in the engine" work. Pigment,
  relief-derived normals, thinness and painted alpha share the same texels.
  `foliage.rs` associates each species' artwork with its fringe proportions.
- `shaders/foliage_surface.wgsl` uses physical coordinates independent of voxel
  size. The final atlas path uses two filtered samples and skips both at distance.
  Existing macro crown colour and lighting remain outside this sample count.
- The normal, pigment and thinness results feed the existing light/shadow path.
  Derivatives are evaluated before fragment discard. A small filtered-variance
  floor prevents the loss of tiny folds from creating glossy distant planes.
- Bark normals follow the same plate coordinates and growth-ring phase as its
  pigment. Existing bark variation bends plate columns, varies roughness and
  reflectance, and softens moss-covered relief without another noise sample.
- Five species occupy about 213 KiB at 64 square texels, two RGBA8 layers each,
  including all mips. Atlas dimensions and mip limits are queried in the shader,
  so resolution changes do not change physical leaf size. Species art can change
  without save or generator changes.
- The build now embeds the exact world-shader bytes that passed validation.
  Concurrent source edits previously produced a build/runtime fingerprint mismatch
  at startup. Explicit development overrides remain available and are validated
  by the graphics API; normal builds retain the fingerprint check.

## Validation record

Review artifacts are under `target/foliage-atlas-review`. Each capture has its
executable hash and arguments recorded alongside the log. The comparison uses
fixed camera, seed, generator, weather, time, resolution and voxel scale.

The first atlas build compiled successfully and produced a native crown capture.
In sequential 1280×720 crown runs on an RTX 4090/Vulkan, terrain GPU time was
3.996 ms for the prior procedural shader and 3.873 ms for the first atlas build.
Both recorded 1,984,200 terrain triangles, 160 terrain draws, and no pending
streaming work at completion. These short runs are preliminary, not an isolated
microbenchmark or proof of a statistically significant speedup. Concurrent art
and renderer changes mean the final combined build needs its own evidence.

The final integrated build succeeded and all 28 composed WGSL programs passed
validation. Native startup reported `build_match=true`, `dev_override=false`,
with hardware-filtered world fingerprint `830f85b0fc384161`. Seven native review
scenes completed: close rainforest crown; ground and canopy at 1 m and 0.25 m;
a pine stand; and the five-family material study. The study successfully placed
all five materials. Capture directories use the `final-` prefix. Runtime
screenshots show visible cutout gaps, dense distant crowns, distinct species
finishes and preserved palm frond geometry. The 1 m and far proxy silhouettes
remain visibly stepped; finer surface shading cannot remove those geometry limits.

The integrated crown capture measured 5.427 ms terrain GPU time (7.229 ms total
measured passes), with 2,255,476 terrain triangles and 160 draws. This is more
expensive than the earlier procedural build; the first atlas's small improvement
must not be presented as the final result. This integrated comparison includes
the concurrent fringe and renderer changes, not an isolated foliage shader cost.
All measured scene streaming queues were empty at capture completion.

A second sequential 12-second comparison produced 9.185 ms terrain GPU time for
the unchanged previous executable and 7.156 ms for the unchanged final executable.
Triangle/draw counts and shader fingerprints matched their respective first runs.
This large run-to-run variation prevents a reliable speedup or regression claim
in the active shared environment. Do not quote either pair as a stable ratio.
The final rendering cost needs an isolated performance session before claiming
the requested cost advantage. The visible improvement is supported by the native
captures; performance superiority is not established.

The reviewed executable is `target/foliage-atlas-review/final.exe`. Later work in
the coordinated art chat added ordered stippling and validated it in shader
preview. This report's frozen executable and timings cover the integrated surface
pass before that later preview change. The workspace may continue evolving; the
per-capture executable hash and startup shader fingerprint identify the evidence.

## Remaining representation limits

The base geometry is still voxel crown geometry with bounded rooted fringe fans.
Normal mapping does not reveal arbitrary interior branches. Small surface holes do not
currently produce matching fine alpha holes in the shadow maps. Distant crowns
deliberately remain dense. A future depth prepass must share coverage and wind
evaluation with the colour pass and be benchmarked on both dense and sparse views
before it replaces the current rendering path.
