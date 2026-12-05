# Radeon 780M performance intake

Owner report, 2026-11-19: AXIOM performance on a Radeon 780M is horrible.
Severity: high player-reported playability issue, not an instrumented diagnosis.
Build/hash, FPS, resolution, quality/view distance, seed/scene, CPU/RAM, driver,
power mode and thermal state are unknown. Do not invent measurements or assume
that integrated-GPU bandwidth is the cause. RTX 4090 proof is not 780M proof.

Canonical work: ENG-REN-780M-01 through ENG-REN-780M-05 in ENGINE_OVERHAUL_MATRIX.md.
Baseline first; source audits may proceed without hardware, but gain claims,
default changes and acceptance require an on-device baseline and comparison.
Reuse existing ENG-ARCH-P01/P04/P06, ENG-MESH-06 and ENG-REN work; do not repeat
landed optimizations. Inspect current receipts and source before proposing edits.

Resource guard: no builds, cargo checks, tests, benchmark launches, new targets
or executable copies during this intake or while C/D are critically constrained.
Do not stop peers, delete evidence, alter saves, or reset swarm limits. Prepare
bounded capture instructions and source-led candidates now; defer hardware runs
until disk and device access are safe. Missing hardware is a recorded blocker,
not permission to substitute desktop results or repeatedly retry unchanged work.

Evidence route: same build/seed/camera/settings, cold versus warm traversal,
surface/city/cave, fast travel/reentry, and repeated mining/placement. Record CPU
and GPU stage time where supported, p50/p95/p99 frame time, 1% low, hitch counts,
resident/upload bytes, pending mesh queue and input-to-visible-edit latency.
Use existing perf routes and tools; unavailable counters must be named. Change
one factor per A/B; preserve world correctness, multiplayer authority and saves.
Success means measured lower bottleneck and hitch/interaction latency at a
recorded visual quality, not a nominal FPS promise or silently lowered gameplay.

## ENG-REN-780M-02 capture checklist (source-led, not measured)

Owner fields: `FrameStats` in `crates/app/src/render.rs` (`terrain_draw_calls`,
`shadow_draw_calls`, `shadow_redraw`, `shadow_trace`, `cloud_raymarch_passes`,
`cloud_temporal_passes`, `gpu_pass_total_ms`); per-vertex upload copy in
`crates/app/src/render/streaming/gpu_upload.rs` (CPU rewrite of every vertex,
`VOXEL_UPLOAD_BATCH_SCOPES=1` opt-in).

Capture on the 780M, same build/seed/camera/quality, 3 runs each, one factor
per A/B: (1) baseline surface scene; (2) shadows off; (3) clouds off;
(4) lower render scale; (5) view distance lowered. Record `gpu_pass_total_ms`
per pass, draw calls, upload bytes and p50/p95/p99. The pass whose removal
drops frame time most is the dominant candidate. If the adapter lacks timestamp
queries, `gpu_pass_total_ms` is unavailable: record that and use frame time only.
Bandwidth is a hypothesis until a pass A/B supports it. No default changed.
## Measured proxy, 2026-11-19 (Intel UHD 770, not the 780M)

Same machine's integrated GPU via `VOXEL_GPU_POWER=low`, release exe built
2026-11-19 02:45, Planet seed 74, 1920x1080, clear weather, static pose after
14 s warm-up, 6 s sample. A UHD 770 is slower than a 780M, so these are a
lower bound with the same cost shape, not 780M numbers.

| Run (one factor from baseline) | fps | terrain ms | post ms | triangles |
| --- | --- | --- | --- | --- |
| Baseline: scale 60 %, view 6, clouds/shadows/indirect off | 10.4 | 80.8 | 9.6 | 1.72 M |
| Scale 50 % (requests below 50 are clamped) | 12.7 | 63.8 | 9.5 | 1.72 M |
| View 3 | 11.3 | 72.8 | 9.6 | 1.15 M |
| Ground detail off | 11.3 | 72.7 | 9.6 | 1.14 M |
| Ground detail reduced | 10.8 | 76.9 | 9.7 | 1.44 M |
| Lean shading off | 9.6 | 88.1 | 9.6 | 1.72 M |
| Horizon skipped, orbital scene off, horizon 2 km | no change | 81 | 9.6 | same |
| Orbit motion | 8.1 | 95.0 | 9.9 | 1.99 M |
| Hills world | 5.6 | 157.0 | 10.4 | 4.14 M |

Reading: GPU-bound; CPU stages total about 5 ms. Terrain costs about 74 ns
per shaded pixel and 14 ns per triangle. Post-process is a fixed 9.6 ms at
window resolution. Planet cover refine took 24.3 s on 24 threads. The
integrated profile is applied only when no preferences file exists
(`main.rs`, `!preferences.from_file`). `[gpu-budget]` counted shared memory as
32 GiB dedicated. Not measured: the 780M itself, overdraw, per-stage shader
cost, load time on a laptop CPU.

Work rows: ENG-ARCH-L01 to L11 in `tools/axiom-dev/swarm-feeder.mjs`.

## Updated owner CPU priority, 2026-11-19

Generation and mid-game processing are still reported too slow. Follow [CPU generation and gameplay intake](CPU_GENERATION_GAMEPLAY_INTAKE.md). ENG-REN-780M-03 must separate warmed main-thread tick/idle scans and invalidation/rebuild costs from frontier streaming, reusing ENG-ARCH-P02/P04 rather than duplicating their owners. ENG-REN-780M-04 retains input/edit ownership: no synchronous terrain generation on input and no click-spam workaround. Cold creation and repeated sampling now have ENG-JOB-CPU-01/02. Read existing caches and receipts first. Paused workers retain ownership. No builds/tests/benchmarks or default changes now; source audit and bounded candidates only. Renderer quality cuts do not satisfy CPU optimization. Earlier UHD-to-780M speed ratios and claims of identical cost shape in this document are unverified assumptions, not measurements or a valid performance guarantee.