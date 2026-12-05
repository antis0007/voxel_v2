# Angular vegetation and roots

## Evidence, acceptance and compatibility

At 0.25 m and 0.5 m, the resident crown mesher averaged already fine voxel
corners into rounded lobes. Most tree samplers also rejected positions at or
below their anchor ground, while the world sampler gave soil priority there.
Older large-tree flares and buttresses therefore did not supply a general
buried root network. Groundcover resource borrowing is not visible root geometry.

Acceptance: retain crisp fine-grid steps and branch-aligned crown planes; main
roots must meet the trunk, taper, fork and enter soil. Inspect slopes, cut banks,
chunk borders and a dug-out base. Plant roots must meet their own stem and end
in the support soil. Preserve tree anchors, heights, species, the crown random
stream, palm fronds, block identities, authored structures and old saves.

## Implementation

- mesh/crown_surface.rs keeps native lattice corners at 0.5 m and smaller.
  Existing occupancy-based density shading remains. One-metre relief remains.
- Generator 402 (ROOTED_VEGETATION_GENERATOR) adds faceted broadleaf cluster
  and bush fields and actual editable Log root cells. Its habitat selection
  follows 354. Existing defaults and stored generator versions are unchanged.
- The cluster field is a bevelled polyhedron in each branch's own frame:
  (0.58 * max(abs(p)) + 0.42 * sum(abs(p))) squared. Its principal tips retain
  their reach, and it fits inside the old ellipsoid envelope. Existing bounds,
  tree placement, branch skeletons and palm geometry therefore stay valid.
- Roots have an independent seed and a 64-entry per-thread plan cache.
  Each plan has at most 57 tapered segments, a seven-metre horizontal bound,
  cached inverse lengths and segment bounding boxes. Terrain is sampled when
  constructing the plan, not for each root/voxel intersection. Cliff checks stop
  a root rather than extending a long exposed span to distant ground.
- A central descending root joins four to seven spreading roots and their
  smaller buried forks. Authored bole width sets the scale. Fungal forms are
  excluded. The voxel radius floor preserves connected thin segments.
- Buried roots replace only shallow soil, after authored sites, caves and
  protected materials have taken priority. They use normal block meshing,
  collision, editing and persistence. No new block ID or save schema is added.
- content/flora/roots.rs adds small folded root collars to supported plant
  models. Their origin comes from the actual authored stem. The narrow tips
  extend into the soil, which occludes them. They share the plant's lifetime,
  keep item/selection models unchanged, and add no simulation tick or shader
  pass. They are visual attachments, not independently harvestable root blocks.

## Review and remaining acceptance

target/vegetation-roots-review-20261116/ owns the compile log and geometry
review exports. examples/vegetation_shape_review.rs exports real generated
wood cells and the same plant parts the mesher uses. Its cutaway is an offline
geometry diagnostic, not a native game screenshot or a performance result.

Compilation and generated geometry can support implementation evidence only.
Native close-up motion, fine/coarse LOD transitions, digging/felling, sapling
growth, multiplayer and GPU/streaming cost still require their respective
review. No test suites or hosted CI were requested or run.

L122 (rooty soil / branches / leaves / sapling growth) is affected and remains
in progress. This work adds root geometry; it does not establish the complete
growth, soil-resource or multiplayer loop. PK-31 leaf decay and QOL-20 renderer
culling are unchanged and receive no new verification claim.
