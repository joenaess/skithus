# Milestone 4 Spec: Google OIDC, Per-User Drive Backup, Tailscale Funnel & CI

- **Branch**: `feat/m4-deploy-oidc-ci`
- **Status**: Completed

## Goals
1. **Google Workspace OIDC (`skit_core::oidc`) + Per-User Drive Backup**:
   - `GoogleOidcProvider` implementing `AuthProvider`, building Google OAuth2/OIDC authorize URLs (`openid email profile https://www.googleapis.com/auth/drive.file`), enforcing `allowed_domains` (`hejai.se`) and `allowed_emails`, and exchanging authorization codes via configurable token/userinfo endpoints (testable against local mock OIDC servers!).
   - SQLite migration `0003_user_drive_backups` storing each user's automatic Drive backup preferences (`SkitHus-Backups` folder).
2. **Tailscale Funnel Safety & Quick-Start UX (`skitd`)**:
   - `SKITHUS_PUBLIC_URL` (e.g. `https://your-host.your-tailnet.ts.net`) + `SKITHUS_REQUIRE_AUTH_FOR_UI` (gates `/` and `/ui/*` behind login/token when public on Funnel).
   - Routes: `GET /auth/google/login`, `GET /auth/google/callback`, `GET /ui/start`, `GET/POST /api/v1/me/drive-backup`.
3. **Deployment, Docs & CI**:
   - Brief, crystal-clear `docs/getting-started.md` (Google account → automatic Drive backup → Tailscale Funnel + `hejai.se` Google Sites setup → first repo).
   - `deploy/skitd.service`, `deploy/skithus-backup.service`, `deploy/skithus-backup.timer`, `deploy/k8s/namespace-and-netpol.yaml`.
   - `.github/workflows/ci.yml` running `cargo fmt`, `cargo clippy -D warnings`, `cargo test`, `ruff`, and `pytest`.

## Verification
- `pixi run check-all`
