"""Milestone 3 end-to-end integration tests: sandboxed harnesses, bajs-check, plunger,
septiktank backup/restore, and --blank / -i new-repo UX.
"""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path
from urllib.parse import urlparse

import httpx

from tests.integration.test_m2_daemon_and_git import _cargo_bin, _git, running_skitd


def _authed_url(base_url: str, user: str, token: str, path: str) -> str:
    parsed = urlparse(base_url)
    return f"{parsed.scheme}://{user}:{token}@{parsed.netloc}{path}"


def test_blank_and_interactive_repo_init_and_local_bajs_check(tmp_path: Path) -> None:
    skit = _cargo_bin("skit")

    # 1. --blank creates an empty git repo with zero scaffold files
    blank_dir = tmp_path / "blank-proj"
    blank = subprocess.run(
        [str(skit), "init", "blank-proj", "--blank", "--dir", str(blank_dir)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert blank.returncode == 0, blank.stderr
    assert (blank_dir / ".git").is_dir()
    assert not (blank_dir / "AGENTS.md").exists()

    # 2. -i interactive step-by-step setup (default -> python-rust -> y -> Apache-2.0)
    step_dir = tmp_path / "step-proj"
    interactive = subprocess.run(
        [str(skit), "init", "step-proj", "-i", "--dir", str(step_dir)],
        input="default\npython-rust\ny\nApache-2.0\n",
        capture_output=True,
        text=True,
        check=False,
    )
    assert interactive.returncode == 0, interactive.stderr
    assert (step_dir / "AGENTS.md").is_file()
    assert (step_dir / "SKILLS.md").is_file()
    assert (step_dir / "src/AGENTS.md").is_file()
    assert (step_dir / "tests/AGENTS.md").is_file()
    assert (step_dir / "pixi.toml").is_file()
    assert (step_dir / "pyproject.toml").is_file()
    assert (step_dir / "Cargo.toml").is_file()
    assert not (step_dir / "CLAUDE.md").exists()

    # 3. Local bajs-check passes on the generated Apache-2.0 repo
    bc = subprocess.run(
        [str(skit), "bajs-check", "--path", str(step_dir)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert bc.returncode == 0, bc.stderr
    assert json.loads(bc.stdout)["status"] == "pass"


def test_sandbox_harness_bajs_check_plunger_and_septiktank_full_restore(tmp_path: Path) -> None:
    skit = _cargo_bin("skit")
    live_data = tmp_path / "live-data"
    rsync_offsite = tmp_path / "offsite-rsync"
    restored_data = tmp_path / "restored-data"

    with running_skitd(live_data) as base_url:
        # Bootstrap admin
        boot = httpx.post(
            f"{base_url}/api/v1/bootstrap",
            json={"username": "jonas", "password": "admin-password-123"},
            timeout=5.0,
        )
        assert boot.status_code == 201
        token = boot.json()["token"]

        # Create a standard repo (--no-clone) + a blank repo via /ui/new
        init_res = subprocess.run(
            [
                str(skit),
                "init",
                "m3-lab",
                "--stack",
                "python",
                "--no-clone",
                "--server",
                base_url,
                "--token",
                token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert init_res.returncode == 0, init_res.stderr
        clone_path = json.loads(init_res.stdout)["clone_path"]

        blank_form = httpx.post(
            f"{base_url}/ui/new",
            data={
                "name": "empty-bucket",
                "mode": "blank",
                "stack": "python",
                "token": token,
            },
            follow_redirects=False,
            timeout=5.0,
        )
        assert blank_form.status_code == 303

        # 1. Create petri experiment & run sandboxed harness (pass, timeout, and 32MiB OOM cap)
        petri_create = subprocess.run(
            [
                str(skit),
                "petri",
                "create",
                "--repo",
                "jonas/m3-lab",
                "--slug",
                "sandbox-check",
                "--title",
                "Verify cgroup sandbox",
                "--server",
                base_url,
                "--token",
                token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert petri_create.returncode == 0, petri_create.stderr

        # Passing sandbox run reads repo file
        ok_run = subprocess.run(
            [
                str(skit),
                "petri",
                "run",
                "--repo",
                "jonas/m3-lab",
                "--slug",
                "sandbox-check",
                "--timeout-secs",
                "10",
                "--memory-mb",
                "128",
                "--server",
                base_url,
                "--token",
                token,
                "--",
                "/bin/sh",
                "-c",
                "head -n 1 AGENTS.md",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert ok_run.returncode == 0, ok_run.stderr
        ok_payload = json.loads(ok_run.stdout)
        assert ok_payload["status"] == "passed"
        assert "AGENTS.md" in ok_payload["result"]["stdout_excerpt"]

        # Hard timeout test
        to_run = subprocess.run(
            [
                str(skit),
                "petri",
                "run",
                "--repo",
                "jonas/m3-lab",
                "--slug",
                "sandbox-check",
                "--timeout-secs",
                "1",
                "--memory-mb",
                "128",
                "--server",
                base_url,
                "--token",
                token,
                "--",
                "/bin/sh",
                "-c",
                "sleep 15",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert to_run.returncode == 0, to_run.stderr
        to_payload = json.loads(to_run.stdout)
        assert to_payload["status"] in ("timed_out", "failed")
        assert to_payload["result"]["duration_ms"] < 6000

        # Memory cap test (200 MiB allocation blocked by 32 MiB cgroup MemoryMax)
        oom_run = subprocess.run(
            [
                str(skit),
                "petri",
                "run",
                "--repo",
                "jonas/m3-lab",
                "--slug",
                "sandbox-check",
                "--timeout-secs",
                "10",
                "--memory-mb",
                "32",
                "--server",
                base_url,
                "--token",
                token,
                "--",
                "/usr/bin/python3",
                "-c",
                "a = bytearray(200 * 1024 * 1024); print(len(a))",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert oom_run.returncode == 0, oom_run.stderr
        assert json.loads(oom_run.stdout)["status"] == "failed"

        # 2. Remote bajs-check & deed (pass on clean scaffold, fail after pushing GPL SPDX file)
        bc_pass = subprocess.run(
            [
                str(skit),
                "bajs-check",
                "--repo",
                "jonas/m3-lab",
                "--server",
                base_url,
                "--token",
                token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert bc_pass.returncode == 0, bc_pass.stderr
        assert json.loads(bc_pass.stdout)["report"]["status"] == "pass"

        deed = subprocess.run(
            [
                str(skit),
                "deed",
                "--repo",
                "jonas/m3-lab",
                "--server",
                base_url,
                "--token",
                token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert deed.returncode == 0, deed.stderr
        deed_json = json.loads(deed.stdout)
        assert deed_json["license_spdx"] == "Apache-2.0"
        assert deed_json["latest_audit"]["status"] == "pass"

        # Push a conflicting SPDX header via real Git and verify bajs-check flags it
        clone_dir = tmp_path / "work"
        _git(tmp_path, "clone", _authed_url(base_url, "jonas", token, clone_path), str(clone_dir))
        (clone_dir / "src/m3_lab/gpl_file.py").write_text(
            "# SPDX-License-Identifier: GPL-3.0-only\n", encoding="utf-8"
        )
        _git(clone_dir, "add", "src/m3_lab/gpl_file.py")
        _git(clone_dir, "commit", "-m", "test: introduce conflicting license header")
        _git(clone_dir, "push", "origin", "main")

        bc_fail = subprocess.run(
            [
                str(skit),
                "bajs-check",
                "--repo",
                "jonas/m3-lab",
                "--server",
                base_url,
                "--token",
                token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert bc_fail.returncode == 0, bc_fail.stderr
        assert json.loads(bc_fail.stdout)["report"]["status"] == "fail"

        # 3. Plunger detects & removes stale Git lock file
        stale_lock = live_data / "repos/jonas/m3-lab.git/HEAD.lock"
        stale_lock.write_text("", encoding="utf-8")

        diag = subprocess.run(
            [str(skit), "plunger", "--server", base_url, "--token", token],
            capture_output=True,
            text=True,
            check=False,
        )
        assert diag.returncode == 0, diag.stderr
        assert json.loads(diag.stdout)["plunger"]["healthy"] is False

        unclog = subprocess.run(
            [str(skit), "plunger", "--unclog", "--server", base_url, "--token", token],
            capture_output=True,
            text=True,
            check=False,
        )
        assert unclog.returncode == 0, unclog.stderr
        assert json.loads(unclog.stdout)["plunger"]["healthy"] is True
        assert not stale_lock.exists()

        # 4. Septiktank atomic snapshot + rsync off-site sync
        snap = subprocess.run(
            [
                str(skit),
                "septiktank",
                "snapshot",
                "--target-kind",
                "rsync",
                "--destination",
                str(rsync_offsite),
                "--server",
                base_url,
                "--token",
                token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert snap.returncode == 0, snap.stderr
        snap_payload = json.loads(snap.stdout)
        synced_dir = Path(snap_payload["sync_report"]["remote_uri"])
        assert (synced_dir / "manifest.json").is_file()
        assert (synced_dir / "skithus.db").is_file()

    # 5. Restore from the off-site rsync snapshot into a brand-new clean data_dir
    restore = subprocess.run(
        [
            str(skit),
            "septiktank",
            "restore",
            str(synced_dir),
            "--target-dir",
            str(restored_data),
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert restore.returncode == 0, restore.stderr
    assert "jonas/m3-lab" in json.loads(restore.stdout)["repos_restored"]

    # 6. Boot a brand-new skitd against the restored directory and verify everything survived!
    with running_skitd(restored_data) as restored_url:
        me = httpx.get(
            f"{restored_url}/api/v1/me",
            headers={"Authorization": f"Bearer {token}"},
            timeout=5.0,
        )
        assert me.status_code == 200
        assert me.json()["subject"]["username"] == "jonas"

        restored_clone = tmp_path / "restored-clone"
        _git(
            tmp_path,
            "clone",
            _authed_url(restored_url, "jonas", token, "/jonas/m3-lab.git"),
            str(restored_clone),
        )
        assert (restored_clone / "SKILLS.md").is_file()
        assert (restored_clone / "src/m3_lab/gpl_file.py").is_file()
        assert os.path.isfile(restored_clone / "NOTICE")
