# Agent Workflow (`docs/agents/workflow.md`)

Adapted from disciplined agent workflow habits (`mattpocock/skills`, MIT):

1. **Clarify before building**: Surface ambiguities, host constraints, and trade-offs up front; record durable choices in `docs/adr/`.
2. **Small, dependency-ordered slices**: Deliver one vertical milestone per branch (`feat/m1-scaffold`, `feat/m2-daemon-cli`, etc.). Never commit feature work directly to `main`.
3. **Spec-first for each milestone**: Maintain a concise spec under `docs/agents/specs/` naming scope, interfaces, and verification commands.
4. **TDD & continuous verification**: Write failing or contract-enforcing tests alongside implementation; run `pixi run check-all` before completing any slice.
5. **Post-milestone retro**: Append concrete findings, surprises, and guardrail upgrades to `docs/agents/retro-log.md` and fold recurring rules back into `AGENTS.md`.
6. **Forge-agnostic conventions**: Specs, nudges, and tickets live in plain Markdown under `docs/agents/` so SkitHus workflows never hardcode GitHub.
