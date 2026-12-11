"""Milestone 4 integration tests: Google Workspace OIDC, per-user Drive backup,
and Tailscale Funnel UI auth gating.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import threading
import time
from collections.abc import Iterator
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

import httpx

from tests.integration.test_m2_daemon_and_git import _cargo_bin


class _MockGoogleOidcHandler(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: object) -> None:  # noqa: A002
        return

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length).decode("utf-8")
        params = parse_qs(body)
        code = params.get("code", [""])[0]
        if code == "good-hejai":
            payload = {
                "access_token": "tok-hejai",
                "scope": "openid email profile https://www.googleapis.com/auth/drive.file",
            }
        elif code == "bad-stranger":
            payload = {
                "access_token": "tok-stranger",
                "scope": "openid email profile",
            }
        else:
            self.send_response(400)
            self.end_headers()
            return
        raw = json.dumps(payload).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self) -> None:  # noqa: N802
        auth = self.headers.get("Authorization", "")
        if auth == "Bearer tok-hejai":
            payload = {
                "sub": "google-sub-jonas-1",
                "email": "jonas@hejai.se",
                "email_verified": True,
                "name": "Jonas Lind",
            }
        elif auth == "Bearer tok-stranger":
            payload = {
                "sub": "google-sub-stranger-9",
                "email": "stranger@random-domain.example",
                "email_verified": True,
                "name": "Random Person",
            }
        else:
            self.send_response(401)
            self.end_headers()
            return
        raw = json.dumps(payload).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


@contextmanager
def mock_google_oidc() -> Iterator[str]:
    server = HTTPServer(("127.0.0.1", 0), _MockGoogleOidcHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{port}"
    finally:
        server.shutdown()
        server.server_close()


@contextmanager
def running_funnel_skitd(data_dir: Path, oidc_base: str) -> Iterator[str]:
    skitd = _cargo_bin("skitd")
    env = {
        **os.environ,
        "RUST_LOG": "info",
        "SKITHUS_PUBLIC_URL": "https://skithus.hejai.se",
        "SKITHUS_REQUIRE_AUTH_FOR_UI": "true",
        "SKITHUS_GOOGLE_OIDC_CLIENT_ID": "test-client-id",
        "SKITHUS_GOOGLE_OIDC_CLIENT_SECRET": "test-client-secret",
        "SKITHUS_GOOGLE_ALLOWED_DOMAINS": "hejai.se",
        "SKITHUS_GOOGLE_AUTH_ENDPOINT": f"{oidc_base}/auth",
        "SKITHUS_GOOGLE_TOKEN_ENDPOINT": f"{oidc_base}/token",
        "SKITHUS_GOOGLE_USERINFO_ENDPOINT": f"{oidc_base}/userinfo",
    }
    proc = subprocess.Popen(
        [str(skitd), "--bind", "127.0.0.1:0", "--data-dir", str(data_dir)],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )
    base_url: str | None = None
    try:
        assert proc.stdout is not None
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            line = proc.stdout.readline()
            if line.startswith("SKITHUS_LISTENING="):
                base_url = line.split("=", 1)[1].strip()
                break
        assert base_url is not None, "Timed out waiting for funnel skitd"
        yield base_url
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


def test_google_oidc_login_hejai_allowlist_drive_backup_and_funnel_gate(tmp_path: Path) -> None:
    with mock_google_oidc() as oidc_base, running_funnel_skitd(tmp_path / "data", oidc_base) as url:
        # 1. Public Funnel UI gate hides repo list until authenticated & serves logo.png
        gate = httpx.get(f"{url}/", timeout=5.0)
        assert gate.status_code == 200
        assert "Sign in with Google" in gate.text
        assert "Invited members only" in gate.text
        assert "/assets/logo.png" in gate.text

        logo = httpx.get(f"{url}/assets/logo.png", timeout=5.0)
        assert logo.status_code == 200
        assert logo.headers["content-type"] == "image/png"
        assert logo.content.startswith(b"\x89PNG\r\n\x1a\n")

        # 2. Brief Quick Start page is accessible and explains invite + local install
        start = httpx.get(f"{url}/ui/start", timeout=5.0)
        assert start.status_code == 200
        assert "Quick Start" in start.text
        assert "jonas@hejai.se" in start.text
        assert "cargo install" in start.text
        assert "SkitHus-Backups" in start.text

        # 3. /auth/google/login redirects with drive.file scope, hd=hejai.se, and CSRF state
        login = httpx.get(f"{url}/auth/google/login", follow_redirects=False, timeout=5.0)
        assert login.status_code == 307
        location = login.headers["location"]
        assert "drive.file" in location
        assert "hd=hejai.se" in location
        state1 = parse_qs(urlparse(location).query)["state"][0]

        # 4. Forged state is rejected
        forged = httpx.get(
            f"{url}/auth/google/callback",
            params={"code": "good-hejai", "state": "st_forged"},
            timeout=5.0,
        )
        assert forged.status_code == 401

        # 5. Non-hejai.se / uninvited Google account is rejected
        bad_cb = httpx.get(
            f"{url}/auth/google/callback",
            params={"code": "bad-stranger", "state": state1},
            timeout=5.0,
        )
        assert bad_cb.status_code == 401
        assert "not on the allowed domain" in bad_cb.text

        # 6. Legitimate @hejai.se login mints token, sets HttpOnly cookie, and enables Drive backup
        login2 = httpx.get(f"{url}/auth/google/login", follow_redirects=False, timeout=5.0)
        state2 = parse_qs(urlparse(login2.headers["location"]).query)["state"][0]
        good_cb = httpx.get(
            f"{url}/auth/google/callback",
            params={"code": "good-hejai", "state": state2},
            timeout=5.0,
        )
        assert good_cb.status_code == 200, good_cb.text
        assert "Welcome, Jonas Lind!" in good_cb.text
        assert "SkitHus-Backups" in good_cb.text
        session_cookie = good_cb.cookies.get("skithus_session")
        assert session_cookie is not None and session_cookie.startswith("skit_")

        match = re.search(r"(skit_[0-9a-f]+)", good_cb.text)
        assert match is not None, "Expected minted API token on welcome screen"
        token = match.group(1)
        assert session_cookie == token

        # 6b. Session cookie unlocks dashboard and lets /ui/new create a repo without pasting token
        authed_dash = httpx.get(f"{url}/", cookies={"skithus_session": session_cookie}, timeout=5.0)
        assert authed_dash.status_code == 200
        assert "Repositories" in authed_dash.text

        cookie_repo = httpx.post(
            f"{url}/ui/new",
            cookies={"skithus_session": session_cookie},
            data={"name": "cookie-first-repo", "mode": "default", "stack": "python"},
            follow_redirects=False,
            timeout=5.0,
        )
        assert cookie_repo.status_code == 303, cookie_repo.text
        assert cookie_repo.headers["location"] == "/ui/jonas/cookie-first-repo"

        # Unauthenticated visit to the new repo is gated behind Sign In
        unauth_repo = httpx.get(f"{url}/ui/jonas/cookie-first-repo", timeout=5.0)
        assert "Invited members only" in unauth_repo.text

        # 7. Token authenticates /api/v1/me and /api/v1/me/drive-backup
        me = httpx.get(
            f"{url}/api/v1/me", headers={"Authorization": f"Bearer {token}"}, timeout=5.0
        )
        assert me.status_code == 200
        assert me.json()["subject"]["username"] == "jonas"
        assert me.json()["subject"]["provider"] == "google_oidc"

        backup = httpx.get(
            f"{url}/api/v1/me/drive-backup",
            headers={"Authorization": f"Bearer {token}"},
            timeout=5.0,
        )
        assert backup.status_code == 200
        cfg = backup.json()["backup_config"]
        assert cfg["provider"] == "google_drive"
        assert cfg["drive_folder_name"] == "SkitHus-Backups"
        assert cfg["auto_backup_enabled"] is True

        # 8. User can customize their personal Drive backup folder
        updated = httpx.post(
            f"{url}/api/v1/me/drive-backup",
            headers={"Authorization": f"Bearer {token}"},
            json={
                "provider": "google_drive",
                "drive_folder_name": "HejAI-SkitHus-Backups",
                "auto_backup_enabled": True,
            },
            timeout=5.0,
        )
        assert updated.status_code == 200
        assert updated.json()["backup_config"]["drive_folder_name"] == "HejAI-SkitHus-Backups"
