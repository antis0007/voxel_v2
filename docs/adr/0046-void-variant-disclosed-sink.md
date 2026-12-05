# 0046 Void variant is a disclosed sink

Status: proposed

A void-variant machine never erases matter silently. Each voided item is
counted in `Production::voided` (reported as `failure_ledger.voided_items` in
inspect world) and charged `VOID_COST_PER_ITEM` units, the fixed cost returned
by `Production::void`. The cost is a stub constant; the intended source is a
row in `assets/recipes.ron` (not yet added). The tally is memory only, not
saved. Remaining: void machine kind, recipe cost row, generator gate if any.
