# Quick Getting Started — SkitHus (`hejai.se` + Google Drive + Tailscale Funnel)

*By Jonas Lind & HejAI AB (Sweden) · `Apache-2.0`*

---

## For You & Invited Friends (3 Steps)

1. **Sign in with Google** → Open SkitHus and click **Sign in with Google** (`@hejai.se` or your invited email).
   - Approving `drive.file` lets SkitHus save atomic backups only to your own `SkitHus-Backups/` Drive folder (it cannot see your other Drive files).
   - Copy your personal `skit_...` token from the welcome screen.
2. **Start your first repo** → Click **+ New Repo**:
   - **Standard default** (recommended): `Apache-2.0`, short `AGENTS.md` + `SKILLS.md`, per-module `AGENTS.md`, `uv`/`pixi`, `ruff`/`clippy`, and starter tests.
   - **Blank**: empty repo ready for `git push`.
   - Or from your terminal:
     ```bash
     skit init my-first-repo --server https://<your-skithus-url> --token "$SKITHUS_TOKEN"
     # Step-by-step interactive:
     skit init my-first-repo -i
     ```
3. **Clone & code normally**:
   ```bash
   git clone https://<you>:<token>@<your-skithus-url>/<you>/my-first-repo.git
   ```

---

## One-Time GB10 + Tailscale Funnel + `hejai.se` Setup

### 1. Create Google Workspace OAuth Credentials (2 minutes)
In Google Cloud Console (under your `hejai.se` Workspace org):
- Create an **OAuth 2.0 Client ID** (Web application).
- Authorized redirect URI: `https://<your-skithus-url>/auth/google/callback`
- Enable the **Google Drive API** (only `drive.file` scope is requested).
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
# Build release binaries (polite to running GB10 GPU jobs)
CARGO_BUILD_JOBS=4 cargo build --release --workspace --bins

# Install & start user systemd service + daily backup timer
mkdir -p ~/.config/systemd/user ~/.config/skithus
cp deploy/skitd.service deploy/skithus-backup.service deploy/skithus-backup.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now skitd.service skithus-backup.timer

# Expose locally bound 127.0.0.1:7470 over HTTPS via Tailscale Funnel
tailscale funnel --bg 7470
tailscale funnel status
```

### 3. Connecting `hejai.se/skithus` (Google Sites note)
Google Sites does **not** reverse-proxy subpaths (`/skithus`) to external backends. Pick whichever fits best:
- **Simplest (zero extra infra):** On Google Sites, add a `/skithus` page with a clean **"Open SkitHus →"** link to your `https://<your-host>.<your-tailnet>.ts.net` Funnel URL (note: no trailing dot).
- **Exact `https://hejai.se/skithus` URL:** Place a tiny Cloudflare Worker / reverse proxy on `hejai.se` that forwards `/skithus/*` to your Tailscale Funnel URL and everything else to Google Sites.

### 4. Automatic `rclone` Google Drive Snapshots (`septiktank`)
```bash
# One-time interactive rclone Google Drive login (uses pixi-managed rclone)
pixi run rclone config create gdrive drive scope=drive.file
```
Backups run atomically (`VACUUM INTO` + `git bundle --all` + SHA-256 `manifest.json`) — live `.git` and SQLite files **always** stay on fast local NVMe.
