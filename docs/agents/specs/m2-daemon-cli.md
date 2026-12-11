# Milestone 2 Spec: Repo Agent/Skill Scaffolding, `skitd` HTTP/Smart Git & `skit` CLI

- **Branch**: `feat/m2-daemon-cli`
- **Status**: Completed

## Goals
1. **Default Agentic Repo Scaffolding (`skit_core::scaffold`)**:
   - Every newly created repository (via `skitd` API or `skit init`) receives an initial commit containing:
     - `LICENSE` (`Apache-2.0` default), `README.md`, `.gitignore`, `.env.example`
     - Hierarchical agent & skill Markdown layout:
       - `AGENTS.md`, `CLAUDE.md`, `docs/glossary.md`, `docs/adr/0001-initial-stack.md`
       - `docs/agents/README.md`, `docs/agents/workflow.md`, `docs/agents/linting.md`
       - `docs/agents/specs/0001-bootstrap.md`, `docs/agents/retro/retro-log.md`
       - `docs/agents/skills/README.md`
       - `docs/agents/skills/continuous-testing/SKILL.md`
       - `docs/agents/skills/lint-and-quality/SKILL.md`
       - `docs/agents/skills/slice-and-retro/SKILL.md`
     - Stack-aware environment, linting, and testing defaults:
       - `python`: `uv` (`pyproject.toml` with `ruff` + `pytest`), starter module & `tests/test_smoke.py` (optional `pixi.toml`)
       - `rust`: `Cargo.toml` (`Apache-2.0`, `clippy` pedantic + `unsafe_code = "forbid"`), starter `src/lib.rs` with unit tests (optional `pixi.toml`)
       - `python-rust`: `pixi.toml` + `uv` (`pyproject.toml` with `ruff` + `pytest`) + `Cargo.toml` (`clippy`/`rustfmt`/`cargo test`) + starter tests
       - `generic`: `pixi.toml` + agent/skill docs
2. **Local/Invite Auth + API Tokens (`skit_core::auth`)**:
   - Implement `LocalAuthProvider` (`AuthProvider` trait) with Argon2id password hashing, SHA-256 hashed high-entropy bearer tokens (`skit_<hex>`), single/multi-use invite codes, and Basic/Bearer auth extraction.
3. **`skitd` HTTP + Smart Git Server + Markdown Web UI**:
   - Bind to configured address (Tailscale IP default; `127.0.0.1:0` in tests; prints actual bound address on startup).
   - Endpoints: `/healthz`, `/api/v1/bootstrap`, `/api/v1/invites`, `/api/v1/register`, `/api/v1/me`, `/api/v1/repos`, `/api/v1/repos/{owner}/{name}/petri`, `/api/v1/repos/{owner}/{name}/nudges`, `/api/v1/repos/{owner}/{name}/nudges/{number}/weld`, `/api/v1/repos/{owner}/{name}/flush`.
   - Authenticated Smart HTTP Git (`/{owner}/{name}.git/{*path}`) backed by `/usr/lib/git-core/git-http-backend`.
   - Lightweight HTML/Markdown UI (`/`, `/ui/{owner}/{name}`, `/ui/{owner}/{name}/doc/{*path}`) using `pulldown-cmark` and playful toilet/`bajs` copy.
4. **`skit` CLI**:
   - `skit init` (local or remote repo creation with stack selection & agent/skill scaffold)
   - `skit petri`, `skit nudge`, `skit weld`, `skit flush` (guarded), `skit k8s-preview`.
5. **End-to-End Integration Tests (`tests/integration/test_m2_daemon_and_git.py`)**:
   - Ephemeral `skitd` server, real `git clone`/`push`/`pull`, generated scaffold verified with real `ruff` & `pytest`, `petri`/`nudge`/`weld`/`flush` flows, and Markdown UI assertions.

## Verification
- `pixi run check-all`
