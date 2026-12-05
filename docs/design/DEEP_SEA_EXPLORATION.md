# Deep-sea exploration preparation

Status: framework and procedural art preparation; not a released biome update.
Requested 2026-11-15. Preserve the existing water rules, distant-underwater
anti-stretch fix, stylization, and entry-level hardware budgets.

## Direction and influences

- Subnautica and Subnautica 2: inspiration for ecological tension, readable
  creature territories, depth-gated expeditions and discovering an unfamiliar
  ecosystem. These are design goals, not claims of feature parity with either game.
- Jules Verne, *Twenty Thousand Leagues Under the Seas*: observation windows,
  specimen logs, expedition instruments, navigation, pressure and resource planning.
- Disney's *Atlantis: The Lost Empire*: selective inspiration for monumental
  submerged ruins, geometric mechanisms and luminous navigation accents. Apply
  this to particular ruins and expedition artifacts, not the entire game's style.
- Make original silhouettes, symbols, machinery and environments. Living fauna
  should read as animals rather than mechanical vehicles or copies of film/game creatures.
- User art correction: this is a horrifying, anatomically recognizable squid,
  not a cute companion and not an exercise in excessive detail. Match the
  established voxel art style. Prioritize a streamlined mantle, dark lateral
  eyes, long capture tentacles and committed predatory movement. No bright eye
  rims/catchlights, eyebrows, decorative skin studs, arbitrary armor or neon.
  Use restrained countershading and silhouette; horror comes from animal scale,
  anatomy and behavior rather than cartoon facial expressions or added teeth.

## First framework

`crates/app/src/world/adventure/marine.rs` owns review-only kinds 900–903:
reef, hunting, giant and colossal squid. They share a host-owned state machine:
cruise → mantle inflation/aim → committed jet → feeding-tentacle capture → recovery.
Injured squid can retreat mantle-first. Damage occurs once per capture; a miss,
stagger, lost target or dry target cancels the opportunity. The first half of
preparation tracks; the second half commits, giving a lateral dodge window.
Recovery exposes the mantle. No unavoidable player latch is implemented.

The procedural rig has a tapered mantle, paired fins, eight arms and two longer
feeding tentacles. Inflation, contraction, fin oscillation and tentacle extension
read simulation state. Rendering never advances attacks. Sizes, HP and speeds
are game tuning, not scientific measurements. A colossal squid is an ambush and
short-burst interpretation, not simply the fastest small squid enlarged.

No natural spawns are enabled. Numeric review kinds are accepted by the existing
`VOXEL_ENEMY_REVIEW_KINDS` facility; its terrestrial arena is for silhouettes,
not proof of underwater combat. A wet, resident review habitat and giant-body
hit shapes remain needed before promotion to playable. Multiplayer state has a
default for older snapshots; actual host/client and save/reload remain unverified.

## Reusable marine enemy contract

All future families should retain: resident-water habitat admission, bounded 3D
movement, explicit perception/attack/escape phases, a committed aim, one damage
event per window, interrupt/release conditions, difficulty-scaled recovery,
simulation-owned poses, and a shared damage/death path. Do not create separate
fluid simulations for fins, arms, ink or wake visuals.

| Future family | Locomotion and hunting interpretation | Combat and animation work | State |
| --- | --- | --- | --- |
| Cuttlefish | Fin hovering, concealment, two rapid feeding tentacles | Chromatophore warning patterns, approach/reveal/strike/recover; camouflage must retain close-range tells | Future, not implemented |
| Octopus | Benthic crawling and den ambush, arm-assisted capture | Contact-aware arms, mantle breathing, mantle-first escape; allow breaking contact and retreat | Future, not implemented |
| Crabs | Benthic walking, claw capture and defensive positioning | Separate left/right pinch tells, claw recovery, armor facing; lateral dodge and exposed joints | Future |
| Marine leeches | Species-specific fish ectoparasites; not all leeches feed on blood | Short attach attempt, visible removal cue, bounded attachment duration and damage ticks; no permanent control lock | Future |
| Mantis shrimp | Ambush with specialized striking appendages | Windup/strike/recoil; distinguish smashing and spearing species; pressure effects are visual cues, not free terrain destruction | Future |
| Morays and eels | Shelter ambush or undulatory swimming, by species | Den exit, committed bite, reverse retreat; no attacks through rock | Future |
| Jellyfish and siphonophores | Drifting tentacle contact, not pursuit AI | Clearly readable contact volume and current response; bounded tentacle representations | Future |
| Anglerfish | Sit-and-wait/lure hunting interpretation | Lure orbit, mouth-open tell, short capture reach, long recovery | Future |

These are extensible behavior families, not one generic chase AI with different skins.
Only squid is implemented now. Do not silently enable future families in spawn tables.

## Exploration and counterplay backlog

Depth zones need light, temperature, oxygen/air and pressure feedback before
hostile placement. Reserve predator territories and safe passages. Add original
wrecks, caves, specimen studies, navigation beacons and selectively styled ruins.
Equipment candidates: survey light, acoustic decoy, grapnel, pressure suit,
portable air, tether and submersible observation cabin. No full equipment or
vehicle system is implied by this framework delivery.

Squid: evade perpendicular to the committed jet; interrupt the inflation tell;
strike the mantle during recovery; break line of sight using actual terrain.
Tentacles should become damageable capture tools before any sustained grab is
enabled. Ink should be a bounded local visibility effect that respects water
ownership and cannot obscure HUD/escape cues indefinitely. Do not alter global
underwater fog or replace authored ocean effects for this feature.

## Efficiency and acceptance

- At most the existing 24 enemy slots, no new global scan or unbounded school.
- Movement has at most eight water-sampling steps per update, seven support
  probes per step. Unloaded water is unavailable, never procedurally generated.
- Current support probes are a prototype hull, not proof against all corner
  contacts. Swept body/arm collision and large-body targeting are release work.
- Rig cost stays fixed across sizes: a joined eight-sided mantle loft, bending
  diamond fins, dark lateral eyes, siphon, restrained countershading, eight
  five-segment arms and two seven-segment feeding tentacles with clubs.
  Segment rings share positions and omit hidden internal caps. No physics actor
  per segment; exact triangle counts are recorded by the native art exporter.
- Before natural spawning: wet-habitat traversal, blocked/dry-target behavior,
  no tunnelling, limb/body hit alignment, interruption, creative safety, save/reload,
  multiplayer authority and entry-level frame times need evidence.
- Compile receipts do not mean gameplay or visuals are accepted. No tests are
  run automatically unless explicitly requested; workflow checks use compile mode.

## Art and autonomous work

### Deep-ocean horror motion

The squid should feel like a watchful marine predator. Cruising follows a slow,
slightly offset approach with eased steering, small body roll and pulsed speed.
Mantle inflation, contraction, fin folding and feeding-tentacle extension blend
across action boundaries. Turns remain defined when the target is directly
behind the animal. Velocity eases into a strike, brakes into recovery and reverses
for mantle-first escape; existing resident-water collision bounds still apply.

Arms carry tipward waves with different phases and a slower secondary curl.
Fin bends lag behind their tips, and larger animals undulate more slowly.
Keep these motions restrained: the horror comes from a recognizable animal
quietly approaching, then committing to a sudden feeding strike. No twitching,
rubber stretching, human expressions or arbitrary monster anatomy. Attack aim
stops tracking halfway through the tell and commits to the achieved heading.
Recovery and the single damage window remain readable and interruptible.

Motion uses scalar blends and fixed stack joint arrays, not limb actors, extra
triangles or particles. New pose fields default when loading older saved state.
Compile and still-art evidence do not establish temporal smoothness: review a
full stalking/strike/miss/recovery/escape sequence underwater, frame pacing and
multiplayer interpolation before accepting the horror presentation.

`node tools/axiom-dev/marine-art.mjs render` creates a headless concept gallery:
four profiles × six action poses × three views. `watch` regenerates only when
the profiles, rig, design notes or art generator change; `status` reads its receipt.
Output: `target/axiom-dev/marine-art/index.html`, SVG assets and `receipt.json`.
The game binary accepts `--marine-art-export=target/axiom-dev/marine-art/native`
and exports the actual rig without creating a window, world, GPU or save. The
gallery uses those vertices only when both embedded native source files match
the current source; otherwise it retains the previous gallery and records
`Awaiting native export` in `pending.json`. It never substitutes a cute or rough
illustrative prototype for the authored model.
These are CPU-lit design previews, not screenshots of the native shaders or
evidence of hitbox, multiplayer or combat behavior.

Dev-tool automatic missions should refine the existing marine source and rig,
with compile checks and reversible publication. Keep revision/ownership gates;
do not disable them to make a queue look unblocked. Record the actual mission
phase and any shared-lane wait separately from the active headless art worker.

## Biological grounding

- Smithsonian Ocean: [cephalopod locomotion and anatomy](https://ocean.si.edu/ocean-life/invertebrates/octopuses-squids-and-relatives).
- MBARI: [specialized deep-sea squid luring behavior](https://www.mbari.org/news/a-deep-sea-squid-with-tentacle-tips-that-swim-on-their-own/).
- Te Papa: [colossal squid feeding and uncertainty](https://www.tepapa.govt.nz/digital-museum/explore-digital-museum/colossal-squid/life-and-habits-colossal-squid/how-colossal).
- Monterey Bay Aquarium: [octopus shelter and camouflage](https://www.montereybayaquarium.org/animals-the-ocean/animals-a-to-z/giant-pacific-octopus).

Use further species-specific research before implementing crabs, leeches and
other families; the table's combat hooks are proposals, not universal biology.
