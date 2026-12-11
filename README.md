# SkitHus

Lightweight, self-hosted, open-source (**`Apache-2.0`**) Git forge for code, experiments (`petri`), suggestions (`nudge`), license/provenance checks (`bajs-check` / `deed`), and atomic off-site backups (`septiktank`) — written in **Rust** by **Jonas Lind** and **HejAI AB** (Sweden).

**Boring Git & SQLite underneath. Straight, clean, funny Swedish outhouse on top.**

---

## Want to Try It?

Our personal hosted instance runs on an invite-only basis (protected by Google OAuth allowlists, Tailscale Funnel, and strict CPU/memory/concurrency caps so nobody can overload the box).

- **Want to test with your Google login?** Email **Jonas Lind** at **[jonas@hejai.se](mailto:jonas@hejai.se)** with the Google email you'd like to use — I have to add your address to the allowlist / OAuth test users before you can sign in.
- **Or self-host your own instance** in ~5 minutes using [docs/getting-started.md](docs/getting-started.md).

---

## Install `skit` CLI

`skit` works **alongside** standard `git` (normal `git clone`, `git push`, `git pull`, and IDEs always work out of the box).

```bash
# Build & install from GitHub (works on Linux x86_64, aarch64, and macOS)
cargo install --git https://github.com/joenaess/skithus skit-cli
```

Prebuilt Linux (`x86_64` and `aarch64`) release binaries are also attached to [GitHub Releases](https://github.com/joenaess/skithus/releases).

---

## Quick Start

```bash
# Start a new local repo with standard defaults:
#   - Apache-2.0 LICENSE + NOTICE
#   - Token-saving hierarchical AGENTS.md + SKILLS.md + per-module AGENTS.md
#   - uv + ruff + pytest (or pixi + cargo clippy/fmt for Rust / Python+Rust)
skit init my-project

# Hybrid Python + Rust (adds pixi.toml + Cargo.toml + pyproject.toml)
skit init my-lab --stack python-rust

# Start blank, or walk through 4 short prompts
skit init my-project --blank
skit init my-project -i

# Create directly on your skitd server
export SKITHUS_SERVER="https://<your-skithus-host>"
export SKITHUS_TOKEN="<your-token>"
skit init my-project
```

---

## Key Features & Safety Guarantees

- **Standard Git underneath**: Bare repos at `<data_dir>/repos/<owner>/<repo>.git` with literal ref namespaces (`refs/heads/*`, `refs/tags/*`, `refs/petri/*`, `refs/nudges/*`) served over authenticated Smart HTTP (`git-http-backend`).
- **Guarded destructive commands**: `skit flush` always requires an explicit target (`--petri <slug>` or `--nudge <id>`) plus `--dry-run` or `--force`.
- **Sandboxed test harnesses (`petri`)**: Never executes untrusted code on the bare host. Runs inside **Kubernetes `batch/v1` Jobs** (hardened Pod security context, default-deny `NetworkPolicy`, `activeDeadlineSeconds`, CPU/memory limits) or zero-root **`systemd-run --user`** cgroup v2 sandboxes (`MemoryMax`, `MemorySwapMax=0`, `CPUQuota`, `TasksMax=64`, `RuntimeMaxSec`) with a global concurrency cap (`SKITHUS_MAX_CONCURRENT_RUNS=2`).
- **Atomic off-site backups (`septiktank`)**: Uses SQLite `VACUUM INTO` + `git bundle --all` + SHA-256 `manifest.json` synced via `rclone` (including personal Google Drive `drive.file` scope) or `rsync` — live `.git` and SQLite files never touch Google Drive or FUSE mounts.
- **License & provenance checks (`bajs-check` / `deed`)**: Audits `LICENSE`, `NOTICE`, `Cargo.toml`/`pyproject.toml`, and source SPDX headers against `Apache-2.0` (or your declared license).
- **Tailscale-first & invite-gated**: Defaults to `127.0.0.1:7470` (ready for `tailscale serve` or `tailscale funnel`), rejects wildcard `0.0.0.0` binding unless explicitly enabled, and supports `SKITHUS_REQUIRE_AUTH_FOR_UI=true` + Google OAuth allowlists.

---

## Development & Verification

```bash
pixi run check-all
```

See [AGENTS.md](AGENTS.md), [SKILLS.md](SKILLS.md), [docs/glossary.md](docs/glossary.md), [docs/getting-started.md](docs/getting-started.md), and [docs/adr/](docs/adr/).

## Credits & License

Created by **Jonas Lind** and **HejAI AB** (Sweden).
Licensed under the [Apache License, Version 2.0](LICENSE) (see [NOTICE](NOTICE)).
