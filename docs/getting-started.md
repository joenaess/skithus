# Quick Getting Started — SkitHus

*By Jonas Lind & HejAI AB (Sweden) · `Apache-2.0`*

---

## Path A: Using Jonas's Hosted Instance (Invite-Only)

1. **Request an account first**: Email **[jonas@hejai.se](mailto:jonas@hejai.se)** with the Google email address you want to use — Jonas must add your email to the allowlist / OAuth test users before Google login will admit you.
2. **Sign in with Google** → Click **Sign in with Google** on the SkitHus homepage.
   - Approving `drive.file` lets SkitHus save atomic backups only to your own `SkitHus-Backups/` Drive folder (it cannot see your other Drive files).
   - Copy your personal `skit_...` token from the welcome screen.
3. **Start your first repo (browser or CLI)**:
   - **Browser (zero install):** Click **+ New Repo** — choose **Standard default** (`Apache-2.0`, short `AGENTS.md` + `SKILLS.md`, per-module `AGENTS.md`, `uv`/`pixi`, `ruff`/`clippy`, starter tests) or **Blank**.
   - **Local `skit` CLI (optional, complements `git`):**
     ```bash
     # Option 1: cargo install (Linux / macOS)
     cargo install --git https://github.com/joenaess/skithus skit-cli
     # Option 2: download prebuilt x86_64 / aarch64 tarball from GitHub Releases
     # https://github.com/joenaess/skithus/releases

     export SKITHUS_SERVER="https://<your-skithus-url>"
     export SKITHUS_TOKEN="<your-skit-token>"
     skit init my-first-repo
     ```
4. **Clone & push with normal `git`**:
   ```bash
   git clone "https://<you>:${SKITHUS_TOKEN}@<your-skithus-url>/<you>/my-first-repo.git"
   ```

---

## Path B: Run Your Own Local SkitHus Server (No Tailscale or Google Required)

1. **Install `skitd` + `skit`**:
   - Download `skithus-v0.1.0-<arch>.tar.gz` from [GitHub Releases](https://github.com/joenaess/skithus/releases) and unpack into `~/.local/bin`, **or** build from GitHub:
     ```bash
     git clone https://github.com/joenaess/skithus.git
     cd skithus
     cargo build --release --workspace --bins
     ```
2. **Start `skitd` locally**:
   ```bash
   ./target/release/skitd --bind 127.0.0.1:7470 --data-dir ~/.local/share/skithus
   ```
3. **Create your first local admin user**:
   ```bash
   curl -fsS -X POST http://127.0.0.1:7470/api/v1/bootstrap \
     -H "Content-Type: application/json" \
     -d '{"username":"alice","display_name":"Alice","password":"change-me-1234"}'
   ```
4. **Create & clone your first repo**:
   ```bash
   export SKITHUS_SERVER="http://127.0.0.1:7470"
   export SKITHUS_TOKEN="<returned-skit-token>"
   ./target/release/skit init my-first-repo
   git clone "http://alice:${SKITHUS_TOKEN}@127.0.0.1:7470/alice/my-first-repo.git"
   ```

---

## Path C: Self-Host with Tailscale Funnel + Google OAuth + Automatic Drive Backups

### 1. Create Google OAuth Credentials (2 minutes)
In Google Cloud Console:
- Enable the **Google Drive API** (SkitHus requests only `drive.file`).
- Set OAuth Audience to **External** (leave in **Testing** mode — supports up to 100 invited test users with no verification needed) and add your allowed Gmail/Workspace emails under **Test users**.
- Create an **OAuth 2.0 Web Client ID** with redirect URI:
  `https://<your-host>.<your-tailnet>.ts.net/auth/google/callback`
- Put credentials in `~/.config/skithus/skitd.env` (`chmod 600`, never commit):
  ```env
  SKITHUS_BIND_ADDR=127.0.0.1:7470
  SKITHUS_DATA_DIR=$HOME/.local/share/skithus
  SKITHUS_PUBLIC_URL=https://<your-host>.<your-tailnet>.ts.net
  SKITHUS_REQUIRE_AUTH_FOR_UI=true
  SKITHUS_MAX_CONCURRENT_RUNS=2
  SKITHUS_GOOGLE_OIDC_CLIENT_ID=<client-id>
  SKITHUS_GOOGLE_OIDC_CLIENT_SECRET=<client-secret>
  SKITHUS_GOOGLE_ALLOWED_DOMAINS=
  SKITHUS_GOOGLE_ALLOWED_EMAILS=you@gmail.com,friend1@gmail.com
  ```

### 2. Start `skitd` & Expose via Tailscale Funnel
```bash
CARGO_BUILD_JOBS=4 cargo build --release --workspace --bins

mkdir -p ~/.config/systemd/user ~/.config/skithus
cp deploy/skitd.service deploy/skithus-backup.service deploy/skithus-backup.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now skitd.service skithus-backup.timer

sudo tailscale funnel --bg 7470
tailscale funnel status
```

### 3. Linking from Google Sites (e.g. `hejai.se/skithus`)
Google Sites does **not** reverse-proxy subpaths (`/skithus`) to external backends:
- **Simplest (zero extra infra):** On Google Sites, add a `/skithus` page with a clean **"Open SkitHus →"** link to your `https://<your-host>.<your-tailnet>.ts.net` Funnel URL (no trailing dot).
- **Exact `https://hejai.se/skithus` URL:** Place a tiny Cloudflare Worker / reverse proxy on `hejai.se` that forwards `/skithus/*` to your Tailscale Funnel URL and everything else to Google Sites.

### 4. Automatic `rclone` Google Drive Snapshots (`septiktank`)
```bash
pixi run rclone config create gdrive drive scope=drive.file
```
Backups run atomically (`VACUUM INTO` + `git bundle --all` + SHA-256 `manifest.json`) — live `.git` and SQLite files **always** stay on fast local NVMe.
