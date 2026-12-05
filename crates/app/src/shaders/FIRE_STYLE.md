# Pixel fire presentation

User direction: pixel-art flames that curl, change height, pinch apart into wisps and release drifting embers. Preserve the aligned torch shaft, collars and fuel crown. A smooth opaque tongue with noisy colors does not satisfy this direction.

The vertex stage carries rising bends and changing height, anchored at the fuel crown. Spatial phase must remain continuous across connected geometry. The shared ember sampler supplies upward-flowing erosion and a limited heat palette; keep its density cutout active in the pixel torch path. Tiny unresolved details fade with screen footprint. Sparks have separate age, drift and cooling.

Reference techniques:
- https://realtimevfx.com/t/simple-fire-shader-breakdown/11213 : two noise scales/speeds and an animated border instead of a fixed mask.
- https://realtimevfx.com/t/sketch-10-jordanov/4273 : varied particle lifetime and dissolve for stylized flame breakup.
- https://developer.download.nvidia.com/GTC/PDF/GTC2012/PresentationPDF/S0102-GTC2012-Flame-Simulation-Games.pdf : turbulence traveling with the rising fire.

These motivate an inexpensive analytic approximation, not a fluid simulation. Validate temporal native captures of held, standing and wall torches; a build or a still frame alone cannot establish convincing fire motion. Compare the runtime composed-shader hash to the intended build before accepting screenshots from this shared checkout.

Current volume treatment: short voxel lobes and detached puffs are distributed in X/Y/Z, with two advected 3D noise samples eroding their density. These are opaque cutout micro-volumes with view-through gaps, not alpha-blended or ray-marched fire. Avoid reconnecting them into a wide solid shell or disabling body erosion; both restore the rejected ribbon appearance.

## Live tuning and thermal data

`assets/fire_style.ron` reloads every 500 ms. Set `VOXEL_FIRE_TUNING=1` (or use the review launcher's `-Tuning`) for the native sliders. Slider edits preview immediately; Save settings persists them. Reset preview restores defaults without saving. Invalid files retain the previous valid configuration. Shape, overlap/fullness, curl, animation rates, breakup, pixel size, brightness, palette steps, ember size/speed, and Celsius response thresholds are exposed.

Nearby placed torches read the existing thermal cell at their owner; a held torch reads its flame cell. These values travel with the existing bounded light list into the renderer. No thermal record means `fallback_c`, explicitly an authored fallback rather than a measured flame temperature. Wet/vacuum extinction remains controlled by the existing combustion checks. The response controls change the appearance, not the simulation's energy.

In the disposable `flames` review only, `-TemperatureC` and the panel's Celsius buttons write actual thermal records for the torch/air fixture cells. They do not set a cosmetic temperature override. Compare cool, nominal, and hot captures from the same executable. General live gameplay does not receive these review edits.

Current compromise preset favors open upper wisps: height 0.85, width 0.90, fullness -0.02, root erosion 0.26 and tip erosion 0.62. Keep the root more connected than the tips; do not increase global fullness to repair detached upper wisps. The review launcher accepts `-StyleFile` for isolated, live-reloaded tuning without changing another running session's preset.

## Torch body design

The body in `torch_flame::BODY` is shared by held and placed torches. Its standing-space heights keep the existing 0.80 m flame anchor and 0.43 m grip point. A clipped-square tapered wooden handle, diagonal contiguous leather grip, flared dark iron socket and restrained worn rim replace the repeated square collars. World placement maps the lower handle to the existing shaft span and preserves the fuel offset along that axis. Distant/compact meshes retain the inexpensive simplified body.

Acceptance: inspect held, standing and wall-mounted torches together; verify silhouette, hand seating, fuel contact and mounted alignment. Keep the accepted sparse flame preset independent of body changes.

Torch body correction: use a right-handed placement frame (`across = side.cross(axis)`), proper nondegenerate octagonal end-cap quads, and shared object-space pixel colour patches. Held body tags 0.25/0.27 select dry wood/leather and rough iron without the kit's high-metallicity finish. Spark cards now carry local corner coordinates into a stepped asymmetric chip cutout. Verify held/world material readability and face visibility together; geometry/detail costs have not been performance-qualified.

## Body detail tiers and fuel silhouette

`mesh/torch_body.rs` owns body construction and material paint independently of the animated fire. The default `world` tier uses broad 5 cm colour clusters, quiet planes and reduced contrast, following `ART_DIRECTION.md` and `docs/design/PIXEL_WORKSHOP_RESET_20261026.md`. The previous dense material treatment remains implemented as `high`: select `VOXEL_TORCH_DETAIL=high` before launch, or `Review-TorchFlames.ps1 -TorchDetail high`. This is an art tier, not an automatic GPU quality setting. Body meshes are cached: changing tiers requires a new game process. Both tiers preserve the same grip, mount, flame anchors and face fixes.

The fuel crown is a union of uneven charred chunks with exposed faces only. A rounded, stepped footprint replaces the full rectangular glow slab; restrained heat patches replace the bright checkerboard collar. This functional fuel detail is separate from the broad wood/leather texture grid. Preserve the high tier until the world receives a coordinated texture-resolution change. Native review is provisional: the full art bible's four-lighting and distance acceptance matrix has not been completed.

Held torch self-light review: a bounded, normal-dependent local reflected-light term is added to `torch_fill` only for the tagged held torch body and an active held flame above its configured cold threshold. It uses the actual held-light colour/strength, distance falloff and light flicker; it does not write body emission or lift scene-wide exposure. Charcoal retains a fixed coarse grid with independently phased slow thermal breathing and smaller fast flutter. The brighter ember ramp remains temperature-responsive. Native review can use the frozen shader override via `View-Torch-Lighting.cmd`; a shader override is not a rebuilt embedded-shader executable.

Coal stability: do not align the coal colour-grid boundaries exactly with mesh faces. A non-boundary sampling offset keeps floating-point interpolation from selecting alternating coal IDs on a single face. The fuel socket ends at the coal bed's underside. Flame voxel occupancy checks the highest coal under its full footprint, and the lowest 3 cm of flame height are anchored against pulse/temperature scaling. These address separate colour instability and shell-intersection problems; avoid hiding either with depth bias or extra glow.

## Craftable technology tiers

Existing `Torch` block IDs remain the field tier. Appended `BoundTorch` and `IronTorch` families each carry all five mount orientations; placement and canonical pickup retain the tier. `content::torch_tiers` owns identity and light scaling; `mesh::torch_body::body(tier)` owns shared held/world construction. The separate `world`/`high` art-detail setting applies independently to all tiers.

- Field: existing recipes and save IDs; wooden shaft and bound combustible head, with no iron cup.
- Bound-fuel: hand upgrade from one field torch, two lumen fibre and one coal; larger bound head, 1.18x light strength.
- Iron: workbench upgrade from one bound-fuel torch, two iron ingots and two coal; forged fuel holder, coarse worn-grey rim, 1.40x light strength.

Light radius scales with the square root of strength. All retain existing wet/vacuum extinction and actual thermal presentation. This increment does not introduce burn-duration accounting or a refuelling interaction; do not describe those as implemented. Recipe authoring uses the dev tools' `newRecipe` preview and revision-checked `save`. The real-construction reference is the Fitzwilliam Museum's torch definition (resinous wood or bound combustible fibre): https://data.fitzmuseum.cam.ac.uk/id/terminology/term-68417. Existing game fuels remain gameplay abstractions.

`Review-TorchFlames.ps1 -Technology field|bound|iron` selects the displayed and placed tier for isolated visual reviews. The hand clearance includes a 4.5 mm standing-space margin for polygon faces between projected vertices, not just the vertices themselves. Validate idle and movement visually before accepting broader animation compatibility.
