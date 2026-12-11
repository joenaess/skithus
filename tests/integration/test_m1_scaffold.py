"""Milestone 1 contract & CLI smoke tests for SkitHus."""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]


def _cargo_bin(name: str) -> Path:
    binary = REPO_ROOT / "target" / "debug" / name
    assert binary.is_file(), (
        f"Expected built binary at {binary}. Run `pixi run test-rust` or `cargo build` first."
    )
    return binary


def test_required_docs_and_licenses_exist() -> None:
    expected = [
        "LICENSE",
        "NOTICE",
        "AGENTS.md",
        "SKILLS.md",
        "pixi.toml",
        "pyproject.toml",
        "crates/skit-core/AGENTS.md",
        "crates/skit-daemon/AGENTS.md",
        "tests/AGENTS.md",
        "docs/glossary.md",
        "docs/getting-started.md",
        "deploy/skitd.service",
        "deploy/skithus-backup.service",
        "deploy/skithus-backup.timer",
        "deploy/k8s/namespace-and-netpol.yaml",
        ".github/workflows/ci.yml",
        "docs/adr/0001-git-and-ref-layout.md",
        "docs/adr/0002-sqlite-and-atomic-backups.md",
        "docs/adr/0003-sandbox-k8s-and-tailscale.md",
        "docs/agents/workflow.md",
        "docs/agents/tdd-checklist.md",
        "docs/agents/retro-log.md",
        "docs/agents/specs/m1-scaffold.md",
    ]
    missing = [rel for rel in expected if not (REPO_ROOT / rel).is_file()]
    assert not missing, f"Missing required Milestone 1 files: {missing}"
    assert not (REPO_ROOT / "LICENSE-MIT").exists()
    assert not (REPO_ROOT / "CLAUDE.md").exists()
    assert "Apache License" in (REPO_ROOT / "LICENSE").read_text(encoding="utf-8")
    assert 'license = "Apache-2.0"' in (REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8")
    assert "Jonas Lind" in (REPO_ROOT / "NOTICE").read_text(encoding="utf-8")
    assert "HejAI AB" in (REPO_ROOT / "NOTICE").read_text(encoding="utf-8")
    assert 'license = { text = "Apache-2.0" }' in (REPO_ROOT / "pyproject.toml").read_text(
        encoding="utf-8"
    )


def test_skitd_check_config_initializes_isolated_data_dir(tmp_path: Path) -> None:
    skitd = _cargo_bin("skitd")
    data_dir = tmp_path / "runtime"
    proc = subprocess.run(
        [
            str(skitd),
            "--bind",
            "127.0.0.1:0",
            "--data-dir",
            str(data_dir),
            "--runner",
            "kubernetes",
            "--check-config",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, f"skitd failed: {proc.stderr}"
    assert "schema_v=3" in proc.stdout
    assert (data_dir / "skithus.db").is_file()
    assert (data_dir / "repos").is_dir()
    assert (data_dir / "snapshots").is_dir()
    assert (data_dir / "blobs").is_dir()


def test_skitd_refuses_public_bind_without_opt_in(tmp_path: Path) -> None:
    skitd = _cargo_bin("skitd")
    proc = subprocess.run(
        [
            str(skitd),
            "--bind",
            "0.0.0.0:7470",
            "--data-dir",
            str(tmp_path / "runtime"),
            "--check-config",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode != 0
    assert "allow_public_bind" in proc.stderr


def test_skit_flush_enforces_safety_guards() -> None:
    skit = _cargo_bin("skit")

    no_target = subprocess.run([str(skit), "flush"], capture_output=True, text=True, check=False)
    assert no_target.returncode != 0
    assert "no target specified" in no_target.stderr

    no_force = subprocess.run(
        [str(skit), "flush", "--petri", "exp-1"],
        capture_output=True,
        text=True,
        check=False,
    )
    assert no_force.returncode != 0
    assert "--force" in no_force.stderr

    dry_run = subprocess.run(
        [str(skit), "flush", "--petri", "exp-1", "--dry-run"],
        capture_output=True,
        text=True,
        check=False,
    )
    assert dry_run.returncode == 0, dry_run.stderr
    assert "[dry-run]" in dry_run.stdout


def test_skit_k8s_preview_emits_hardened_job_and_network_policy() -> None:
    skit = _cargo_bin("skit")
    proc = subprocess.run(
        [
            str(skit),
            "k8s-preview",
            "--run-id",
            "exp-01",
            "--repo",
            "skithus",
            "--",
            "sh",
            "-c",
            "echo hello",
        ],
        capture_output=True,
        text=True,
        check=False,
        env={**os.environ, "RUST_LOG": "error"},
    )
    assert proc.returncode == 0, proc.stderr
    payload = json.loads(proc.stdout)
    job = payload["job"]
    policy = payload["network_policy"]

    assert job["kind"] == "Job"
    assert job["spec"]["backoffLimit"] == 0
    assert job["spec"]["activeDeadlineSeconds"] == 60
    pod_spec = job["spec"]["template"]["spec"]
    assert pod_spec["automountServiceAccountToken"] is False
    assert pod_spec["securityContext"]["runAsNonRoot"] is True
    container = pod_spec["containers"][0]
    assert container["securityContext"]["readOnlyRootFilesystem"] is True
    assert container["securityContext"]["allowPrivilegeEscalation"] is False
    assert policy["kind"] == "NetworkPolicy"
    assert policy["spec"]["policyTypes"] == ["Ingress", "Egress"]
