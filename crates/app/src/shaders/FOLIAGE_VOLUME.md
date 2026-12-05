# Leaf volume material

Resident crowns use shared-corner relief to break up exposed sheets. The
nearest mesh also carries folded leaf blades inside the crown, where they
can be seen through the front gaps as the camera moves.

## Evidence, acceptance and compatibility

The supplied canopy view shows large gaps and visible sheets inside the leaves.
The resident mesher culls hidden leaf faces. Previously the material supplied
one recessed sample only 3.5–16 cm behind the shell, plus dense-core backing.
`mesh/crown_surface.rs` already encodes neighbouring leaf occupancy at corners.

Acceptance: nearby crown gaps should reveal distinct overlapping leaves at
different depths, with greater density at supported branch junctions and airy
tips. Lateral camera motion should reveal parallax within the crown while front
leaves stay anchored. Check undersides, grazing views and walking into a crown,
at 1 m and 0.25 m voxel scales, including transitions to distant crown meshes.
Compare matched captures and GPU timings before claiming visual or cost acceptance.

Preserve authored pixel artwork, tree sizes/layout, broad silhouettes, palm
fronds, existing light/shadow ownership, saves, block IDs, collision and picking.
This is a bounded shell-volume approximation: it does not reconstruct arbitrary
hidden branches, add interior geometry, move fragment depth, or add fine leaf
holes to the shadow map. Camera-inside-shell behaviour still depends on the
existing mesh visibility.

## Implementation and cost

- The front axis follows the shell. Its rotated, oblique coordinates are
  continuous through voxel steps. Resident leaf masks are finer so one blade
  rarely fills a whole shell face at the quarter-metre scale.
- Coplanar runs bend at existing unit corners, using an outward vector from
  shared occupancy and stable corner variation. The bounded displacement keeps
  the same triangles and joins. Chunk boundaries, hard contacts, and coarse
  meshes use their existing rules.
- The exact mesh puts paired, folded blades in a fraction of occupied,
  sheltered leaf cells. The planner prioritizes sites touching wood,
  requires leaf neighbours at the remaining sites, and caps the interior
  budget at 192 blades per chunk. Each blade reuses the species fringe
  profile, material ID, and shared colour/shadow silhouette. Coarse meshes
  omit the interior blades.
- The shared coverage path projects the crown in world space. Close gaps
  can use a second, offset atlas sample. Colour and shadow use that same
  coverage, and the folded leaves supply actual depth behind the surface.
  The isolated review executable used an earlier view-dependent version
  with a single atlas sample behind the front and the same mesh addition.
- Crown RGB value comes from the packed blade sample. The biome and species
  own hue. Solid palm and fringe blades still use their separate pigment.
- The front reads once, and close gaps can use one further read. Small holes
  close before minification and the atlas fades out with footprint. The canopy
  palette evaluates broad crown tones while the atlas supplies small detail.
- Seasonal and condition patterns use separate three-dimensional fields. Autumn
  turns in clusters, frost follows exposed blades, disease uses round lesions,
  and the two blights use ragged patches or winding veins. Warm healthy foliage
  skips condition evaluation.

## Evidence status and parity scope

Matched camera captures and per-frame measurements are under
`target/foliage-grazing-review`. The two-slice shader experiment showed both
depths in a diagnostic capture. It still exposed empty gaps between the
outer faces, and the paired terrain pass took about 1.64 ms more at the
branch camera. The current path shifts that interior work to geometry.
The earlier analytic-plane archive is under `target/foliage-volume-followup-20261116`.

That analytic-plane review used an older compatible executable with shader
overrides, so it does not verify the newer shared-corner mesh relief. Its
exploratory timings overlapped other GPU activity and do not establish a speed
gain. Its albedo view identifies the nearly black patches behind nearby leaves
as shadowed bark, rather than missing atlas pigment.

The isolated interior-mesh build used the Hills 310 branch and coastal bush
cameras at 1920 × 1080 on an RTX 4090. The branch scene submitted 92,512
extra triangles (4.0%) across the same 187 terrain draws. The branch retest
averaged 93.0 FPS on the original build and 50.5 FPS with the interior
mesh and revised shader. The initial bush comparison was 76.6 versus
46.5 FPS. Desktop GPU load varied between launches, and a bush retest
hit a Windows handle error. These runs leave the FPS recovery unverified.
The close-ups show overlap around some branches and thin areas at the
steepest sightlines.

The parity matrix has no leaf-interior material row. L122 describes tree blocks
and sapling growth, PK-31 leaf decay, and QOL-20 culling/memory compaction. Their
behaviour and evidence are unchanged; no gameplay parity status is promoted.

Further design research: [modern foliage and retro rendering economy](../../../../docs/research/FOLIAGE_VOLUME_RETRO_RENDERING_20261116.md),
including coherent local volumes, silhouette geometry, coverage cost and distant
representations. Full interior proxies, edited-volume occupancy and distant impostors
remain proposals.

## Fine voxel shape follow-up

Fine grids (0.5 m and smaller) now retain their lattice corners, avoiding the
second rounding of already small leaf cells. Corner occupancy still controls
density. Coarse worlds retain the existing shared-corner relief.
The separately versioned crown and root work is described in
[angular vegetation and roots](../../../worldgen/src/trees/ROOTS.md).
