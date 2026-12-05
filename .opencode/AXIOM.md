# Axiom in OpenCode

- CLAUDE.md above was written for Claude Code. Where it names Haiku helpers, use the `lookup` subagent (no charge) for narrow lookups and `explore` for wider searches.
- The path contracts in `.claude/rules/` are added to this session by themselves the first time a tool touches a matching path. Do not load them by hand.
- `axiom_limits` shows what is left on every AI source (Claude plan, Antigravity plan, NVIDIA, OpenRouter, swarm budget). Check it before starting long or parallel work and when a provider reports a limit; follow its routing lines.
- `axiom_second_opinion` asks a Google model through the Antigravity plan for a read-only review of a diff or an answer about named lines. It is capped at a few calls a day: batch questions into one call.
- `axiom_gaps` reads the gap critic: vision models (NVIDIA Nemotron, Google Neon) grade game stills against the craft bar all the time while the swarm runs. action list shows open visual and performance gaps worst first, brief gives the work order for one, look captures and grades a scene now. Before a rendering change, read the gaps for that area; after it, look at the same scene again. `/gaps` prints the board.
- At a coherent checkpoint run `python -I scripts/workflow.py verify` (state: `python -I scripts/workflow.py status`). Required checks come from the actual diff.
- The memory index above lists notes kept by Claude Code sessions. Read a topic file from that folder when its line is relevant. Do not edit that folder.
