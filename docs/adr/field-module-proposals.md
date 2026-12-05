# ADR: disintegration, reflection and slow-time field modules (A07-04)

Status: proposal. No code reads this yet.

## Rules
- Each module is a row on the shared field evaluator (shape, filter, operation, integer cost). No new solver.
- Disintegration: declared conversion only. A row names the source material and the output item, and runs at a fixed rate per fixed step. Cells are visited in sorted (x,y,z) order so repeated runs match.
- Reflection: a row sets `reflect_pct` of incoming beam or projectile energy, using a seeded hash for the roll. No wall clock.
- Slow-time: a per-field tick divisor (2..8). Only machines and items inside the shape skip steps; world time and the player are untouched.
- Operation order: filter, then conversion, then reflection, then slow-time, then cost. Cost is paid first; an unpaid field does nothing.
- Every module is off unless its system flag is enabled in world rules.

## Open
- Save fields for field state.
- Interaction with the budget governor quotas.
