# Torch flame depth review — 2026-11-16

## Follow-up: return toward the sparser reference

The user preferred the earlier, slightly sparser flames. On the newer temperature-controlled fire implementation, tuned `assets/fire_style.ron` to width 0.90, fullness 0, root/tip erosion 0.20/0.62, curl 0.80, brightness 0.94 and upper detachment 0.85. The shader now varies temperature across a small radial core and rising density instead of collapsing most of the flame into one yellow palette step. No geometry or temperature simulation was changed in this follow-up.

Native review used `target/torch-sparse-review/tuned-review.exe` (copied from the existing tunable-fire build) with the frozen shader override; runtime shader hash `16276b69838a616c`. Final settings are retained in `target/torch-sparse-review/after.ron`. `target/torch-flame-review/sparse-anchored-final/OneMeter-025.png` and `OneMeter-032.png` show held, standing and wall flames in different poses at 1920×1080 / full render scale / cloud divisor 2. The run completed successfully. This is visual verification, not a frame-rate certification; the final shader has not been embedded in a newly rebuilt launcher. The review launcher also now removes absent environment switches instead of setting empty strings, avoiding an unintended tuning panel in captures.

Acceptance: preserve the user's preferred bright golden pixel flames, irregular tongues and sparse embers; make held and mounted flames consistent, remove overlapping/folding flame faces, and inspect native game captures at full resolution. The reference is `codex-clipboard-32bfcf0e-c7bc-4ede-83cb-889edd63f7b2.png`. Existing torch dimensions, inventory behavior and other fire materials remain compatible.

## Change

- Shared flame mesh unions three connected, tapering pixel tongues before emitting exterior faces. Removed the floating cap lobes.
- Every horizontal flame slice now moves coherently; removed lateral per-vertex phases and the vertical wave that could fold adjacent faces together.
- The shader retains the flame body instead of cutting holes that expose empty back faces. Small breakup is restricted to the tip. A seven-step golden core and cooler orange exterior express depth while preserving pixel styling.
- Retained the existing coal shell clearance outside the fuel crown. Held and mounted torches use the same geometry and shader.
- The existing torch review launcher now defaults to 1920×1080, 100% render scale and cloud divisor 2, with clouds enabled.

## Evidence

Artifacts: `target/torch-depth-review/`. The Rust geometry build completed successfully (`build.log`); its build step validated 28 composed shaders. The final color adjustment was validated and rendered through the native shader override, recorded as runtime world hash `78486d07729d1344`. The frozen binary, exact shader snapshot and hashes are retained alongside camera manifests and logs. The final shader is in source; the frozen binary requires the recorded shader override to reproduce the final color.

`golden-night/frames/OneMeter-013.png` and `OneMeter-079.png` show held, standing and mounted torches at different animation times. The inspected frames retain coherent silhouettes, warm bright cores, orange edges and sparse embers, without the original broad floating caps or visible body holes. Native captures are sampled animation evidence, not a guarantee against every possible viewing angle.

`golden-oblique/frames/OneMeter-060.png` and `OneMeter-083.png` also retain all three torch types from an angled camera, with distinct flame poses and no visible overlapping flame faces in the inspected frames. Both final native runs completed successfully. A second source rebuild was canceled while waiting on another build's directory lock; final shader verification used the recorded override rather than claiming a newly embedded executable.

The short front capture run reported 188.84 FPS average, 9.187 ms p99 and 16.730 ms maximum frame time; GPU passes averaged 4.602 ms. This is a small fixture with screenshot readback, not stable-144-FPS acceptance or a controlled before/after performance comparison. The separate crystal preview was left running as requested. No quality reduction or new rendering pass was introduced.

Reproduce the final appearance with the frozen executable and `shader-snapshot` using `target/torch-depth-review/run.ps1`; the script pins the held torch through the existing `VOXEL_REVIEW_HELD=torch` hook. Production review tooling is `tools/Review-TorchFlames.ps1`.
