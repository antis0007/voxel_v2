# Autonomous agent prompt guidance

Updated 2026-11-16 from the owner's request for decisive execution, less process, plain English and better restraint.

## Working philosophy

One owner completes the authorized outcome. The prompt should carry the goal, relevant context, compatibility constraints and observable acceptance. The agent chooses routine reversible details, resolves accessible dependencies, and delivers the simplest complete change. It should not turn an implementation request into a plan, a stub, or a succession of approval requests.

Existing authorization carries forward. Related code and documentation can be prepared together. An audit marked Reported supplies findings; it does not create an additional sign-off requirement. A real enforced permission boundary, live lock, source conflict or explicitly requested review still applies. The agent names the concrete constraint instead of inventing an approval process or bypassing one.

Use read tools and existing recovery before returning a missing-context result. An excerpt-only provider cannot fetch more source; its exact `Missing source context:` response requests the runner's recovery path. A tool-enabled recovery agent should follow the callers itself. Neither should pretend it can access unavailable tools.

Match the assignment to the available editing tools. Bounded missions allow five small replacements per candidate; a cross-system rebuild may need one workspace-capable owner using the same AXIOM Dev discovery and native review tools. Do not repeatedly ask an excerpt-only runner to complete work its edit contract cannot represent. Keep the outcome intact when changing the execution route.

Keep user-facing design separate from internal reasoning. Match supplied references and preserve authored effects. Labels, warnings and explanatory copy earn their space by helping the user act. The report leads with the outcome, relevant evidence and a material gap, rather than a work diary. Output limits are ceilings, not quotas. Fixing a mistake does not authorize email, chat or other notifications to third parties.

## Prompt owners

| Owner | Responsibility |
| --- | --- |
| `agent-prompts.mjs` | Shared execution style and a shorter focused-review style. Caller-specific scope and structured output remain authoritative. |
| `agent-runner.mjs` | Workshop candidates, mission planning and repair audits. Prefer one complete step; split only for real dependencies or source budgets. |
| `workflow-source.mjs` | Follow missing source owners and return a complete step candidate within the existing edit limits. |
| `parity-execute.mjs` | Source-backed repair, investigation and explicitly configured second-provider review. |
| `parity-provider.mjs` | Medium effort by default; explicit caller reasoning values remain supported. |
| `improve-cli.mjs`, `.claude/agents/improver*.md` | Bounded one-file chores with the same ownership principle and their existing reply/compile contracts. |

Routine workshop candidates and planning retain low effort. Audits, decision-backed candidates, source recovery and parity repairs use medium; the explicit passing-check review stays low. Do not select high effort merely because a task is autonomous or uses one provider. More expensive reasoning should be a deliberate choice for a difficult unresolved problem, not a standing default.

The shared wording is intentionally short. Replace conflicting instructions at their owner rather than appending a new layer of prohibitions. Do not impose extra reviews, agents or stages through prose. Existing user-selected review passes, budgets, frozen checks and publication rules remain in force.

## Research behind the changes

These are practitioner observations, not controlled comparisons or guarantees about model behavior.

- [Matt Shumer, Fable 5.2 review](https://somethingbig.ai/fable-5-2-review): ownership, low/medium effort, restrained design, plain reporting and avoiding accumulated process informed the common style. The supplied review excerpt is the principal user guidance.
- [Peter Steinberger, Shipping at Inference-Speed](https://steipete.me/posts/2025/shipping-at-inference-speed): understanding the owning code and closing the implementation feedback loop informed targeted source recovery and outcome-based completion.
- [Max Woolf, An AI agent coding skeptic tries AI agent coding](https://minimaxir.com/2026/02/ai-agent-coding/): concrete constraints, visual references and the limitations of unobserved UI behavior informed style matching and honest evidence reporting. We do not adopt a standing instruction to run more tests; this repository's explicit validation authorization still controls.
- [Boris Tane, How I Use Claude Code](https://boristane.com/blog/how-i-use-claude-code/): retain user corrections and concrete references through implementation. His mandatory plan-approval workflow is a different operating preference; it is not added to AXIOM's authorized autonomous missions.
- [Claude Code team interview hosted by Simon Willison](https://simonwillison.net/2026/Jul/21/cat-and-thariq/): the discussion of shorter prompts and excessive negative instructions supports keeping the shared policy compact. This is interview evidence, not a universal prompting law.

## Evidence and activation

This change updates prompt assembly and default effort, not permissions, locks, source scope, acceptance checks, publication rules or provider selection. No new model evaluations, test suites, games or background missions are launched to validate wording. Syntax inspection can verify that the JavaScript parses; it cannot establish fewer stalls or better model judgment.

Already-running provider calls retain their submitted prompts. New wording applies when the worker has loaded the updated modules and submits subsequent calls. Do not interrupt an active mission merely to refresh prompt text. Assess later normal runs by outcome completion, avoidable approval stops, recovered context gaps, useful report length and regressions; a shorter run alone does not prove an improvement.

This pass implements agent-tooling behavior rather than a gameplay feature. No mod-parity capability is promoted on the strength of prompt edits.
