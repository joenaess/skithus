"""Integration tests for GitHub / HTTPS import and local-folder transfer (`skit import`)."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path
from urllib.parse import urlparse

import httpx

from tests.integration.test_m2_daemon_and_git import _cargo_bin, _git, running_skitd


def _authed_url(base_url: str, user: str, token: str, path: str) -> str:
    parsed = urlparse(base_url)
    return f"{parsed.scheme}://{user}:{token}@{parsed.netloc}{path}"


def test_import_from_https_url_ui_and_local_git_directory(tmp_path: Path) -> None:
    skit = _cargo_bin("skit")

    # Spin up TWO ephemeral skitd instances:
    # - `upstream_url` acts as a real Smart-HTTP GitHub-like source server
    # - `target_url` acts as the user's SkitHus destination server
    with (
        running_skitd(tmp_path / "upstream-data") as upstream_url,
        running_skitd(tmp_path / "target-data") as target_url,
    ):
        up_boot = httpx.post(
            f"{upstream_url}/api/v1/bootstrap",
            json={"username": "octocat", "password": "upstream-password-123"},
            timeout=5.0,
        )
        assert up_boot.status_code == 201
        up_token = up_boot.json()["token"]

        tgt_boot = httpx.post(
            f"{target_url}/api/v1/bootstrap",
            json={"username": "jonas", "password": "target-password-123"},
            timeout=5.0,
        )
        assert tgt_boot.status_code == 201
        tgt_token = tgt_boot.json()["token"]

        # Seed an upstream repo with 2 branches and a tag
        up_create = httpx.post(
            f"{upstream_url}/api/v1/repos",
            headers={"Authorization": f"Bearer {up_token}"},
            json={"name": "cool-upstream", "stack": "python", "seed_scaffold": True},
            timeout=5.0,
        )
        assert up_create.status_code == 201

        up_work = tmp_path / "up-work"
        _git(
            tmp_path,
            "clone",
            _authed_url(upstream_url, "octocat", up_token, "/octocat/cool-upstream.git"),
            str(up_work),
        )
        _git(up_work, "checkout", "-b", "feature-x")
        (up_work / "FEATURE.md").write_text("# Feature X\n", encoding="utf-8")
        _git(up_work, "add", "FEATURE.md")
        _git(up_work, "commit", "-m", "feat: add feature x")
        _git(up_work, "tag", "v1.0.0")
        _git(up_work, "push", "origin", "feature-x", "--tags")

        # 1. Security check: file:// import must be rejected with 400
        bad_import = httpx.post(
            f"{target_url}/api/v1/repos/import",
            headers={"Authorization": f"Bearer {tgt_token}"},
            json={"source_url": "file:///etc/passwd"},
            timeout=5.0,
        )
        assert bad_import.status_code == 400

        # 2. Import from HTTP URL via `skit import <url>` (auto-clones locally, scrubs credentials)
        src_url_authed = _authed_url(
            upstream_url, "octocat", up_token, "/octocat/cool-upstream.git"
        )
        imported_local = tmp_path / "imported-copy"
        imp_proc = subprocess.run(
            [
                str(skit),
                "import",
                src_url_authed,
                "--dir",
                str(imported_local),
                "--server",
                target_url,
                "--token",
                tgt_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert imp_proc.returncode == 0, imp_proc.stderr
        imp_json = json.loads(imp_proc.stdout)
        assert imp_json["repository"]["name"] == "cool-upstream"
        assert imp_json["local_dir"] == str(imported_local)
        assert (imported_local / ".git").is_dir()
        assert (imported_local / "AGENTS.md").is_file()

        # Verify upstream credentials were NOT written into the bare repo's git config
        bare_config = (tmp_path / "target-data/repos/jonas/cool-upstream.git/config").read_text(
            encoding="utf-8"
        )
        assert up_token not in bare_config

        # Verify feature branch and tag were preserved on target server
        repo_info = httpx.get(
            f"{target_url}/api/v1/repos/jonas/cool-upstream",
            headers={"Authorization": f"Bearer {tgt_token}"},
            timeout=5.0,
        ).json()
        ref_names = [pair[0] for pair in repo_info["refs"]]
        assert "refs/heads/main" in ref_names
        assert "refs/heads/feature-x" in ref_names
        assert "refs/tags/v1.0.0" in ref_names

        # 3. Browser `/ui/import` form imports under a custom slug
        import_form = httpx.get(f"{target_url}/ui/import", timeout=5.0)
        assert import_form.status_code == 200
        assert "Import from GitHub" in import_form.text

        form_res = httpx.post(
            f"{target_url}/ui/import",
            data={
                "source_url": src_url_authed,
                "name": "ui-imported",
                "token": tgt_token,
            },
            follow_redirects=False,
            timeout=10.0,
        )
        assert form_res.status_code == 303, form_res.text
        assert form_res.headers["location"] == "/ui/jonas/ui-imported"

        # 4. Transfer an existing local Git directory via `skit import <local-dir>`
        local_existing = tmp_path / "jovoice"
        local_existing.mkdir()
        _git(local_existing, "init", "-b", "main")
        (local_existing / "README.md").write_text("# JoVoice\n", encoding="utf-8")
        _git(local_existing, "add", "README.md")
        _git(local_existing, "commit", "-m", "initial jovoice")
        _git(local_existing, "tag", "v0.9.0")
        _git(local_existing, "remote", "add", "origin", "https://github.com/example/jovoice.git")

        xfer = subprocess.run(
            [
                str(skit),
                "import",
                str(local_existing),
                "--server",
                target_url,
                "--token",
                tgt_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert xfer.returncode == 0, xfer.stderr
        xfer_json = json.loads(xfer.stdout)
        assert xfer_json["repository"]["name"] == "jovoice"
        assert xfer_json["remote_added"] == "skithus"

        # Existing GitHub `origin` remote is preserved untouched, and `skithus` remote was added
        origin_url = _git(local_existing, "remote", "get-url", "origin")
        assert origin_url == "https://github.com/example/jovoice.git"
        skithus_url = _git(local_existing, "remote", "get-url", "skithus")
        assert "/jonas/jovoice.git" in skithus_url

        # Verify transferred commits & tags landed on SkitHus
        jovoice_info = httpx.get(
            f"{target_url}/api/v1/repos/jonas/jovoice",
            headers={"Authorization": f"Bearer {tgt_token}"},
            timeout=5.0,
        ).json()
        jv_refs = [pair[0] for pair in jovoice_info["refs"]]
        assert "refs/heads/main" in jv_refs
        assert "refs/tags/v0.9.0" in jv_refs

        # 5. Guarded repository deletion via CLI (`skit flush --repo`) and UI (`/ui/.../flush`)
        # Refuses without --force or --dry-run
        unforced = subprocess.run(
            [
                str(skit),
                "flush",
                "--repo",
                "jonas/jovoice",
                "--server",
                target_url,
                "--token",
                tgt_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert unforced.returncode != 0
        assert "--force" in unforced.stderr

        # Dry-run previews safely without deleting
        dry_repo = subprocess.run(
            [
                str(skit),
                "flush",
                "--repo",
                "jonas/jovoice",
                "--dry-run",
                "--server",
                target_url,
                "--token",
                tgt_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert dry_repo.returncode == 0, dry_repo.stderr
        assert json.loads(dry_repo.stdout)["modified"] is False
        assert (tmp_path / "target-data/repos/jonas/jovoice.git").is_dir()

        # Force deletes both DB record and bare Git directory
        forced_repo = subprocess.run(
            [
                str(skit),
                "flush",
                "--repo",
                "jonas/jovoice",
                "--force",
                "--server",
                target_url,
                "--token",
                tgt_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert forced_repo.returncode == 0, forced_repo.stderr
        assert json.loads(forced_repo.stdout)["modified"] is True
        assert not (tmp_path / "target-data/repos/jonas/jovoice.git").exists()
        missing = httpx.get(
            f"{target_url}/api/v1/repos/jonas/jovoice",
            headers={"Authorization": f"Bearer {tgt_token}"},
            timeout=5.0,
        )
        assert missing.status_code == 404

        # Browser Danger Zone form rejects mismatched confirmation name, accepts exact match
        bad_confirm = httpx.post(
            f"{target_url}/ui/jonas/ui-imported/flush",
            data={"confirm_name": "wrong-name", "token": tgt_token},
            follow_redirects=False,
            timeout=5.0,
        )
        assert bad_confirm.status_code == 400
        assert (tmp_path / "target-data/repos/jonas/ui-imported.git").is_dir()

        good_confirm = httpx.post(
            f"{target_url}/ui/jonas/ui-imported/flush",
            data={"confirm_name": "ui-imported", "token": tgt_token},
            follow_redirects=False,
            timeout=5.0,
        )
        assert good_confirm.status_code == 303
        assert good_confirm.headers["location"] == "/"
        assert not (tmp_path / "target-data/repos/jonas/ui-imported.git").exists()
