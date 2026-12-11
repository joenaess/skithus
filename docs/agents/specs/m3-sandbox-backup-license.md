# Milestone 3 Spec: Sandboxed Runners, `bajs-check`, `plunger`, `septiktank` & Token-Saving Repo UX

- **Branch**: `feat/m3-sandbox-backup-license`
- **Status**: Completed

## Goals
1. **Token-saving hierarchical agent/skill layout + easy new-repo UX**:
   - Replace vendor-specific `CLAUDE.md` with vendor-neutral root `AGENTS.md` + `SKILLS.md` + module-scoped `AGENTS.md` (`src/AGENTS.md`, `tests/AGENTS.md`) + focused skills under `docs/agents/skills/*/SKILL.md`.
   - Support 1-click default, `--blank` empty repo, and `-i`/`--interactive` step-by-step setup in `skit init` and `/ui/new`.
2. **Sandboxed `HarnessRunner` (`skit_core::runner`)**:
   - `BwrapRunner` (zero-root local sandbox with `--unshare-all`, read-only OS binds, temp workspace copy, `prlimit` memory/CPU caps, strict wall-clock timeout).
   - `KubernetesJobRunner` (hardened `batch/v1` Job + default-deny `NetworkPolicy` via `kubectl`, with `activeDeadlineSeconds` and `ttlSecondsAfterFinished`).
3. **License & provenance auditor (`skit_core::license` — `bajs-check` / `deed`)**:
   - Audits `LICENSE`, `NOTICE`, `Cargo.toml`/`pyproject.toml` SPDX match against `Apache-2.0` default, and flags unexpected license headers; persists `license_audits`.
4. **Diagnostics (`skit_core::plunger`)**:
   - Finds stuck `running` experiment runs past timeout and stale `.lock` files, with `--unclog` cleanup.
5. **Atomic backups & blobs (`skit_core::backup` — `septiktank`)**:
   - Atomic SQLite `VACUUM INTO` + `git bundle --all` + SHA-256 `manifest.json` + full verified restore into a clean directory.
   - `LocalDirBackupTarget`, `RsyncBackupTarget`, `RcloneBackupTarget`, and `LocalBlobStore`.
6. **Daemon API + CLI + Full Verification**:
   - Endpoints & CLI for `petri run`, `bajs-check`, `deed`, `plunger`, `septiktank snapshot/restore`, plus live `pytest` integration tests.

## Verification
- `pixi run check-all`
