use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::config::{KubernetesRunnerConfig, RunnerKind};
use crate::error::{Result, SkitError};
use crate::traits::harness::{
    HarnessRequest, HarnessResult, HarnessRunner, build_kubernetes_deny_egress_policy,
    build_kubernetes_job_manifest,
};

const MAX_EXCERPT_BYTES: usize = 8192;

/// Zero-root local cgroup v2 sandbox using `systemd-run --user`.
/// Works cleanly on Ubuntu 24.04 (including GB10) without root or `AppArmor` overrides.
#[derive(Debug, Clone)]
pub struct SystemdSandboxRunner {
    systemd_run_bin: PathBuf,
}

impl Default for SystemdSandboxRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemdSandboxRunner {
    pub fn new() -> Self {
        Self {
            systemd_run_bin: PathBuf::from("/usr/bin/systemd-run"),
        }
    }

    pub fn is_available(&self) -> bool {
        self.systemd_run_bin.is_file()
    }
}

#[async_trait]
impl HarnessRunner for SystemdSandboxRunner {
    fn kind(&self) -> RunnerKind {
        RunnerKind::Systemd
    }

    async fn execute(&self, req: &HarnessRequest) -> Result<HarnessResult> {
        validate_request(req)?;
        if !self.is_available() {
            return Err(SkitError::Harness(format!(
                "systemd-run binary not found at {}",
                self.systemd_run_bin.display()
            )));
        }

        // Copy workspace into an isolated ephemeral directory so harness runs never mutate bare/host files.
        let sandbox_tmp = TempDir::new()?;
        let sandbox_work = sandbox_tmp.path().join("work");
        std::fs::create_dir_all(&sandbox_work)?;
        if req.workspace_dir.is_dir() {
            copy_dir_recursive(&req.workspace_dir, &sandbox_work)?;
        }

        let cpu_pct = (req.limits.cpu_millicores / 10).max(10);
        let mut cmd = Command::new(&self.systemd_run_bin);
        cmd.args(["--user", "--quiet", "--wait", "--pipe", "--collect"])
            .arg("-p")
            .arg(format!("WorkingDirectory={}", sandbox_work.display()))
            .arg("-p")
            .arg(format!("MemoryMax={}M", req.limits.memory_limit_mb))
            .arg("-p")
            .arg("MemorySwapMax=0")
            .arg("-p")
            .arg(format!("CPUQuota={cpu_pct}%"))
            .arg("-p")
            .arg("TasksMax=64")
            .arg("-p")
            .arg("NoNewPrivileges=yes")
            .arg("-p")
            .arg(format!("RuntimeMaxSec={}", req.limits.timeout_secs))
            .arg("-E")
            .arg(format!("HOME={}", sandbox_work.display()))
            .arg("-E")
            .arg(format!("SKITHUS_RUN_ID={}", req.run_id))
            .arg("-E")
            .arg(format!("SKITHUS_COMMIT_OID={}", req.commit_oid));

        for (k, v) in &req.env {
            cmd.arg("-E").arg(format!("{k}={v}"));
        }

        cmd.arg("--").args(&req.command);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        run_with_wall_timeout(cmd, RunnerKind::Systemd, req.limits.timeout_secs).await
    }
}

/// Zero-root Linux user-namespace sandbox backed by `bwrap` (Bubblewrap) + `prlimit`.
/// Note: requires host unprivileged userns permission (restricted by default on Ubuntu 24.04 `AppArmor`).
#[derive(Debug, Clone)]
pub struct BwrapRunner {
    bwrap_bin: PathBuf,
    prlimit_bin: Option<PathBuf>,
}

impl Default for BwrapRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl BwrapRunner {
    pub fn new() -> Self {
        let bwrap_bin = PathBuf::from("/usr/bin/bwrap");
        let prlimit_bin = ["/usr/bin/prlimit", "/bin/prlimit"]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file());
        Self {
            bwrap_bin,
            prlimit_bin,
        }
    }

    pub fn is_available(&self) -> bool {
        self.bwrap_bin.is_file()
    }
}

#[async_trait]
impl HarnessRunner for BwrapRunner {
    fn kind(&self) -> RunnerKind {
        RunnerKind::Bwrap
    }

    async fn execute(&self, req: &HarnessRequest) -> Result<HarnessResult> {
        validate_request(req)?;
        if !self.is_available() {
            return Err(SkitError::Harness(format!(
                "bwrap binary not found at {}",
                self.bwrap_bin.display()
            )));
        }

        let sandbox_tmp = TempDir::new()?;
        let sandbox_work = sandbox_tmp.path().join("work");
        std::fs::create_dir_all(&sandbox_work)?;
        if req.workspace_dir.is_dir() {
            copy_dir_recursive(&req.workspace_dir, &sandbox_work)?;
        }

        let mut cmd = Command::new(&self.bwrap_bin);
        cmd.arg("--unshare-all");
        if req.limits.allow_network {
            cmd.arg("--share-net");
        }
        cmd.args(["--die-with-parent", "--clearenv"]);

        for ro_dir in ["/usr", "/bin", "/lib", "/lib64", "/etc/alternatives"] {
            if Path::new(ro_dir).exists() {
                cmd.args(["--ro-bind", ro_dir, ro_dir]);
            }
        }
        if Path::new("/etc/ld.so.cache").is_file() {
            cmd.args(["--ro-bind", "/etc/ld.so.cache", "/etc/ld.so.cache"]);
        }

        cmd.args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
        cmd.arg("--bind").arg(&sandbox_work).arg("/work");
        cmd.args(["--chdir", "/work"]);
        cmd.args(["--setenv", "HOME", "/work"]);
        cmd.args(["--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin"]);
        cmd.args(["--setenv", "SKITHUS_RUN_ID", &req.run_id]);
        cmd.args(["--setenv", "SKITHUS_COMMIT_OID", &req.commit_oid]);
        for (k, v) in &req.env {
            cmd.args(["--setenv", k, v]);
        }

        if let Some(prlimit) = &self.prlimit_bin {
            let mem_bytes = req.limits.memory_limit_mb.saturating_mul(1024 * 1024);
            let cpu_secs = req.limits.timeout_secs.max(1);
            cmd.arg(prlimit)
                .arg(format!("--as={mem_bytes}"))
                .arg(format!("--cpu={cpu_secs}"))
                .arg("--");
        }

        cmd.args(&req.command);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        run_with_wall_timeout(cmd, RunnerKind::Bwrap, req.limits.timeout_secs).await
    }
}

/// Hardened Kubernetes `batch/v1` Job runner using `kubectl`.
#[derive(Debug, Clone)]
pub struct KubernetesJobRunner {
    config: KubernetesRunnerConfig,
    kubectl_bin: String,
}

impl KubernetesJobRunner {
    pub fn new(config: KubernetesRunnerConfig) -> Self {
        Self {
            config,
            kubectl_bin: "kubectl".to_string(),
        }
    }

    #[must_use]
    pub fn with_kubectl_bin(mut self, bin: impl Into<String>) -> Self {
        self.kubectl_bin = bin.into();
        self
    }

    pub fn base_kubectl_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(kc) = &self.config.kubeconfig {
            args.push("--kubeconfig".to_string());
            args.push(kc.display().to_string());
        }
        args.push("--namespace".to_string());
        args.push(self.config.namespace.clone());
        args
    }

    async fn apply_manifest(&self, manifest: &serde_json::Value) -> Result<()> {
        let mut cmd = Command::new(&self.kubectl_bin);
        cmd.args(self.base_kubectl_args())
            .args(["apply", "-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            SkitError::Harness(format!(
                "failed to invoke '{}' (is kubectl installed and kubeconfig configured?): {e}",
                self.kubectl_bin
            ))
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            let bytes = serde_json::to_vec(manifest)
                .map_err(|e| SkitError::Harness(format!("serialize k8s manifest: {e}")))?;
            stdin.write_all(&bytes).await?;
            drop(stdin);
        }
        let out = child.wait_with_output().await?;
        if !out.status.success() {
            return Err(SkitError::Harness(format!(
                "kubectl apply failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl HarnessRunner for KubernetesJobRunner {
    fn kind(&self) -> RunnerKind {
        RunnerKind::Kubernetes
    }

    async fn execute(&self, req: &HarnessRequest) -> Result<HarnessResult> {
        let job_manifest = build_kubernetes_job_manifest(req, &self.config)?;
        let job_name = job_manifest["metadata"]["name"]
            .as_str()
            .unwrap_or("skit-petri-run")
            .to_string();

        if !req.limits.allow_network {
            let policy = build_kubernetes_deny_egress_policy(&self.config.namespace);
            self.apply_manifest(&policy).await?;
        }
        self.apply_manifest(&job_manifest).await?;

        let started = Instant::now();
        let wait_timeout = format!("{}s", req.limits.timeout_secs.saturating_add(15));
        let wait_out = Command::new(&self.kubectl_bin)
            .args(self.base_kubectl_args())
            .args([
                "wait",
                "--for=condition=complete",
                &format!("--timeout={wait_timeout}"),
                &format!("job/{job_name}"),
            ])
            .output()
            .await
            .map_err(|e| SkitError::Harness(format!("kubectl wait failed: {e}")))?;

        let logs_out = Command::new(&self.kubectl_bin)
            .args(self.base_kubectl_args())
            .args(["logs", &format!("job/{job_name}")])
            .output()
            .await
            .ok();

        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stdout_excerpt = logs_out
            .as_ref()
            .map(|o| truncate_excerpt(&o.stdout))
            .unwrap_or_default();

        if wait_out.status.success() {
            Ok(HarnessResult {
                runner_kind: RunnerKind::Kubernetes,
                exit_code: 0,
                timed_out: false,
                duration_ms,
                stdout_excerpt,
                stderr_excerpt: String::new(),
            })
        } else {
            let stderr = truncate_excerpt(&wait_out.stderr);
            let timed_out = stderr.contains("timed out");
            Ok(HarnessResult {
                runner_kind: RunnerKind::Kubernetes,
                exit_code: if timed_out { 124 } else { 1 },
                timed_out,
                duration_ms,
                stdout_excerpt,
                stderr_excerpt: stderr,
            })
        }
    }
}

fn validate_request(req: &HarnessRequest) -> Result<()> {
    if req.command.is_empty() {
        return Err(SkitError::Harness(
            "harness command cannot be empty".to_string(),
        ));
    }
    if req.limits.timeout_secs == 0 {
        return Err(SkitError::Harness(
            "harness timeout_secs must be greater than 0".to_string(),
        ));
    }
    Ok(())
}

async fn run_with_wall_timeout(
    mut cmd: Command,
    runner_kind: RunnerKind,
    timeout_secs: u64,
) -> Result<HarnessResult> {
    let started = Instant::now();
    let child = cmd
        .spawn()
        .map_err(|e| SkitError::Harness(format!("failed to spawn {runner_kind:?} sandbox: {e}")))?;

    let timeout = Duration::from_secs(timeout_secs);
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => {
            let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            Ok(HarnessResult {
                runner_kind,
                exit_code: output.status.code().unwrap_or(-1),
                timed_out: false,
                duration_ms,
                stdout_excerpt: truncate_excerpt(&output.stdout),
                stderr_excerpt: truncate_excerpt(&output.stderr),
            })
        }
        Ok(Err(e)) => Err(SkitError::Harness(format!(
            "sandbox process wait failed: {e}"
        ))),
        Err(_) => {
            let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            Ok(HarnessResult {
                runner_kind,
                exit_code: 124,
                timed_out: true,
                duration_ms,
                stdout_excerpt: String::new(),
                stderr_excerpt: format!(
                    "harness killed after exceeding {timeout_secs}s wall-clock timeout"
                ),
            })
        }
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            std::fs::create_dir_all(&target)?;
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn truncate_excerpt(bytes: &[u8]) -> String {
    if bytes.len() <= MAX_EXCERPT_BYTES {
        String::from_utf8_lossy(bytes).to_string()
    } else {
        let mut s = String::from_utf8_lossy(&bytes[..MAX_EXCERPT_BYTES]).to_string();
        s.push_str("\n...[truncated]");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::harness::HarnessLimits;

    #[tokio::test]
    async fn systemd_sandbox_runs_command_and_isolates_workspace() {
        let runner = SystemdSandboxRunner::new();
        assert!(runner.is_available(), "systemd-run must be present on GB10");

        let work = TempDir::new().expect("tempdir");
        std::fs::write(work.path().join("input.txt"), "hello cgroup sandbox").expect("write");

        let req = HarnessRequest {
            run_id: "run-ok".to_string(),
            repo_name: "demo".to_string(),
            commit_oid: "abc123".to_string(),
            workspace_dir: work.path().to_path_buf(),
            command: vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "cat input.txt && echo mutated > input.txt".to_string(),
            ],
            env: vec![],
            limits: HarnessLimits {
                timeout_secs: 10,
                memory_limit_mb: 128,
                cpu_millicores: 500,
                allow_network: false,
            },
        };

        let res = runner.execute(&req).await.expect("systemd sandbox run");
        assert_eq!(res.runner_kind, RunnerKind::Systemd);
        assert!(!res.timed_out);
        assert_eq!(res.exit_code, 0, "stderr: {}", res.stderr_excerpt);
        assert!(res.stdout_excerpt.contains("hello cgroup sandbox"));
        // Host workspace was NOT mutated
        assert_eq!(
            std::fs::read_to_string(work.path().join("input.txt")).expect("read"),
            "hello cgroup sandbox"
        );
    }

    #[tokio::test]
    async fn systemd_sandbox_enforces_hard_timeout() {
        let runner = SystemdSandboxRunner::new();
        let work = TempDir::new().expect("tempdir");
        let req = HarnessRequest {
            run_id: "run-timeout".to_string(),
            repo_name: "demo".to_string(),
            commit_oid: "abc123".to_string(),
            workspace_dir: work.path().to_path_buf(),
            command: vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "sleep 15".to_string(),
            ],
            env: vec![],
            limits: HarnessLimits {
                timeout_secs: 1,
                memory_limit_mb: 128,
                cpu_millicores: 500,
                allow_network: false,
            },
        };

        let res = runner.execute(&req).await.expect("timeout result");
        assert!(res.timed_out || res.exit_code != 0);
        assert!(res.duration_ms < 6000);
    }

    #[tokio::test]
    async fn systemd_sandbox_enforces_memory_cap_and_propagates_exit_code() {
        let runner = SystemdSandboxRunner::new();
        let work = TempDir::new().expect("tempdir");

        // Propagates non-zero exit code cleanly
        let exit_req = HarnessRequest {
            run_id: "run-exit".to_string(),
            repo_name: "demo".to_string(),
            commit_oid: "abc123".to_string(),
            workspace_dir: work.path().to_path_buf(),
            command: vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "exit 42".to_string(),
            ],
            env: vec![],
            limits: HarnessLimits::default(),
        };
        let exit_out = runner.execute(&exit_req).await.expect("exit 42");
        assert!(!exit_out.timed_out);
        assert_eq!(exit_out.exit_code, 42);

        // Enforces MemoryMax cap (trying to allocate 200 MiB inside a 32 MiB cgroup gets OOM-killed)
        let oom_req = HarnessRequest {
            run_id: "run-oom".to_string(),
            repo_name: "demo".to_string(),
            commit_oid: "abc123".to_string(),
            workspace_dir: work.path().to_path_buf(),
            command: vec![
                "/usr/bin/python3".to_string(),
                "-c".to_string(),
                "a = bytearray(200 * 1024 * 1024); print(len(a))".to_string(),
            ],
            env: vec![],
            limits: HarnessLimits {
                timeout_secs: 10,
                memory_limit_mb: 32,
                cpu_millicores: 500,
                allow_network: false,
            },
        };
        let oom_out = runner.execute(&oom_req).await.expect("oom capped");
        assert_ne!(
            oom_out.exit_code, 0,
            "200 MiB allocation should be blocked by 32 MiB cgroup MemoryMax"
        );
    }

    #[tokio::test]
    async fn kubernetes_runner_builds_namespace_args_and_errors_cleanly_when_kubectl_missing() {
        let cfg = KubernetesRunnerConfig {
            namespace: "skithus-test".to_string(),
            kubeconfig: Some(PathBuf::from("/tmp/fake-kubeconfig")),
            ..KubernetesRunnerConfig::default()
        };
        let runner = KubernetesJobRunner::new(cfg).with_kubectl_bin("/nonexistent/kubectl");
        assert_eq!(
            runner.base_kubectl_args(),
            vec![
                "--kubeconfig",
                "/tmp/fake-kubeconfig",
                "--namespace",
                "skithus-test"
            ]
        );

        let req = HarnessRequest {
            run_id: "k8s-run-1".to_string(),
            repo_name: "demo".to_string(),
            commit_oid: "deadbeef".to_string(),
            workspace_dir: PathBuf::from("/tmp"),
            command: vec!["echo".to_string(), "ok".to_string()],
            env: vec![],
            limits: HarnessLimits::default(),
        };
        let err = runner
            .execute(&req)
            .await
            .expect_err("missing kubectl should return clean Harness error");
        assert!(err.to_string().contains("kubectl"));
    }
}
