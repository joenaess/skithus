<p align="center">
  <img src="skithus_logo.png" alt="SkitHus logo" width="180" />
</p>

# SkitHus

Lightweight, self-hosted, open-source (**`Apache-2.0`**) Git forge for code, experiments (`petri`), suggestions (`nudge`), license/provenance checks (`bajs-check` / `deed`), and atomic off-site backups (`septiktank`) — written in **Rust** by **Jonas Lind** and **HejAI AB** (Sweden).

**Boring Git & SQLite underneath. Straight, clean, funny Swedish outhouse on top.**

---

## Want to Try Jonas's Hosted Instance? (Invite-Only)

My personal hosted instance is **invite-only** (protected by Google OAuth allowlists, Tailscale Funnel, and strict CPU/memory/concurrency caps so nobody can overload the server).

- **To request an account:** Email **Jonas Lind** at **[jonas@hejai.se](mailto:jonas@hejai.se)** with the Google email address you want to sign in with. I must add your email to the allowlist / OAuth test users before Google login will let you in.
- Once added: sign in with Google → copy your `skit_...` token → either click **+ New Repo** right in the browser or install the `skit` CLI locally below.

---

## Install `skit` CLI Locally (Works Alongside `git`)

`skit` **complements** `git` — it does **not** replace `git`. You still use standard `git clone`, `git push`, `git pull`, and your normal IDE/diff tools. `skit` handles SkitHus commands (`init`, `petri`, `nudge`, `weld`, `flush`, `bajs-check`, `deed`, `plunger`, `septiktank`).

### Option A: Download Prebuilt Binary (No Rust Required — Linux `x86_64` / `aarch64`)

```bash
# Replace x86_64 with aarch64 on ARM64 machines (e.g. Raspberry Pi / GB10 / AWS Graviton)
VER=v0.1.3
ARCH=x86_64-unknown-linux-gnu
curl -fsSLO "https://github.com/joenaess/skithus/releases/download/${VER}/skithus-${VER}-${ARCH}.tar.gz"
curl -fsSLO "https://github.com/joenaess/skithus/releases/download/${VER}/skithus-${VER}-${ARCH}.tar.gz.sha256"
sha256sum -c "skithus-${VER}-${ARCH}.tar.gz.sha256"

mkdir -p ~/.local/bin
tar -xzf "skithus-${VER}-${ARCH}.tar.gz" -C ~/.local/bin skit skitd
chmod +x ~/.local/bin/skit ~/.local/bin/skitd
skit --version
```

### Option B: Install Directly with Cargo (Linux / macOS)

```bash
cargo install --git https://github.com/joenaess/skithus skit-cli
# Optional: also install the daemon (`skitd`) if you want to run a local server
cargo install --git https://github.com/joenaess/skithus skit-daemon
```

### Purely Local Repo Scaffolding (No Server Needed)

Even without running `skitd`, `skit init` creates a ready-to-code Git repo with standard defaults (`Apache-2.0`, short `AGENTS.md` + `SKILLS.md`, per-module `AGENTS.md`, `uv`/`pixi`, `ruff`/`clippy`, and starter tests):

```bash
skit init my-project                     # Python default (uv + ruff + pytest)
skit init my-lab --stack python-rust     # Hybrid Python + Rust (pixi + uv + cargo)
skit init my-app --blank                 # Empty Git repo
skit init my-app -i                      # 4-step interactive setup
skit bajs-check --path ./my-project      # License & provenance audit
```

---

### Import or Transfer Existing GitHub / Local Repos

Bring existing repositories into SkitHus with full branches and tags in one command (or click **Import GitHub** at `/ui/import` in the web UI):

```bash
# 1. Import directly from a public GitHub URL (auto-clones into ./<repo>)
skit import https://github.com/owner/repo

# 2. Import a private GitHub repo (token is used once to clone and never stored on server)
skit import https://github.com/owner/private-repo --github-token "$GITHUB_TOKEN"

# 3. Push/transfer an existing local Git folder on your laptop (keeps your existing `origin`, adds `skithus` remote, pushes all branches & tags)
cd ~/Projects/my-existing-repo
skit import .
```

---

## Run Your Own Local Instance (Step-by-Step)

You can run a complete local SkitHus server on `http://127.0.0.1:7470` in under 2 minutes — no Tailscale or Google OAuth required for local-only use.

### Prerequisites
- `git` (with `git-http-backend`, included in standard `git` packages on Linux/macOS)
- Either the prebuilt binaries above **or** Rust `>= 1.85` (`rustup`) to build from source

### Step 1: Get `skitd` and `skit`

- **From prebuilt release:** Follow **Option A** above (installs both `skitd` and `skit` into `~/.local/bin`).
- **Or clone from GitHub & build from source:**
  ```bash
  git clone https://github.com/joenaess/skithus.git
  cd skithus
  cargo build --release --workspace --bins
  # Binaries are now at ./target/release/skitd and ./target/release/skit
  # Optionally symlink into ~/.local/bin:
  mkdir -p ~/.local/bin
  ln -sf "$PWD/target/release/skitd" ~/.local/bin/skitd
  ln -sf "$PWD/target/release/skit"  ~/.local/bin/skit
  ```

### Step 2: Start `skitd` Locally

```bash
# Uses isolated runtime data under ~/.local/share/skithus (never writes inside the source tree)
skitd --bind 127.0.0.1:7470 --data-dir ~/.local/share/skithus
```

Verify in a second terminal:
```bash
curl -fsS http://127.0.0.1:7470/healthz
# -> {"service":"skitd","status":"ok","vibe":"septiktank operational"}
```

### Step 3: Create Your First Local Admin Account

```bash
curl -fsS -X POST http://127.0.0.1:7470/api/v1/bootstrap \
  -H "Content-Type: application/json" \
  -d '{"username":"alice","display_name":"Alice","password":"change-me-1234"}'
```

Copy the returned `skit_...` token and export it in your shell:
```bash
export SKITHUS_SERVER="http://127.0.0.1:7470"
export SKITHUS_TOKEN="<paste-skit-token-here>"
```

*(Optional: invite a friend locally by minting an invite code via `POST /api/v1/invites` and letting them register via `POST /api/v1/register`.)*

### Step 4: Create, Browse, Clone & Push Your First Repo

```bash
# Create on your skitd server AND automatically clone into ./my-first-repo (use --no-clone for remote-only)
skit init my-first-repo
cd my-first-repo
ls -la   # LICENSE, NOTICE, AGENTS.md, SKILLS.md, pyproject.toml, src/, tests/
```

Open **`http://127.0.0.1:7470`** in your browser to view the dashboard, rendered Markdown docs (`AGENTS.md`, `SKILLS.md`, `README.md`), `petri` experiments, `nudge` suggestions, and `deed` license status.

### Step 5: Try Experiments (`petri`), License Checks & Atomic Backups

```bash
skit bajs-check --repo alice/my-first-repo
skit petri create --repo alice/my-first-repo --slug exp-1 --title "First check"
skit petri run --repo alice/my-first-repo --slug exp-1 -- /bin/sh -c "head -n 1 AGENTS.md"
skit flush --petri exp-1 --dry-run --repo alice/my-first-repo
skit flush --repo alice/my-first-repo --dry-run   # preview repo deletion (pass --force to execute)
skit septiktank snapshot
```

### Want Tailscale + Google OAuth + Automatic Google Drive Backups?
See the full 5-minute deployment guide in [docs/getting-started.md](docs/getting-started.md) (includes `systemd` user units, daily `rclone` backup timer, Tailscale Serve/Funnel, and Kubernetes `batch/v1` Job runner setup).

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
