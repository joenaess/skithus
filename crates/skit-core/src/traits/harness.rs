use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::{KubernetesRunnerConfig, RunnerKind};
use crate::error::{Result, SkitError};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessLimits {
    pub timeout_secs: u64,
    pub memory_limit_mb: u64,
    pub cpu_millicores: u32,
    pub allow_network: bool,
}

impl Default for HarnessLimits {
    fn default() -> Self {
        Self {
            timeout_secs: 120,
            memory_limit_mb: 512,
            cpu_millicores: 1000,
            allow_network: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessRequest {
    pub run_id: String,
    pub repo_name: String,
    pub commit_oid: String,
    pub workspace_dir: PathBuf,
    pub command: Vec<String>,
    pub env: Vec<(String, String)>,
    pub limits: HarnessLimits,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessResult {
    pub runner_kind: RunnerKind,
    pub exit_code: i32,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub stdout_excerpt: String,
    pub stderr_excerpt: String,
}

/// Sandboxed execution boundary for `petri` and `nudge` test harnesses.
/// Implementations must enforce timeouts, memory/CPU caps, and network isolation.
#[async_trait]
pub trait HarnessRunner: Send + Sync {
    fn kind(&self) -> RunnerKind;

    async fn execute(&self, req: &HarnessRequest) -> Result<HarnessResult>;
}

/// Sanitize an arbitrary identifier into a DNS-1123 Kubernetes resource name suffix.
pub fn k8s_dns_label(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(max_len);
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "run".to_string()
    } else {
        out
    }
}

/// Build a hardened ephemeral Kubernetes `batch/v1` Job manifest for a harness run.
pub fn build_kubernetes_job_manifest(
    req: &HarnessRequest,
    cfg: &KubernetesRunnerConfig,
) -> Result<Value> {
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

    let suffix = k8s_dns_label(&req.run_id, 40);
    let job_name = format!("skit-petri-{suffix}");
    let work_size = format!("{}Mi", cfg.work_dir_size_limit_mb);
    let net_label = if req.limits.allow_network {
        "allow-egress"
    } else {
        "deny-egress"
    };
    let container = build_harness_container_spec(req, cfg);

    Ok(json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name,
            "namespace": cfg.namespace,
            "labels": {
                "app.kubernetes.io/managed-by": "skithus",
                "skithus.io/repo": k8s_dns_label(&req.repo_name, 63),
                "skithus.io/run-id": suffix,
                "skithus.io/network-policy": net_label
            }
        },
        "spec": {
            "backoffLimit": 0,
            "activeDeadlineSeconds": req.limits.timeout_secs,
            "ttlSecondsAfterFinished": cfg.ttl_seconds_after_finished,
            "template": {
                "metadata": {
                    "labels": {
                        "app.kubernetes.io/managed-by": "skithus",
                        "skithus.io/run-id": suffix,
                        "skithus.io/network-policy": net_label
                    }
                },
                "spec": {
                    "restartPolicy": "Never",
                    "automountServiceAccountToken": false,
                    "securityContext": {
                        "runAsNonRoot": true,
                        "runAsUser": 65532,
                        "runAsGroup": 65532,
                        "fsGroup": 65532,
                        "seccompProfile": {
                            "type": "RuntimeDefault"
                        }
                    },
                    "containers": [container],
                    "volumes": [
                        {
                            "name": "work",
                            "emptyDir": {
                                "sizeLimit": work_size
                            }
                        }
                    ]
                }
            }
        }
    }))
}

fn build_harness_container_spec(req: &HarnessRequest, cfg: &KubernetesRunnerConfig) -> Value {
    let cpu_str = format!("{}m", req.limits.cpu_millicores);
    let mem_str = format!("{}Mi", req.limits.memory_limit_mb);
    let mut env_entries: Vec<Value> = req
        .env
        .iter()
        .map(|(k, v)| json!({ "name": k, "value": v }))
        .collect();
    env_entries.push(json!({ "name": "SKITHUS_RUN_ID", "value": req.run_id }));
    env_entries.push(json!({ "name": "SKITHUS_COMMIT_OID", "value": req.commit_oid }));
    env_entries.push(json!({ "name": "HOME", "value": "/work" }));

    json!({
        "name": "harness",
        "image": cfg.image,
        "command": req.command,
        "workingDir": "/work",
        "env": env_entries,
        "securityContext": {
            "allowPrivilegeEscalation": false,
            "readOnlyRootFilesystem": true,
            "capabilities": {
                "drop": ["ALL"]
            }
        },
        "resources": {
            "requests": {
                "cpu": cpu_str,
                "memory": mem_str
            },
            "limits": {
                "cpu": cpu_str,
                "memory": mem_str
            }
        },
        "volumeMounts": [
            {
                "name": "work",
                "mountPath": "/work"
            }
        ]
    })
}

/// Build the default-deny `NetworkPolicy` applied to network-isolated `SkitHus` runner pods.
pub fn build_kubernetes_deny_egress_policy(namespace: &str) -> Value {
    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "NetworkPolicy",
        "metadata": {
            "name": "skithus-runner-deny-all",
            "namespace": namespace
        },
        "spec": {
            "podSelector": {
                "matchLabels": {
                    "skithus.io/network-policy": "deny-egress"
                }
            },
            "policyTypes": ["Ingress", "Egress"]
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request() -> HarnessRequest {
        HarnessRequest {
            run_id: "Run_2026_Alpha!".to_string(),
            repo_name: "demo-repo".to_string(),
            commit_oid: "deadbeef".to_string(),
            workspace_dir: PathBuf::from("/tmp/work"),
            command: vec!["sh".to_string(), "-c".to_string(), "echo ok".to_string()],
            env: vec![("CI".to_string(), "1".to_string())],
            limits: HarnessLimits {
                timeout_secs: 45,
                memory_limit_mb: 256,
                cpu_millicores: 500,
                allow_network: false,
            },
        }
    }

    #[test]
    fn k8s_job_manifest_enforces_hardened_sandbox_and_limits() {
        let req = sample_request();
        let cfg = KubernetesRunnerConfig::default();
        let job = build_kubernetes_job_manifest(&req, &cfg).expect("manifest builds");

        assert_eq!(job["apiVersion"], "batch/v1");
        assert_eq!(job["kind"], "Job");
        assert_eq!(job["metadata"]["name"], "skit-petri-run-2026-alpha");
        assert_eq!(job["metadata"]["namespace"], "skithus-runners");
        assert_eq!(job["spec"]["backoffLimit"], 0);
        assert_eq!(job["spec"]["activeDeadlineSeconds"], 45);
        assert_eq!(job["spec"]["ttlSecondsAfterFinished"], 300);

        let pod_spec = &job["spec"]["template"]["spec"];
        assert_eq!(pod_spec["automountServiceAccountToken"], false);
        assert_eq!(pod_spec["securityContext"]["runAsNonRoot"], true);
        assert_eq!(
            pod_spec["securityContext"]["seccompProfile"]["type"],
            "RuntimeDefault"
        );

        let container = &pod_spec["containers"][0];
        assert_eq!(
            container["securityContext"]["allowPrivilegeEscalation"],
            false
        );
        assert_eq!(container["securityContext"]["readOnlyRootFilesystem"], true);
        assert_eq!(
            container["securityContext"]["capabilities"]["drop"],
            json!(["ALL"])
        );
        assert_eq!(container["resources"]["limits"]["cpu"], "500m");
        assert_eq!(container["resources"]["limits"]["memory"], "256Mi");
        assert_eq!(
            job["spec"]["template"]["metadata"]["labels"]["skithus.io/network-policy"],
            "deny-egress"
        );
    }

    #[test]
    fn k8s_job_manifest_rejects_empty_command() {
        let mut req = sample_request();
        req.command.clear();
        let err = build_kubernetes_job_manifest(&req, &KubernetesRunnerConfig::default())
            .expect_err("empty command must fail");
        assert!(err.to_string().contains("cannot be empty"));
    }

    #[test]
    fn deny_egress_network_policy_matches_runner_label() {
        let policy = build_kubernetes_deny_egress_policy("skithus-runners");
        assert_eq!(policy["kind"], "NetworkPolicy");
        assert_eq!(policy["metadata"]["namespace"], "skithus-runners");
        assert_eq!(
            policy["spec"]["podSelector"]["matchLabels"]["skithus.io/network-policy"],
            "deny-egress"
        );
        assert_eq!(policy["spec"]["policyTypes"], json!(["Ingress", "Egress"]));
    }
}
