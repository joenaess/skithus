"""Milestone 2 end-to-end integration tests against a live ephemeral `skitd`."""

from __future__ import annotations

import json
import os
import subprocess
import time
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path
from urllib.parse import urlparse

import httpx

REPO_ROOT = Path(__file__).resolve().parents[2]


def _cargo_bin(name: str) -> Path:
    binary = REPO_ROOT / "target" / "debug" / name
    assert binary.is_file(), f"Missing built binary: {binary}"
    return binary


@contextmanager
def running_skitd(data_dir: Path) -> Iterator[str]:
    """Start an ephemeral `skitd` bound to 127.0.0.1:0 and yield its base URL."""
    skitd = _cargo_bin("skitd")
    proc = subprocess.Popen(
        [
            str(skitd),
            "--bind",
            "127.0.0.1:0",
            "--data-dir",
            str(data_dir),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env={**os.environ, "RUST_LOG": "info"},
    )
    base_url: str | None = None
    try:
        assert proc.stdout is not None
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            line = proc.stdout.readline()
            if not line:
                if proc.poll() is not None:
                    stderr = proc.stderr.read() if proc.stderr else ""
                    raise AssertionError(f"skitd exited prematurely: {stderr}")
                time.sleep(0.05)
                continue
            if line.startswith("SKITHUS_LISTENING="):
                base_url = line.split("=", 1)[1].strip()
                break
        assert base_url is not None, "Timed out waiting for SKITHUS_LISTENING"

        # Confirm healthz responds before yielding
        resp = httpx.get(f"{base_url}/healthz", timeout=5.0)
        assert resp.status_code == 200
        assert resp.json()["status"] == "ok"
        yield base_url
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


def _git(cwd: Path, *args: str) -> str:
    env = {
        **os.environ,
        "GIT_AUTHOR_NAME": "Skit Tester",
        "GIT_AUTHOR_EMAIL": "tester@skithus.local",
        "GIT_COMMITTER_NAME": "Skit Tester",
        "GIT_COMMITTER_EMAIL": "tester@skithus.local",
        "GIT_TERMINAL_PROMPT": "0",
    }
    proc = subprocess.run(
        ["git", *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )
    assert proc.returncode == 0, f"git {args} failed:\nSTDOUT:{proc.stdout}\nSTDERR:{proc.stderr}"
    return proc.stdout.strip()


def _authed_clone_url(base_url: str, username: str, token: str, clone_path: str) -> str:
    parsed = urlparse(base_url)
    return f"{parsed.scheme}://{username}:{token}@{parsed.netloc}{clone_path}"


def test_local_skit_init_creates_lint_and_test_clean_python_repo(tmp_path: Path) -> None:
    skit = _cargo_bin("skit")
    repo_dir = tmp_path / "py-starter"

    proc = subprocess.run(
        [
            str(skit),
            "init",
            "py-starter",
            "--stack",
            "python",
            "--dir",
            str(repo_dir),
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, proc.stderr
    assert (repo_dir / ".git").is_dir()
    assert (repo_dir / "LICENSE").is_file()
    assert "Apache License" in (repo_dir / "LICENSE").read_text(encoding="utf-8")
    assert (repo_dir / "AGENTS.md").is_file()
    assert (repo_dir / "SKILLS.md").is_file()
    assert not (repo_dir / "CLAUDE.md").exists()
    assert (repo_dir / "src/AGENTS.md").is_file()
    assert (repo_dir / "tests/AGENTS.md").is_file()
    assert (repo_dir / "docs/agents/skills/continuous-testing/SKILL.md").is_file()
    assert (repo_dir / "docs/agents/skills/lint-and-quality/SKILL.md").is_file()
    assert (repo_dir / "docs/agents/skills/slice-and-retro/SKILL.md").is_file()
    assert (repo_dir / "pyproject.toml").is_file()
    assert not (repo_dir / "pixi.toml").exists()

    # Verify generated Python code actually passes ruff & pytest using our test venv tools
    ruff_check = subprocess.run(
        ["ruff", "check", str(repo_dir)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert ruff_check.returncode == 0, f"Generated repo failed ruff check:\n{ruff_check.stdout}"

    ruff_fmt = subprocess.run(
        ["ruff", "format", "--check", str(repo_dir)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert ruff_fmt.returncode == 0, f"Generated repo failed ruff format:\n{ruff_fmt.stdout}"

    pytest_run = subprocess.run(
        ["pytest", "-v"],
        cwd=repo_dir,
        capture_output=True,
        text=True,
        check=False,
    )
    assert pytest_run.returncode == 0, f"Generated repo failed pytest:\n{pytest_run.stdout}"
    assert "2 passed" in pytest_run.stdout


def test_full_forge_lifecycle_auth_git_http_petri_nudge_weld_flush_and_ui(tmp_path: Path) -> None:
    skit = _cargo_bin("skit")

    with running_skitd(tmp_path / "data") as base_url:
        # 1. Unauthenticated API request is rejected
        unauth = httpx.get(f"{base_url}/api/v1/repos", timeout=5.0)
        assert unauth.status_code == 401

        # 2. Bootstrap admin account (second attempt must fail with 409)
        boot = httpx.post(
            f"{base_url}/api/v1/bootstrap",
            json={
                "username": "jonas",
                "display_name": "Jonas",
                "password": "admin-password-123",
            },
            timeout=5.0,
        )
        assert boot.status_code == 201, boot.text
        admin_token = boot.json()["token"]
        assert admin_token.startswith("skit_")

        boot_again = httpx.post(
            f"{base_url}/api/v1/bootstrap",
            json={"username": "other", "password": "other-password-123"},
            timeout=5.0,
        )
        assert boot_again.status_code == 409

        # 3. Mint single-use invite and register friend
        inv = httpx.post(
            f"{base_url}/api/v1/invites",
            headers={"Authorization": f"Bearer {admin_token}"},
            json={"max_uses": 1},
            timeout=5.0,
        )
        assert inv.status_code == 201, inv.text
        invite_code = inv.json()["invite_code"]

        reg = httpx.post(
            f"{base_url}/api/v1/register",
            json={
                "invite_code": invite_code,
                "username": "friend",
                "password": "friend-password-123",
            },
            timeout=5.0,
        )
        assert reg.status_code == 201, reg.text
        friend_token = reg.json()["token"]

        # Exhausted invite must be rejected
        reg_again = httpx.post(
            f"{base_url}/api/v1/register",
            json={
                "invite_code": invite_code,
                "username": "intruder",
                "password": "intruder-password-123",
            },
            timeout=5.0,
        )
        assert reg_again.status_code == 401

        # 4. Create a hybrid python-rust repo via `skit init --server` (auto-clones into --dir)
        auto_clone_dir = tmp_path / "auto-cloned"
        init_proc = subprocess.run(
            [
                str(skit),
                "init",
                "lab-hybrid",
                "--stack",
                "python-rust",
                "--description",
                "Hybrid ML lab",
                "--dir",
                str(auto_clone_dir),
                "--server",
                base_url,
                "--token",
                admin_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert init_proc.returncode == 0, init_proc.stderr
        created = json.loads(init_proc.stdout)
        assert created["owner"] == "jonas"
        assert created["repository"]["license_spdx"] == "Apache-2.0"
        assert created["scaffold_files_count"] >= 20
        assert created["local_dir"] == str(auto_clone_dir)
        assert (auto_clone_dir / ".git").is_dir()
        assert (auto_clone_dir / "AGENTS.md").is_file()
        assert (auto_clone_dir / "SKILLS.md").is_file()
        clone_path = created["clone_path"]

        # 5. Unauthenticated `git clone` must fail
        unauth_clone = subprocess.run(
            ["git", "clone", f"{base_url}{clone_path}", str(tmp_path / "should-fail")],
            capture_output=True,
            text=True,
            check=False,
            env={**os.environ, "GIT_TERMINAL_PROMPT": "0"},
        )
        assert unauth_clone.returncode != 0

        # 6. Authenticated `git clone` receives the full agent/skill + pixi + uv + cargo scaffold
        clone_dir = tmp_path / "cloned"
        clone_url = _authed_clone_url(base_url, "jonas", admin_token, clone_path)
        _git(tmp_path, "clone", clone_url, str(clone_dir))

        for rel in [
            "LICENSE",
            "NOTICE",
            "README.md",
            "AGENTS.md",
            "SKILLS.md",
            "src/AGENTS.md",
            "tests/AGENTS.md",
            "pixi.toml",
            "pyproject.toml",
            "Cargo.toml",
            "docs/agents/README.md",
            "docs/agents/workflow.md",
            "docs/agents/linting.md",
            "docs/agents/skills/continuous-testing/SKILL.md",
            "docs/agents/skills/lint-and-quality/SKILL.md",
            "docs/agents/skills/slice-and-retro/SKILL.md",
            "src/lab_hybrid/__init__.py",
            "tests/test_smoke.py",
        ]:
            assert (clone_dir / rel).is_file(), f"Missing scaffolded file in clone: {rel}"

        # Generated hybrid repo's Python side passes ruff & pytest immediately
        ruff_res = subprocess.run(
            ["ruff", "check", str(clone_dir)], capture_output=True, text=True, check=False
        )
        assert ruff_res.returncode == 0, ruff_res.stdout
        py_res = subprocess.run(
            ["pytest", "-v"], cwd=clone_dir, capture_output=True, text=True, check=False
        )
        assert py_res.returncode == 0, py_res.stdout
        assert "2 passed" in py_res.stdout

        # 7. Create a petri experiment and push a commit to refs/petri/exp-bench
        petri_proc = subprocess.run(
            [
                str(skit),
                "petri",
                "create",
                "--repo",
                "jonas/lab-hybrid",
                "--slug",
                "exp-bench",
                "--title",
                "Benchmark runner",
                "--harness-cmd",
                "pytest -v",
                "--server",
                base_url,
                "--token",
                admin_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert petri_proc.returncode == 0, petri_proc.stderr
        assert json.loads(petri_proc.stdout)["petri"]["petri_ref"] == "refs/petri/exp-bench"

        # 8. Friend creates a nudge, pushes a change to refs/nudges/1, and admin welds it
        nudge_proc = subprocess.run(
            [
                str(skit),
                "nudge",
                "create",
                "--repo",
                "jonas/lab-hybrid",
                "--title",
                "Add experiment notes",
                "--body",
                "Adds `NOTES.md`.",
                "--server",
                base_url,
                "--token",
                friend_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert nudge_proc.returncode == 0, nudge_proc.stderr
        assert json.loads(nudge_proc.stdout)["nudge"]["source_ref"] == "refs/nudges/1"

        _git(clone_dir, "checkout", "-b", "nudge-1-branch")
        (clone_dir / "NOTES.md").write_text("# Welded Note\n", encoding="utf-8")
        _git(clone_dir, "add", "NOTES.md")
        _git(clone_dir, "commit", "-m", "docs: add welded note")
        _git(clone_dir, "push", "origin", "HEAD:refs/nudges/1")
        _git(clone_dir, "checkout", "main")

        weld_proc = subprocess.run(
            [
                str(skit),
                "weld",
                "1",
                "--repo",
                "jonas/lab-hybrid",
                "--server",
                base_url,
                "--token",
                admin_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert weld_proc.returncode == 0, weld_proc.stderr
        assert json.loads(weld_proc.stdout)["status"] == "welded"

        _git(clone_dir, "pull", "origin", "main")
        assert (clone_dir / "NOTES.md").read_text(encoding="utf-8") == "# Welded Note\n"

        # 9. Guarded flush: dry-run preserves ref, --force deletes ref & marks flushed
        dry_flush = subprocess.run(
            [
                str(skit),
                "flush",
                "--petri",
                "exp-bench",
                "--dry-run",
                "--repo",
                "jonas/lab-hybrid",
                "--server",
                base_url,
                "--token",
                admin_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert dry_flush.returncode == 0, dry_flush.stderr
        assert json.loads(dry_flush.stdout)["modified"] is False

        force_flush = subprocess.run(
            [
                str(skit),
                "flush",
                "--petri",
                "exp-bench",
                "--force",
                "--repo",
                "jonas/lab-hybrid",
                "--server",
                base_url,
                "--token",
                admin_token,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert force_flush.returncode == 0, force_flush.stderr
        assert json.loads(force_flush.stdout)["modified"] is True

        repo_state = httpx.get(
            f"{base_url}/api/v1/repos/jonas/lab-hybrid",
            headers={"Authorization": f"Bearer {admin_token}"},
            timeout=5.0,
        ).json()
        ref_names = [pair[0] for pair in repo_state["refs"]]
        assert "refs/petri/exp-bench" not in ref_names
        assert repo_state["petri"][0]["status"] == "flushed"

        # 10. Markdown HTML UI renders dashboard, repo overview, AGENTS.md, SKILL.md, and /ui/new
        dash = httpx.get(f"{base_url}/", timeout=5.0)
        assert dash.status_code == 200
        assert "jonas/lab-hybrid" in dash.text
        assert "Jonas Lind" in dash.text
        assert "HejAI AB" in dash.text

        overview = httpx.get(f"{base_url}/ui/jonas/lab-hybrid", timeout=5.0)
        assert overview.status_code == 200
        assert "Apache-2.0" in overview.text
        assert "docs/agents/skills/continuous-testing/SKILL.md" in overview.text

        skill_doc = httpx.get(
            f"{base_url}/ui/jonas/lab-hybrid/doc/docs/agents/skills/continuous-testing/SKILL.md",
            timeout=5.0,
        )
        assert skill_doc.status_code == 200
        assert "Continuous Thorough Testing" in skill_doc.text

        # 11. Effortless default new-repo flow via plain HTML form (/ui/new)
        new_form = httpx.get(f"{base_url}/ui/new", timeout=5.0)
        assert new_form.status_code == 200
        assert "Plant a New Repo" in new_form.text

        form_submit = httpx.post(
            f"{base_url}/ui/new",
            data={
                "name": "quick-ui-repo",
                "stack": "python",
                "description": "Created via plain UI",
                "token": admin_token,
            },
            follow_redirects=False,
            timeout=5.0,
        )
        assert form_submit.status_code == 303, form_submit.text
        assert form_submit.headers["location"] == "/ui/jonas/quick-ui-repo"
        ui_repo_page = httpx.get(f"{base_url}/ui/jonas/quick-ui-repo", timeout=5.0)
        assert ui_repo_page.status_code == 200
        assert "Created via plain UI" in ui_repo_page.text
        assert "AGENTS.md" in ui_repo_page.text
