# Dense foliage with modern rendering and retro economy

Research date: 2026-11-16. Scope: the hollow, sheet-like appearance inside AXIOM's
leaf crowns, with ULTRAKILL as a visual and engineering inspiration.

The recommended direction is a hybrid representation: recognizable leaves at
close silhouettes, compact depth-bearing detail inside nearby crowns, and
filtered canopy mass at distance. Spend work on the visible result and reuse
authored data. Increasing the number of transparent sheets alone is unlikely to
meet the combination of density, stability and low cost.

## Baseline inspected during research

The earlier candidate resolved a front mask and up to three recessed atlas
samples, with a ceiling of five atlas reads. During this research, concurrent
work replaced that path in the shared
[leaf material](../../crates/app/src/shaders/foliage_surface.wgsl). The inspected
replacement uses one packed blade sample and at most one extra crown sample:
a crossing projection at grazing angles or a recessed sample through a gap.
It reconstructs crown pigment value from packed blade data; solid authored
blades still sample the pigment layer. Distant detail skips the atlas.

This two-read crown path is the baseline to compare against now. Those reads do
not include the surrounding material, lighting, shadows or atmosphere. Its
oblique and crossing projections address visible sheets, but they do not describe
one coherent 3D set of leaves shared by every viewing direction, generate new
silhouettes, or guarantee correct views from inside a crown. Fragment depth
remains the shell depth. The earlier compilation receipt belongs to the prior
candidate and does not validate this replacement.

The current [world shader](../../crates/app/src/shaders/world_shader.wgsl) computes
foliage coverage late in material evaluation, and rejects it after normal
derivatives. Some material work therefore precedes the leaf cutout. A useful
next optimization candidate is to separate coverage/required derivatives from
the remaining finish work. Moving `discard` earlier without preserving derivative
validity would be incorrect.

## Modern techniques and their useful parts

| Primary source | What it establishes | Implication for AXIOM |
| --- | --- | --- |
| [Epic Nanite Foliage](https://dev.epicgames.com/documentation/en-us/unreal-engine/nanite-foliage), current documentation, marked Experimental | Combines repeated assemblies, skinning and aggregate voxels. Distant triangle clusters can become voxel bricks, rendered in depth order. A distribution of normals retains information that one averaged normal loses. The documented GBuffer path currently samples that distribution stochastically. | Borrow representation changes with screen size and reuse of parts. Preserve canopy occupancy when simplifying. A deterministic broad lighting response is worth comparing for AXIOM's crisp style; copying Nanite's complete pipeline is a separate renderer project. |
| [Real-Time GPU Tree Generation](https://forschung.hs-coburg.de/de/publikationen/5388-real-time-gpu-tree-generation?person_id=172), HPG 2025, Kuth et al. | Work graphs with mesh nodes generate and render trees with continuous detail, animation and seasonal features. The authors report 3.13 ms for their teaser geometry/GBuffer workload on an RX 7900 XTX. | Strong evidence for storing reusable construction rules and generating only useful detail. Code size is not total runtime memory, and the reported workload does not establish a low-end AXIOM budget. This requires substantial geometry/pipeline work. |
| [Ray tracing massive amounts of animated geometry](https://gpuopen.com/learn/ray-tracing-massive-amounts-animated-geometry/), HPG 2026, Gruen et al. | Animated tetrahedral cages reuse static geometry and acceleration structures, transforming rays into the rest configuration. Cage complexity controls approximation quality and update cost. | Useful long-term principle: animate a compact structure and share its detailed content. It addresses ray-tracing acceleration costs, not the current raster leaf-gap material. Destructible topology would also require rebuilding affected data. |
| [Epic Impostor Baker](https://dev.epicgames.com/documentation/en-us/unreal-engine/impostor-baker-plugin-in-unreal-engine), production use documented in Fortnite | Fortnite uses upper-hemisphere impostors for distant trees with Nanite disabled. The desktop representation blends three captured directions; mobile can use one. The tool supports depth/parallax variants. | A practical distant-tree option. AXIOM's flight and underside views require full-sphere coverage or a fallback, rather than assuming a ground-only camera. Edited trees need prompt invalidation. |

These approaches solve different costs: visibility, geometry storage, animation,
or distant representation. None establishes that an expensive foliage material
becomes cheap solely because the source trees have fewer polygons.

## Older techniques that still fit the problem

| Technique and primary source | Useful idea | Limit to keep visible |
| --- | --- | --- |
| [Interactive Volumetric Textures](https://www-evasion.imag.fr/Membres/Fabrice.Neyret/publis/EWR98-fra.html), Meyer and Neyret, 1998 | Bake repeated complex detail into textured slices and reuse it; the authors' overview describes multiple slice directions. | Stored detail can carry depth cheaply, but slice orientation, filtering and repeated coverage still matter. The historical method is not a modern performance measurement. |
| [Layered Depth Images](https://www.microsoft.com/en-us/research/publication/layered-depth-images/), Shade et al., 1998 | Store several depth samples along an image ray so that moving the viewpoint can expose previously hidden content. | A useful ancestor of a leaf atlas with actual stored depth. Limited input directions can leave disocclusion gaps; a few offset colour masks are not an LDI implementation. |
| [Real-Time Fur over Arbitrary Surfaces](https://people.csail.mit.edu/ericchan/bib/pdf/p227-lengyel.pdf), Lengyel et al., 2001 | Reuse volume textures on shells; add perpendicular fins near silhouettes where shells expose gaps. | The paper directly identifies grazing-angle transparency as a shell failure. Borrow the separation of interior and silhouette detail; do not copy a large shell stack across every tree. |
| [Rendering Forest Scenes in Real-Time](https://evasion.inrialpes.fr/Publications/2004/DN04/RealtimeForest_egsr04.pdf), Decaudin and Neyret, 2004 | Forest samples in tiled prisms, volumetric textures, LOD and nonlinear filtering preserve dense forests with parallax. | Dynamic lighting and shadowing are outside this paper's scope. AXIOM needs editable occupancy and current lighting rather than a baked forest scene. |
| [Rendering Countless Blades of Waving Grass](https://developer.nvidia.com/gpugems/gpugems/part-i-natural-effects/chapter-7-rendering-countless-blades-waving-grass), Pelzer, GPU Gems, 2004 | Pack useful plant coverage into textures, cross orientations to avoid a single visible sheet, and animate coherent groups. | A few crossed elements can be a useful close-range fallback. Large transparent rectangles and repeated overlap can still consume the pixel budget. |
| [Vegetation animation and shading in Crysis](https://developer.nvidia.com/gpugems/gpugems3/part-iii-rendering/chapter-16-vegetation-procedural-animation-and-shading-crysis), Sousa, 2007 | Separate whole-plant bending from leaf motion; combine inexpensive front/back lighting, hemispherical ambient and authored occlusion. | Cheap backlighting still needs visibility and shadow gating. The transferable value is the decomposition, not its exact historical shader constants. |

The common thread is precomputation and reuse: store the complex part once,
represent only visible detail, and use lighting/motion to make that detail read.

## Taking inspiration from ULTRAKILL

Victoria Holland's [first-hand art and shader portfolio](https://actiondawg.artstation.com/projects/486E94)
describes shader consolidation, profiling and optimization alongside deliberate
PSX-style effects: vertex wobble, resolution limiting, colour-depth reduction and
specialized organic/glow shaders. This supports treating the retro presentation
as authored rendering work. It does not document a foliage algorithm or prove
that every retro effect improves performance.

For AXIOM, the proposed interpretation is:

- **Readable shape hierarchy.** Tree crown, branch clump, individual leaf should
  read at progressively closer distances. Concentrate sharp leaf detail where
  it changes a silhouette or exposes depth.
- **Chromatic interiors.** Use restrained green/olive shadow colours with
  overlapping forms. Avoid making density read as flat black patches.
- **Controlled highlights.** Let occasional sunlit and backlit margins explain
  leaf direction. A whole crown should not glitter with unrelated tiny normals.
- **Coherent movement.** Move clusters with the existing weather-driven wind;
  reserve finer flutter for exposed tips. Stable interiors provide a visual
  reference for the motion.
- **Stable pixels.** Keep the existing botanical art and metric scale. Use
  mip/filtering rules for shrinking detail. PSX vertex wobble or screen-door
  grain would be separate art choices, not prerequisites for this look.

## Recommended AXIOM representation

This is a design proposal derived from the sources and current code, not an
implemented renderer or a benchmark result.

| Viewing scale | Representation to compare | Main cost control |
| --- | --- | --- |
| Leaves occupy several pixels; camera can touch or enter the crown | Keep bounded real leaf/fringe geometry for shape and contact. Compare the current two-read material against a coherent local 3D leaf-cluster texture inside occupied bounds. | Activate interior work in visible gaps only; cap its steps and shade the selected leaf once. |
| Individual leaves are subpixel but branch clumps remain visible | Filtered density, broad colour and directional lighting response for each clump; retain sparse silhouette accents. | Stop resolving individual leaf intersections and high-frequency normals. |
| Whole trees occupy little screen area | Existing simplified crown meshes first; compare reusable depth-bearing full-sphere impostors where appropriate. | Bound distant geometry, atlas memory and view blending; omit tiny motion. |

Select transitions by projected size and texture footprint, with hysteresis and
consistent occupancy. Fixed metre thresholds alone change character with FOV,
resolution and voxel scale. Preserve the existing tree layout and lushness.

For the local volume candidate, reuse a small library of authored leaf clusters.
Store density/coverage and compact surface information, with a stable phase
anchored in the world. The authoritative voxel occupancy clips the decorative
volume; it must not grow leaves into a mined opening or neighbouring air.

True camera-inside support needs a valid entry/exit interval and the ability to
start traversal at the camera. An outer face shader cannot provide this when the
mesh supplies no visible face. A close-range geometry fallback or dedicated
cluster proxy is therefore part of the comparison. Correct interior hit depth
also needs an explicit design: writing it affects depth rejection and downstream
effects; retaining shell depth is a cheaper approximation with occlusion limits.

A bounded trace should use prefiltered data and skip empty regions when the
saved work exceeds lookup overhead. Reducing sample count must not accidentally
reduce canopy opacity: calibrate opacity against the sampled segment length or
store preintegrated coverage. A fixed small sample cap is a target approximation,
not a guarantee that every thin leaf is intersected.

For scale, a hypothetical library of five species, four variants each, at 32³
texels and four bytes per texel occupies 2.5 MiB before mips, or about 2.86 MiB
with a complete 3D mip chain. This calculation excludes metadata, borders,
lighting data and any second texture. It should be shared, not allocated once
per world leaf voxel. AXIOM's existing 2D atlas is much smaller; the extra memory
must earn its place through visible improvement or lower total rendering cost.

## Where to reduce cost first

1. **Separate leaf visibility from its final appearance.** Reuse coverage
   results, required gradients and selected leaf information. Reject empty
   fragments before avoidable surface work. Keep all derivative operations
   valid and material/depth debug views consistent.
2. **Reduce wasted coverage.** Tightly bounded leaf geometry, existing hidden-face
   culling and front-to-back submission are useful foundations. Compare a few
   opaque leaf shapes with broad alpha cards; triangle count alone cannot decide
   which is cheaper.
3. **Precompute static detail.** Pigment, coverage, folded normals, thickness and
   local occlusion belong in shared authored data when practical. Preserve
   current sun, torch, weather and edit-dependent lighting at runtime.
4. **Spend shading once per visible result.** Collect coverage/depth information
   first, then apply the existing lighting to the selected leaf or aggregate.
   Avoid doing full lighting independently for every hidden layer.
5. **Simplify all costs with screen size.** Include shadow casters, wind,
   texture frequency and update work in LOD decisions, not just triangle counts.
   Cache invalidation should follow the existing edited chunk/neighbour owners.

Early depth rejection is nuanced: alpha discard can defer depth writes while
still allowing some early rejection on desktop GPUs. A masked depth prepass
plus depth-equal shading can help heavy overdraw, but adds another geometry pass
and mask evaluation. It should be compared only after the simpler material
restructuring; any prepass must reproduce exactly the same coverage, wind and
depth. [Pettineo, To Early-Z, or Not To Early-Z, 2025](https://therealmjp.github.io/posts/to-earlyz-or-not-to-earlyz/)

Ordinary mip averaging changes the proportion of texels passing a hard alpha
threshold. Coverage-aware mip generation is useful for cutout leaves, while
aggregate volume opacity needs its own filtering contract. AXIOM currently
deliberately closes unresolved pores into canopy mass; replacing that with
single-card coverage preservation everywhere could make crowns sparse again.
[Castaño, Computing Alpha Mipmaps](https://www.ludicon.com/castano/blog/articles/computing-alpha-mipmaps/)

Hashed alpha testing preserves minified coverage by introducing stable sampling
noise. It is a legitimate option, but noise is a visual trade-off for this pixel
style, not free foliage detail. Treat it as an optional comparison rather than
the default density fix. [Wyman and McGuire, Hashed Alpha Testing, 2017](https://research.nvidia.com/labs/rtr/publication/wyman2017hashed/)

## Priority and evidence required

First compare a material path that resolves coverage earlier against the current
two-read shader. Then compare a small coherent volume prototype with a bounded
geometry alternative in one representative crown. Advance whichever produces
better visible depth at the same measured budget. Distant impostors and major
GPU-driven geometry systems come after identifying the actual remaining cost.

Future native review should cover underside views against bright sky, lateral
motion, entering/leaving a crown, grazing angles, 1 m and 0.25 m voxel scales,
sun/torch lighting, foliage edits and resident/horizon transitions. Measure GPU
passes, fragment workload where available, draws, triangles, resident memory and
frame-time spikes in matched scenes on a named lower-end GPU. Include shadows
and streaming so a material saving cannot hide a regression elsewhere.

The initial research pass changed documentation only. It added no tests and did not
launch gameplay, run benchmarks, or promote gameplay parity status. No shader
code was changed by that research pass. Its final inspected shared shader had
SHA-256 `C727264530BA06A82EBA3A9E6384A1D7CE7575A57D15A2454E5E540AB521251B`;
later concurrent edits require their own assessment. The 1998 volumetric-texture and 2004 forest
entries rely on retrieved author summaries/indexed primary text; direct retrieval
of the old forest PDF failed. The 2025 tree-generation entry uses the institution's
abstract because the full PDF exceeded the browser size limit. The cited engine
documentation, other author articles and the 2001 fur paper were accessible.

## Implementation follow-up

The subsequent prototype retained the two-read limit and added a closed-form
intersection with one world-anchored interior slice. It reused the packed atlas,
existing corner-density metadata and lighting. Separate coverage-first variants
skipped avoidable work or rejected empty crown fragments early. These variants
were captured in the native renderer, then replaced in the shared source by
concurrent work retaining the cheaper recessed-gap treatment and the existing
late discard. The prototypes are archived; they are not the current default.

The prototype is a bounded local approximation, not a complete ray-traced canopy
or an implementation of Layered Depth Images. It adds no draw calls, texture bindings,
geometry or volume storage. Camera-inside visibility and fragment depth still
belong to the existing crown mesh. See the adjacent
[material contract](../../crates/app/src/shaders/FOLIAGE_VOLUME.md) for the current
limits and evidence location. Native comparisons use a frozen compatible
review executable with shader overrides; they do not certify a rebuilt game.

One canopy pair recorded terrain GPU time of 11.328 ms before and 10.256 ms for
the analytic candidate. A bush pair instead recorded 11.183 ms before and
15.608 ms with the analytic candidate plus early rejection; coverage caching
without the analytic intersection recorded 16.618 ms. These short 1080p captures
used an RTX 4090, with the same geometry counts within each scene. Other GPU
activity was observed between runs (59% before one launch), and shadow-pass
timings also changed. The numbers cannot establish an isolated material gain
or regression, and are not a weak-hardware budget. Keep the two-read bound as a
source-level constraint, not a speed claim. A controlled comparison is still
needed before promoting the more involved volume path.
