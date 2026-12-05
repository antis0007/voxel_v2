# Dimension reference implementation — 2026-11-16

This records the earlier generator-347 pass. The follow-up implementation and native review are in [VERTICAL_REALMS_20261116.md](VERTICAL_REALMS_20261116.md).

References: four user-supplied 2021 screenshots showing layered island vistas, varied woodland, exposed stone and terrain-integrated construction. Acceptance is coherent landforms and tree silhouettes with readable atmosphere, not a claim of exceeding the references in every feature.

## Changes

- Generator 347 (`REALM_ECOLOGY_GENERATOR`) retains the existing landmark layouts and arrival clearings. Existing generator 328 terrain remains on its original functions; new Highfold/Gloaming worlds select 347.
- Highfold adds coherent ridge shoulders and small erosion cuts, taller variable trees, fork branches and offset crown lobes. Tree placement/crown envelopes and vertical streaming bounds are coordinated. Crags retain their conifers; groves and meadows retain distinct placement densities.
- Gloaming adds connected depressions following the regional wetness field and stone shoulders outside the protected shrine area. Tree bases sample the same modified floor. Per-tree crown proportions break the repeated canopy profile while staying inside existing conservative bounds.
- Atmosphere starts fog farther from the player, extends distant separation and raises Gloaming's canopy fill slightly. These lighting changes also affect existing realms; saved terrain is preserved.

## Validation

Generator registry audit passes (347 has a single definition and registered row). Native dev review uses seed 74, one-metre voxels, view 8, fixed time/camera poses, disposable worlds and capture/build receipts. Baseline captures show repeated mushroom-shaped Highfold trees and dark Gloaming foreground; those observations informed the refinement.

Final native build and eight-view review completed successfully; see receipts below. This pass adds no new transport, building mechanics or waterfalls. A visual review does not prove whole-world exploration, save/reload or weak-GPU performance.

## Native iteration

The first candidate completed four camera captures in each realm. Review found the new Highfold crowns still too flat: branch clusters were subsequently staggered vertically and made deeper. Gloaming's elevated view retained its giant-tree silhouette and shrine, but the forest remains dark; this is not a claim that the reference quality target is complete. The off-spawn Gloaming camera intersected foliage, so the repeated landscape capture is above the canopy.

Build integration encountered concurrent river changes. Two minimal compatibility corrections were necessary: an explicit `Option<usize>` for the previous channel index, and `bar: None` in the older meander surface initializer. A subsequent native startup found an embedded shield-door material row missing a required field; the row had already been corrected by concurrent work, and rebuilding picked up that correction. Failed captures are retained in `candidate.log`; successful first-candidate receipts are in `candidate-final.log`.

The preview uses an unoptimized application crate linked to optimized dependencies to shorten visual iteration. Its frame rate is not a release performance result. No automated test suite or hosted CI was run.


## Final evidence

- Final build: target/dimension-reference-review/crown-build.log, successful in 2m 47s.
- Final dev-tool review: target/dimension-reference-review/candidate-crowns.log, exit 0, eight captures across Highfold/Gloaming with generator 347 and seed 74. Each receipt records binary SHA256 and camera/world state.
- Highfold final captures: target/axiom-dev/engine-worlds/1cf5eec32dd7ada2/captures/. Inspected reverse and landscape: deeper staggered crowns and intact arrival terrain; distant water cutoffs and terrain-edge dithering remain visible.
- Gloaming final captures: target/axiom-dev/engine-worlds/7fe972b0c8f9714a/captures/. Inspected reverse and landscape, plus the preceding identical Gloaming-source lookout. Above-canopy view is unobstructed; giant crowns remain distinct. Distant canopy remains too dark and the metre-scale ground surfaces still look coarse.
- This is a bounded generation/atmosphere implementation with native visual evidence, not acceptance of the full reference quality target. Wet-hollow traversal and existing-save reload have not been playtested. No release performance claim.
