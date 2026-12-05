# Sprite foliage wind: pixel-art tree animation

Sprite work reference for trees, bushes, canopy clumps, gusts and wind animation. Knowledge integration only; no runtime foliage change is implemented by this note.

Source: [SpriteCook: How to make pixel art trees move in the wind](https://www.spritecook.ai/blog/pixel-art-trees-wind-animation), published 2026-11-10, reviewed 2026-11-16. Commercial tutorial, not an Axiom benchmark. No code or artwork copied; no reusable code/art license established from the article. Review rights before importing any assets or source. No SpriteCook service connection, upload or purchase is authorized by adding this reference.

## Source takeaways

Separate sturdy wood from moving foliage masses, with a dark interior layer covering opened gaps. Use discrete art-pixel poses, nearest sampling, coherent position-driven phase and quiet intervals between localized gusts rather than independent jitter. Let outer foliage move more than inner foliage; thin conifers can respond by branch tiers. Keep rest alignment exact and assign outlines to the moving mass they belong to. The article's resolution, timing and displacement values are examples for its 2D scene, not engine defaults.

## Axiom adaptation and acceptance brief

Use the existing sprite editor and asset registration; this is a candidate for sprite foliage or distant impostors, not permission to replace editable voxel trees with billboards. First identify the selected asset, native renderer, existing weather owner, pixel density, atlas bounds and LOD transitions. Do not create a second authoritative wind simulation.

Prototype one original owned asset in a reversible draft. Record masks, anchors, layer order and the shared wind input explicitly; keep collision, picking, world generation and saves unchanged. A palette-based automatic split is only a suggestion: review unusual bark/leaf colors and silhouettes by eye. Prefer bounded batched presentation data over one engine entity or draw call per leaf cluster.

Acceptance evidence: rest composition equals the source; no holes, detached outlines or atlas bleed at extreme poses; transitions remain readable near and far; quiet air settles; neighbouring plants agree on gust direction. Compare matched fixed-camera clips at target voxel scales and frame rates. Record actual GPU/CPU cost, draw calls and memory against the unanimated baseline. Do not describe unmeasured animation as free or ready to ship.

## Using this in dev tools

Open Sprite Studio > Foliage wind guide, or search Notes for "sprite foliage wind". Use the note's Ask AI action to attach it, then attach the actual sprite source and renderer before asking for changes. Suggested task: "Assess this sprite for a reversible foliage-wind preview using the linked reference and Axiom acceptance brief. Identify existing owners and missing evidence before editing; report unsupported rendering paths instead of inventing them."

Related: [[docs/ART_WORKFLOW.md|Art workflow]], [[tools/axiom-dev/sprite-editor.mjs|Sprite editor]], [[tools/axiom-dev/sprite-usage.mjs|Sprite usage discovery]].
