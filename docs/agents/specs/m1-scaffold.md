# Milestone 1 Spec: Workspace Scaffold, Core Traits, SQLite Schema & Git Plumbing

- **Branch**: `feat/m1-scaffold`
- **Status**: Completed

## Goals
1. Establish an `Apache-2.0` licensed Cargo workspace (`skit-core`, `skit-daemon`, `skit-cli`) coordinated by `pixi.toml` and `pyproject.toml` (`uv` + `ruff` + `pytest`).
2. Establish steering & agent workflow docs (`AGENTS.md`, `CLAUDE.md`, `docs/glossary.md`, `docs/adr/`, `docs/agents/`).
3. Implement `skit-core` foundations with thorough unit tests:
   - `config`: Tailscale-first defaults (`127.0.0.1:7470`), isolated data paths, runner selection (`systemd` | `bwrap` | `kubernetes`).
   - `traits`:
     - `AuthProvider` (local/invite + future Google OIDC provider hook)
     - `BackupTarget` & `BlobStore` (`rclone`/`rsync`/local atomic snapshots + future per-user Google Drive hook)
     - `HarnessRunner` + deterministic **Kubernetes `batch/v1` Job + `NetworkPolicy` manifest builder** (`KubernetesJobSpec`) and `BwrapRunner` configuration.
   - `db`: Bundled SQLite store with WAL mode, `foreign_keys = ON`, versioned migrations for all v0.1 tables, CRUD smoke methods, and atomic `VACUUM INTO` snapshot helper.
   - `git`: Standard `git` plumbing wrapper (`BareRepo`) supporting bare repo creation, strict identifier/ref validation, `refs/heads/*`, `refs/petri/*`, `refs/nudges/*` operations, and `git bundle` creation/verification.
   - `safety`: `FlushRequest` / `FlushGuard` enforcing explicit target + `--dry-run` or `--force`.
4. Wire minimal compiling `skitd --version`/`--check-config` and `skit` CLI skeletons plus initial `pytest` scaffold contract tests.

## Verification
- `pixi run check-all`
