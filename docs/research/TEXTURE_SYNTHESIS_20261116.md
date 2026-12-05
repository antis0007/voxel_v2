# Texture synthesis for AXIOM — 16 November 2026

## Direction

Preserve the engine's 20 texels/metre, block silhouettes and authored palettes. Improve recognizable material structure before adding more frequency layers. Colour, relief and roughness should describe the same physical feature. Do not bake illumination into albedo or use camera-dependent randomness. Small detail must converge to its mean when minified.

These are applications inferred for this engine, not claims that the papers' neural pipelines have been implemented.

The 2026 statistics-exchange paper explicitly leaves animated synthesis unresolved: recomputing region statistics per frame can be temporally unstable. Do not apply that approach directly to fire, embers or moving creature coats. Bind static surface patterns to world/part coordinates and animate the geometry or a separate physical field.

| Primary research | Useful result | Application and boundary |
|---|---|---|
| [Lutz & Gilet, local statistics exchange, CGF 2026](https://onlinelibrary.wiley.com/doi/full/10.1111/cgf.70355) | Exchanges local appearance statistics to disguise repeated regions, with filtering designed for on-demand synthesis. | Preserve bark fissures and stone fracture regions while varying their palette/statistics. Prototype against fixed exemplars offline first; more expensive than ordinary blending and cannot invent new region geometry. Our immediate procedural moss change uses correlated growth and filtered detail, not this algorithm. |
| [ProcTex, CGF 2026](https://onlinelibrary.wiley.com/doi/10.1111/cgf.70385) | Transfers a template texture across procedural shape families using learned dense correspondence and part-level UVs. | Stable part coordinates for generated animals, tree trunks and machine families. Existing explicit part identities can provide correspondence without introducing a neural runtime. Avoid independently generating every species' texture. |
| [Chord, SIGGRAPH Asia 2025](https://arxiv.org/abs/2509.09952) | Generates tileable images and decomposes them sequentially into related PBR channels. | Candidate offline material-authoring route. Require palette restriction, physical scale and relighting checks; shaded RGB alone is not an engine-ready albedo. |
| [Generative Detail Enhancement, SIGGRAPH 2025](https://generative-detail.github.io/) | Adds wear through multiview-consistent diffusion and inverse rendering, producing editable material maps. | Useful for authored relics and machines. Generate sparse wear under explicit masks, then quantize to our pixel scale. Do not run per terrain block or substitute photographic noise for voxel art direction. |
| [Procedural Data Enhancement, SIGGRAPH 2026](https://blaire9989.github.io/assets/4_DataEnhance/project.html) | Augments simple PBR with layered effects, represented by latent textures and a shared neural decoder. | Inspiration for separate wetness, dust, fuzz and crystal coatings. Neural rendering is a separate memory/performance project; existing analytic material functions are the immediate integration point. |

## Source audit and immediate changes

`crates/app/src/shaders/world_shader.wgsl`, material family 16: fungal soil previously mixed an unconditional purple colour over the authored palette. Moss used smooth cushions plus independent per-pixel grain, giving soft blobs with noise rather than growth. The revised branch preserves palette, uses staggered connected sprigs and sparse crevices within coherent cushions, and fades fine detail with the existing footprint filter. This is a scoped moss/fungal correction; the remaining material catalogue still needs individual review.

Next material acceptance should compare the same surface at close, middle and distant views under daylight and torchlight. Reject swimming, repeated obvious grids, mismatched relief/colour, and detail that changes average colour with distance. No newly generated bitmap assets or neural models are installed by this change.

## Shared creature motion audit

- Ground creature gravity sampled Manyfold acceleration outside Manyfold. Restrict it to that world type so normal realms retain world-up.
- Swing interpolation had zero endpoint velocity while stance had nonzero velocity. Match velocity and acceleration using a quintic swing with toe roll; retain distance-owned stance.
- Full-extension two-link IK has a square-root singularity. Use smooth soft reach near extension without changing link lengths.
- Clamping visual turn lag exposed the remainder of a large AI turn instantly. Preserve orientation through wrapped lag and slow the spring for large turns.
- Passive wildlife bypassed the common pose transform. Apply it once after that draw path; compensate for AI facing changes that occur later in the same tick as the spring update.

These shared changes cover consumers of ground navigation, common gait/IK and body motion; custom flying, aquatic, segmented and boss rigs still require separate observation. They are not evidence that every entity animation is finished. No creature stats, attack reach, save schema or network protocol changes.

## Native evidence and remaining limits

Review binary: `target/vertical-realms-review/motion-materials.exe`, SHA256
`695dbb51c09e7d6e65efadfb24b59c4b845693efee73413e756c61870c032896`.
Native startup reports shader hash `78933b09b986502a`, build match true; the binary
contains the new moss and palette shader source. Shared concurrent builds changed
the composed shader while compilation was in progress. Cargo linked but failed
to replace the shared executable (Windows access denied); the separate review
copy ran successfully. This is not a clean release-build receipt.

- `target/creature-review/motion-before-20261116`: old-binary AI baseline, 31 captures.
- `target/creature-review/motion-after-20261116`: cow, boar, deer, fowl, 8-second AI review, 68 captures. Inspected adjacent frames 010–012 and later frame 040.
- `target/creature-review/motion-livestock-20261116`: sheep/goat, 6-second AI review; inspected adjacent 010–011 and later 040.
- `target/creature-review/motion-hostiles-20261116`: kinds 5, 3, 2, 9, 6-second AI review, 54 captures; inspected 010–011 and 030 (humanoid, low crawler, flyer and heavy biped).

All three new creature review processes exited 0. Samples show joined limbs
through changing poses; finite sampled frames are not exhaustive motion acceptance.
These arenas do not validate slopes, stairs, all generated species, network
interpolation or every custom boss. Capture timing is not a performance benchmark.
No test suite was run.

Gloaming: `target/axiom-dev/engine-worlds/70404c84c54e2f33/captures/gloaming-lookout.png`.
The shader rendered, but the screenshot contains a full-disk save warning and
the receipt reports only four resident chunks. It is limited appearance evidence,
not clean streaming/save acceptance or proof that the overall texture problem is
solved. Superseded executables and the failed disposable world's generated region
cache were removed to recover space; its captures, existing player saves and other
owners' build directories were preserved.

The repeated material review completed with exit 0 and no captured diagnostics:
`target/axiom-dev/engine-worlds/f7806aa4bbbf5584/captures/gloaming-lookout.png`.
Inspected the image: the save warning is gone and the material shader renders.
This replaces the failed screenshot for appearance review. The distant overview
does not resolve the tiny moss sprigs well enough for close-up art acceptance;
the overall purple/green terrain still needs stronger material differentiation.
