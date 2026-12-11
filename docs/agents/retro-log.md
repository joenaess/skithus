# Retro Log (`docs/agents/retro-log.md`)

Record post-milestone learnings and concrete improvements to checks or steering docs here.

## 2026-12-11 — Pre-M1 Host Inspection
- **Observation**: Target Linux `aarch64` host runs active GPU/LLM services using significant RAM/GPU. `libsqlite3-dev`, `rustc`, `pixi`, `rclone`, and `kubectl` were not installed globally; `docker` socket is root-restricted while `systemd-run --user` and `bwrap` are available.
- **Adjustment**:
  - Standardized on `rusqlite` (`bundled`) to remove host SQLite header dependency.
  - Capped `CARGO_BUILD_JOBS=4` in `pixi.toml` to respect running GPU/LLM workloads.
  - Designed `HarnessRunner` around **Kubernetes `batch/v1` Jobs** (user preference over Docker) plus zero-root **`bwrap`** fallback.

## 2026-12-11 — Milestone 1 (`feat/m1-scaffold`)
- **What went well**: `pixi` + `rustup` + `uv` composed cleanly on `aarch64` GB10; `rusqlite` (`bundled`) compiled without system SQLite headers; `rclone v1.76.0` is pinned via `pixi.toml`.
- **Catch & guardrail upgrade**: Rust 1.100 enables `cargo::unused_dependencies` by default, and `pixi run test-py` needed an explicit `depends-on = ["build"]` so integration tests never run against stale or missing debug binaries. Updated `pixi.toml` accordingly.

## 2026-12-11 — Milestone 2 (`feat/m2-daemon-cli`)
- **What went well**: Wrapping `/usr/lib/git-core/git-http-backend` gave native `git clone`/`push`/`pull` + `refs/petri/*` + `refs/nudges/*` support with minimal code, and running `ruff` + `pytest` inside our integration test against freshly scaffolded repos caught formatting/lint issues immediately.
- **UX & style upgrade**: Standardized on `Apache-2.0`, credited **Jonas Lind / HejAI AB** (`NOTICE`, manifests, UI footer), shortened generated `AGENTS.md`/`SKILL.md` templates for quick scanning, and added a plain zero-JS `/ui/new` repo creation form with standard defaults.

## 2026-12-11 — Milestone 3 (`feat/m3-sandbox-backup-license`)
- **Ubuntu 24.04 AppArmor discovery**: Continuous unit testing caught that `bwrap` fails under Ubuntu 24.04's default unprivileged-userns AppArmor restriction (`setting up uid map: Permission denied`), whereas `systemd-run --user` provides sanctioned kernel cgroup v2 memory/CPU/task caps (`MemoryMax`, `MemorySwapMax=0`, `CPUQuota`, `TasksMax=64`, `NoNewPrivileges=yes`, `RuntimeMaxSec`) with zero root privileges. Added `SystemdSandboxRunner` as the default local sandbox alongside `KubernetesJobRunner` (`batch/v1` Job + default-deny `NetworkPolicy`) and `BwrapRunner`.
- **Agentic layout upgrade**: Removed vendor-specific `CLAUDE.md` in favor of token-saving progressive disclosure: root `AGENTS.md` + `SKILLS.md` + per-module `AGENTS.md` (`src/AGENTS.md`, `tests/AGENTS.md`) + focused `docs/agents/skills/*/SKILL.md`. Added `--blank` and `-i` step-by-step setup to `skit init` and `/ui/new`.

## 2026-12-11 — Milestone 4 (`feat/m4-deploy-oidc-ci`)
- **What went well**: Making OIDC endpoints configurable via env vars enabled a 100% deterministic local mock-Google OAuth2 integration test verifying CSRF state, `hejai.se` domain allowlist rejection/approval, `drive.file` scope auto-enabling `SkitHus-Backups`, and Funnel UI auth gating without external network calls.
- **Deployment clarity**: Documented the Google Sites subpath limitation (`hejai.se/skithus` link/redirect vs. Cloudflare Worker proxy vs. `skithus.hejai.se`) and paired `127.0.0.1:7470` + `SKITHUS_REQUIRE_AUTH_FOR_UI=true` for safe public `tailscale funnel` exposure.
