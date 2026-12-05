# Sky, cloud and sunset missions (2026-11-26)

Three Automatic-mission requests for the Axiom dev panel, written from the owner's sixteen reference photographs (`docs/art/SKY_REFERENCE_20261126.md`) and a read of the current sky and cloud shaders.

They are not submitted. The dev panel was not running when they were written (`workflow-cli list` returned "fetch failed"), and starting it can resume other queued work. To submit, with the panel running:

```
node tools/axiom-dev/workflow-cli.mjs update < docs/plans/sky-20261126/01-sky-transport.json
node tools/axiom-dev/workflow-cli.mjs update < docs/plans/sky-20261126/02-cloud-light.json
node tools/axiom-dev/workflow-cli.mjs update < docs/plans/sky-20261126/03-thin-cloud-night-overcast.json
```

Each creates a mission with a reviewed plan, `publication: review`, `checks: compile`. Nothing runs until `start`.

## Status

Mission 01 was implemented directly on 2026-11-26: see `MISSION_01_RESULTS.md`. Do not submit `01-sky-transport.json`. Mission 02 should begin with the adaptation gain for cloud sunlight (results file, open item 2).

## Order

1. `01-sky-transport` (9 steps): capture shots S1 to S8; one sun irradiance for sky and cloud; twilight from the LUT alone; sky grades default off; sun disc colour and refraction flattening; aerosol aureole; postprocess leaves sky chromaticity alone.
2. `02-cloud-light` (8 steps): cloud sunlight from transmittance at the sample's altitude; authored cloud colour mixes removed; directional sky ambient; long light paths at low sun; droplet Mie phase function; two audits (cloud beyond 16 km, temporal accumulation) whose reports become follow-up missions.
3. `03-thin-cloud-night-overcast` (8 steps): cirrostratus veil and long fibres; moonlight as reflected sunlight; moonlit cloud; diffraction corona; iridescence; 22 degree halo; transmitted overcast light; stratiform bands.

## Things to know before starting

- Target lines were pinned against the working tree of 2026-11-26. A step whose target has moved stops at preflight; re-pin after reading the new source.
- Mission 01 steps 4, 5 and 9 and mission 02 steps 1, 2 and 6 switch off or remove parts of the earlier "John Martin" sky and cloud grade (`martin_vault`, `martin_cloud`, `sublime_grade` on sky pixels). That follows the 2026-11-26 instruction (no hue shifts). Ground grading is untouched.
- Clouds get darker at dusk after mission 02 step 1 and stay that way until steps 3 and 4 land. Review that mission as a whole.
- The Mie phase fit coefficients (02 step 5) and the Bessel approximation (03 step 4) must be taken from the cited sources, not from a model's memory.
- Every acceptance line names a capture. The compile check does not look at pictures; a person or a capture-capable session has to run the shots.
- Regenerate the JSON after editing with the generator kept beside it: `python docs/plans/sky-20261126/make_sky_missions.py docs/plans/sky-20261126`. It enforces the tool limits (1,600 characters per task, 700 per acceptance, five paths, twelve steps).
