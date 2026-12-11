# ADR-0003: Isolated Harness Execution (Kubernetes Jobs + Bubblewrap) and Tailscale-First Binding

- **Status**: Accepted
- **Date**: 2026-12-11

## Context
SkitHus runs `petri` and `nudge` test harnesses on a shared Linux workstation (e.g. Dell GB10) that may already host active GPU/LLM workloads and sits on a private Tailscale tailnet. We prefer **Kubernetes** over Docker for container-based harness execution, with zero-root local isolation when no cluster is configured.

## Decision
1. **Tailscale-first networking**: `skitd` binds by default to `127.0.0.1:7470` (fronted by `tailscale serve` or `tailscale funnel`) or a specific Tailscale IPv4 address via `SKITHUS_BIND_ADDR`. Public `0.0.0.0` binding is disallowed unless explicitly opted into via config.
2. **Modular `HarnessRunner` trait** with three first-class backends (no Docker dependency):
   - **`KubernetesJobRunner`** (preferred cluster/container backend): Generates and submits hardened ephemeral `batch/v1` Jobs with:
     - `backoffLimit: 0`
     - `activeDeadlineSeconds` (hard timeout)
     - `ttlSecondsAfterFinished` (automatic pod/job cleanup)
     - `automountServiceAccountToken: false`
     - Pod/container security context: `runAsNonRoot: true`, `runAsUser: 65532`, `runAsGroup: 65532`, `fsGroup: 65532`, `allowPrivilegeEscalation: false`, `readOnlyRootFilesystem: true`, `capabilities.drop: ["ALL"]`, `seccompProfile.type: RuntimeDefault`
     - Explicit CPU & memory `resources.requests` and `resources.limits`
     - Network-isolated label (`skithus.io/network-policy: deny-egress`) paired with a default-deny `NetworkPolicy` manifest in the runner namespace
     - Scratch `emptyDir` mounted at `/work` with `sizeLimit`
   - **`SystemdSandboxRunner`** (default zero-root local cgroup v2 backend on Ubuntu 24.04 GB10): Uses `systemd-run --user --quiet --wait --pipe --collect` with kernel cgroup v2 `MemoryMax`, `MemorySwapMax=0`, `CPUQuota`, `TasksMax=64`, `NoNewPrivileges=yes`, `RuntimeMaxSec`, and an isolated ephemeral copy of the workspace — works cleanly under Ubuntu 24.04 AppArmor without root or AppArmor overrides.
   - **`BwrapRunner`** (optional local Linux user-namespace sandbox): Uses `/usr/bin/bwrap --unshare-all` + `prlimit` on hosts whose userns policy permits unprivileged Bubblewrap.
3. Never run untrusted harness commands directly on the bare host without a sandbox.

## Consequences
- Harness specs and Kubernetes `batch/v1` Job + `NetworkPolicy` manifests are deterministic, testable in unit tests without requiring a live cluster, and immediately executable against any configured `kubectl` context (`k3s`, `kind`, or remote cluster).
- Local GB10 development and CI can execute real sandboxed runs today via `bwrap` without root or Docker daemon privileges.
