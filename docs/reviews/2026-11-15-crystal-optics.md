# Crystal, ice and torch optics — 2026-11-15

## Contract

Installed hedrons are generated Crystal cells seated in real WeatheredBricks.
Saved edits, including Air, override generation. The visible cut, optical
boundary and device integrity use those cells. Raw Crystal remains ordinary
mineable world material. No decorative hull covers a mined hole.

The optical volume follows exact published mesh sources and their revisions.
Unknown cells suppress the effect; they do not invent an exit. Its 64³ cells,
palette and cut field occupy 1,180,048 bytes in the existing voxel buffer.
Material configuration is independent of the flora-generation gate.

## Rendering

- A shared signed field defines the installed cut. Meshing and bounded ray
  intersection use the same six tetrahedra, mirrored into the installation's
  octant. This removes invented ridgeline bevels without smoothing the facets.
  Sixteen nearby cut centres occupy 256 bytes of additional metadata.
- One primary path (64 crossings, 8 m) and at most one internal reflection
  (32 crossings). IOR is 1.54 for crystal and 1.31 for ice.
- Beer attenuation uses measured path length. Absorbed energy is not returned
  as diffuse light; only the scattering fraction contributes.
- Two oblique, clipped internal sheets and a cloudy region share world
  coordinates. Ice adds sparse bubbles and independently controlled frost.
- Nearby hidden scenery is sampled with a 40-cell, 10 m ray and RGB565 diffuse
  approximation. A valid screen hit replaces that estimate with scene shading:
  16 probes, three refinements, foreground/depth/edge rejection.
- Torch light crosses the edited optical medium with coloured attenuation,
  up to 48 cells. This avoids opaque voxel-box self-shadow triangles on a cut.
- Held and placed torch flames share a connected voxel silhouette, unequal
  tongues, rooted animated flow, moving temperature and spatial grain. Fuel
  coals pulse in place; sparks retain their own lifetime.

## Local evidence

Authorized disposable review only; no user saves or hosted CI. The fixture
requires benchmark mode, VOXEL_RECEIVER_REVIEW=1, VOXEL_CRYSTAL_REVIEW=1 and
VOXEL_SAVE_DIR equal to VOXEL_CAPTURE_DIR/disposable-saves. Autosave is disabled.

Review artifacts are under target/crystal-optics-review. Pass3 used production
harvest to remove 66 cells through the core. Before and after ordinary
save/reload: core=Air, occupied=178, signature=387005044ef60165, captured=false.
The receiver save check reported reload_exact=true (version 77). An unrelated
radio progression check reported false; this is not a claim that every review
subsystem passed.

The front-only lighting check missed an oblique refraction artifact. Separate
normal/path captures identified artificial tetrahedral ridge bevels. Keep oblique views
in future acceptance; a successful front capture is insufficient.

Commands written as "<unique-id> <command>" to the capture directory's
command.txt: crystal-front, crystal-left, crystal-right, crystal-close,
crystal-ice, crystal-night, crystal-day, crystal-indirect-off/on, crystal-cut,
crystal-stage, crystal-status, capture, save, reload. Wait for acknowledgment or
the capture file before replacing the command.

## Limits

This is bounded approximate transport, not general path tracing. Hidden voxel
scenery lacks its full procedural finish and shadowing. A second unresolved
internal reflection does not spawn additional rays. Multiple separate optical
objects along the exit path are not recursively refracted.

Native reviews use quarter-metre Hills generation 65 at 1920×1080 on Vulkan.
They do not establish current Planet generation, all scales, low-end hardware
performance, or complete material acceptance. Upload timings and mixed-camera
GPU averages from these sessions are not a matched performance comparison.

## References

- [GGG subsurface refraction](https://www.pathofexile.com/forum/view-thread/3207410)
- [Khronos volume absorption](https://github.com/KhronosGroup/glTF/blob/main/extensions/2.0/Khronos/KHR_materials_volume/README.md)
- [PBRT dielectric reflection and transmission](https://www.pbr-book.org/4ed/Reflection_Models/Dielectric_BSDF)

## Final receipts

- Optimized integration build: target/crystal-optics-final-integrated-build.log,
  successful release-fast build; 28 composed WGSL programs validated.
- Pinned executable: target/crystal-optics-review/integrated-binary/crystal-preview.exe,
  SHA256 2197A063D212AC027357B047AEF4241B65CE4F899A2E2AF2AE37E399722A7BF4.
- Native crystal review: target/crystal-optics-review/finished. Embedded shader
  receipt 15ec2ccb8f8101d1, build_match=true, dev_override=false. Inspected
  02-side.png, 05-front.png, 09-night.png and 14-mined.png; 07-ice.png is the ice
  view. The repeated ridgeline triangles are removed; broad exit-facet changes
  and the approximate hidden backdrop remain visible.
- Final mining again removed 66 cells, leaving core=Air, occupied=178,
  signature=387005044ef60165, captured=false. Save/reload evidence above is from
  pass3, not a new persistence-format change or a second final-build reload.
- Final torch-only colour refinement was made after the integration build.
  All 28 composed WGSL programs passed again. Native torch review loaded the
  frozen world/fire shader files from final-torch-shaders; receipt
  ff9c5242bd2aeb71 matches the final filtered validation receipt. It is a reviewed
  shader override, not a claim that the pinned executable embeds this last tint.
- target/torch-flame-review/crystal-final-torch contains 64 motion frames at
  0.125 s intervals and torch-motion.mp4. The final flame body stays connected
  while heat and tips move; the smaller stepped fuel crown is shared by held and
  placed meshes. No user saves were touched.


## Torch preference correction — 2026-11-16

The user rejected the slimmer handle, continuous leather grip and altered wrist turn.
Restored the original held and placed shaft (0.045 m half-width before held scaling),
three leather bands (0.051 m), collars (0.061 m), and held turn [0, -0.55, 0.12].
Finger presets remain unchanged. Flame height is now 0.85 in assets/fire_style.ron.
The non-coplanar coal shell fix remains.

Native verification:
- target/torch-detail-review/original-form.exe, SHA256
  2281EC8501DBCA02FD41D0BEDD9E11C182DE97B9706B49DC5042F58E97ACF685.
- This is a visual-review build with unoptimized application code and existing
  optimized dependency libraries. It bypassed the contended shared Cargo lock;
  it is not a performance acceptance build or an installed replacement.
- Both native runs reported world shader c546a1947397158f,
  build_match=true, dev_override=false.
- target/torch-flame-review/original-restored: 12 retained benchmark images.
  Inspected close-ups at frames 006, 014, 025 and 039.
- target/torch-flame-review/original-restored-motion: 24 retained benchmark images,
  forehand clip with 0.025-second pose steps. Inspected rest, windup, contact and
  return; the original grip and torch move together.
- target/torch-detail-review/restored-closeups.png,
  restored-motion-poses.png and restored-motion.mp4 show the actual captures.
  The video preserves frame-index timing; dropped captures are not interpolated.
- No crown surface flicker observed in the inspected sequence. This is a bounded
  native visual review, not a guarantee for every camera angle or a claim that
  the rejected finger/handle redesign was retained.
- Discarded only this chat's obsolete preview executables and duplicate
  OneMeter captures when disk space ran out. Retained the benchmark evidence.
  No user saves were touched.
