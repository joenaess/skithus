# TDD & Verification Checklist

Before declaring any milestone or PR ready:

- [ ] **Formatting**: `pixi run fmt` passes with zero diffs.
- [ ] **Rust lints**: `pixi run clippy` passes with `-D warnings` and `unsafe_code = "forbid"`.
- [ ] **Rust unit tests**: `pixi run test-rust` runs and passes; test counts are verified non-zero.
- [ ] **Python lint & format**: `pixi run lint-py` (`ruff check` + `ruff format --check`) passes.
- [ ] **Python integration tests**: `pixi run test-py` runs against real temporary repos / ephemeral `skitd` instances and explicitly asserts expected tests ran (no silent skips).
- [ ] **Safety guards**: Destructive commands (`flush`) have negative tests proving refusal without explicit target + `--dry-run`/`--force`.
- [ ] **Coexistence check**: No hardcoded active GB10 ports (`8081`, `8082`, vLLM range) and no mutable runtime state written inside the repository tree.
- [ ] **Secrets check**: `git status` contains no `.env`, tokens, keys, or `.db` files.
