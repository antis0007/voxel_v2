# Tree structure and distance detail

Generator 333 refines the woody skeleton and individual crown clusters; generator
335 gives leafless forms tapered, rising forks within the same segment allowance.
Existing
generators retain their generated occupancy, tree placement and size lottery.
Palms retain their authored geometry and pixel artwork. This is a tree detail
pass, not a change to the terrain generation or save format.

## One source, several representations

The worldgen structure is the source of branch endpoints, taper, cluster axes,
cluster radii and species. Resident voxels sample it; nearby horizon geometry
uses `tree_branches` and `tree_leaf_clusters`; farther crowns use its existing
branch-group summaries. The renderer does not invent another tree lottery.

`TreeBranch` and `TreeLeafCluster` use metres from the centre of the ground
voxel. `TreeVisual.base` is the ground voxel's upper corner. The renderer adds
`(0.5, -0.5, 0.5) * voxel_meters` once when consuming the detailed source.
Fine leaf-cluster arrays are allocated lazily: trees using group lobes need only
the branch source. Group lobes already use the `TreeVisual` frame. Keep this distinction when
adding new forms, or trunks and leaf clusters will separate at LOD changes.

The near bridge extends 180 metres from the camera to tree bounds, independent
of the resident voxel size. It preserves tapered wood when quarter-metre
resident chunks end only tens of metres from the camera. Individual oriented
leaf clusters remain for close views; the user's preferred smooth primary-limb
crowns take over at a stable, per-tree threshold between 37 and 50 metres from
the bounds. Farther group lobes use rounded facets rather than a four-cell
terrain grid. Cluster topology is selected by angular size; subpixel twigs are filtered rather than
inflated to coarse terrain cells. The physical source stays fixed as detail
changes. Pixel artwork, lighting, cutout policy and coverage ownership are shared.

## Cost and ownership

The coarse terrain base remains centred on its 512 m cache tile. Nearby trees
are refined separately in the derived publication using the actual camera;
moving through that tile does not rebuild its terrain. Canonical source pointers
and per-tree index ranges travel with the base. Refinement updates those ranges
before authoritative edits consume them, so a felled tree cannot regain proxy
branches or leaves. The existing final weld removes unreferenced proxy vertices.

Nearby detailed trees share a 24 MiB geometry allowance within the existing
horizon publication cap. Trees are admitted by angular crown size; a whole detailed
tree that does not fit falls back to its group summary. The source cache holds
at most 2,048 entries behind shared pointers and expires entries unused for
two builds. Configuration changes invalidate both summary and detail sources.
No extra full-resolution terrain chunks, interior leaf faces, or chunk halo
layers are required. Performance is the first acceptance constraint, followed by
visual quality and coherence with the game's pixel artwork. Keep both total
publication and vegetation allowances fixed when tuning silhouettes. Profile
frame-time tails as well as GPU time, and separate image readback runs from timing
runs. Geometry counts are not proof of a frame-rate improvement.

Palms are explicitly tagged even in older generators that used the ordinary
leaf material. They bypass this replacement and keep the prior frond/proxy
path. Leafless forms never enter a leaf fallback: the main horizon path emits
their filtered wood, and compact crown-only owners emit no leaf cover.

## Acceptance

Review Hills seed 424242 from fixed ground and canopy poses at one, half and
quarter metre. Compare generator 310 on both executables to isolate rendering;
review 335 separately for the new generated skeletons. Check silhouettes,
cluster gaps, dense crown interiors, palm preservation and the resident/horizon
handoff during camera movement. Keep the same horizon range and worker settings
for both captures. A successful build is not visual or performance acceptance.

This pass separates vegetation detail from terrain-grid resolution. Further
streaming redesign should continue to preserve complete surface coverage,
authoritative edits and bounded memory; widening small-voxel chunk rings alone
would multiply memory without fixing crown shape.
