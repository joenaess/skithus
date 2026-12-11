# AGENTS.md — SkitHus

- **Owners**: Jonas Lind & HejAI AB (Sweden) · **License**: `Apache-2.0`
- **Verify all**: `pixi run check-all` (caps `CARGO_BUILD_JOBS=4` for GB10 coexistence)

## Non-Negotiable Rules
1. **Boring internals, funny surface**: Literal Git refs (`refs/heads/*`, `refs/petri/*`, `refs/nudges/*`), SQLite tables, and JSON keys; playful toilet/`bajs` copy on CLI/UI only ([docs/glossary.md](docs/glossary.md)).
2. **Standard Git & local NVMe**: Never reimplement Git wire/pack internals; never live-mount `.git` or SQLite on Google Drive (`septiktank` uses `VACUUM INTO` + `git bundle` + `rclone`/`rsync`).
3. **Tailscale-first & host-safe**: Default bind `127.0.0.1:7470` (or Tailscale IPv4); never touch existing host GPU/LLM services; cap concurrent runs (`SKITHUS_MAX_CONCURRENT_RUNS=2`); tests use `127.0.0.1:0` + `TempDir`.
4. **Guarded `flush`**: Always require explicit target + `--dry-run` or `--force`.
5. **Sandboxed harnesses only**: Run via Kubernetes `batch/v1` Job or `bwrap` — never bare host.
6. **Branch per milestone**: Work on `feat/<slice>`, test continuously, never skip tests silently.

## Progressive Disclosure (Load Only What You Need)
- Root skill index: [SKILLS.md](SKILLS.md)
- Module guides: [crates/skit-core/AGENTS.md](crates/skit-core/AGENTS.md) · [crates/skit-daemon/AGENTS.md](crates/skit-daemon/AGENTS.md) · [tests/AGENTS.md](tests/AGENTS.md)
- Decisions & workflow: [docs/adr/](docs/adr/0001-git-and-ref-layout.md) · [docs/agents/workflow.md](docs/agents/workflow.md)
