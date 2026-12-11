use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{Result, SkitError};

/// Safe loopback default bind address (ideal behind `tailscale serve`/`funnel`; set `SKITHUS_BIND_ADDR` for a specific tailnet IP).
pub const DEFAULT_BIND_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7470);

/// Default SPDX license identifier used by `SkitHus` repos and `deed` / `bajs-check`.
pub const DEFAULT_LICENSE_SPDX: &str = "Apache-2.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunnerKind {
    /// Zero-root local cgroup v2 sandbox via `systemd-run --user` (works on Ubuntu 24.04 GB10).
    #[default]
    Systemd,
    /// Zero-root Linux user-namespace sandbox via `bwrap` (when host userns policy permits).
    Bwrap,
    /// Ephemeral hardened Kubernetes `batch/v1` Job runner.
    Kubernetes,
}

impl RunnerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Systemd => "systemd",
            Self::Bwrap => "bwrap",
            Self::Kubernetes => "kubernetes",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KubernetesRunnerConfig {
    pub namespace: String,
    pub image: String,
    pub kubeconfig: Option<PathBuf>,
    pub ttl_seconds_after_finished: u32,
    pub work_dir_size_limit_mb: u32,
}

impl Default for KubernetesRunnerConfig {
    fn default() -> Self {
        Self {
            namespace: "skithus-runners".to_string(),
            image: "debian:bookworm-slim".to_string(),
            kubeconfig: None,
            ttl_seconds_after_finished: 300,
            work_dir_size_limit_mb: 512,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleOidcSettings {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub allowed_domains: Vec<String>,
    pub allowed_emails: Vec<String>,
    pub request_drive_backup_scope: bool,
    pub auth_endpoint: String,
    pub token_endpoint: String,
    pub userinfo_endpoint: String,
}

impl GoogleOidcSettings {
    pub fn google_defaults(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_uri: redirect_uri.into(),
            allowed_domains: vec!["hejai.se".to_string()],
            allowed_emails: Vec::new(),
            request_drive_backup_scope: true,
            auth_endpoint: "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
            token_endpoint: "https://oauth2.googleapis.com/token".to_string(),
            userinfo_endpoint: "https://openidconnect.googleapis.com/v1/userinfo".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkitConfig {
    pub bind_addr: SocketAddr,
    pub allow_public_bind: bool,
    pub public_url: Option<String>,
    pub require_auth_for_ui: bool,
    pub data_dir: PathBuf,
    pub runner: RunnerKind,
    pub kubernetes: KubernetesRunnerConfig,
    pub google_oidc: Option<GoogleOidcSettings>,
    pub default_timeout_secs: u64,
    pub default_memory_limit_mb: u64,
    pub default_cpu_millicores: u32,
    pub max_concurrent_runs: usize,
}

impl Default for SkitConfig {
    fn default() -> Self {
        Self {
            bind_addr: DEFAULT_BIND_ADDR,
            allow_public_bind: false,
            public_url: None,
            require_auth_for_ui: false,
            data_dir: default_data_dir(),
            runner: RunnerKind::Systemd,
            kubernetes: KubernetesRunnerConfig::default(),
            google_oidc: None,
            default_timeout_secs: 120,
            default_memory_limit_mb: 512,
            default_cpu_millicores: 1000,
            max_concurrent_runs: 2,
        }
    }
}

impl SkitConfig {
    /// Validate coexistence, networking, and sandbox limit invariants.
    pub fn validate(&self) -> Result<()> {
        if self.bind_addr.ip().is_unspecified() && !self.allow_public_bind {
            return Err(SkitError::Config(format!(
                "refusing to bind {} without explicit allow_public_bind=true; bind to Tailscale IP or 127.0.0.1 instead",
                self.bind_addr
            )));
        }
        if self.default_timeout_secs == 0 {
            return Err(SkitError::Config(
                "default_timeout_secs must be greater than 0".to_string(),
            ));
        }
        if self.default_memory_limit_mb < 32 {
            return Err(SkitError::Config(
                "default_memory_limit_mb must be at least 32 MiB".to_string(),
            ));
        }
        if self.default_cpu_millicores < 100 {
            return Err(SkitError::Config(
                "default_cpu_millicores must be at least 100m".to_string(),
            ));
        }
        if self.kubernetes.namespace.trim().is_empty() {
            return Err(SkitError::Config(
                "kubernetes.namespace cannot be empty".to_string(),
            ));
        }
        if self.kubernetes.image.trim().is_empty() {
            return Err(SkitError::Config(
                "kubernetes.image cannot be empty".to_string(),
            ));
        }
        Ok(())
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("skithus.db")
    }

    pub fn repos_dir(&self) -> PathBuf {
        self.data_dir.join("repos")
    }

    pub fn snapshots_dir(&self) -> PathBuf {
        self.data_dir.join("snapshots")
    }

    pub fn blobs_dir(&self) -> PathBuf {
        self.data_dir.join("blobs")
    }
}

fn default_data_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("skithus");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("skithus");
    }
    PathBuf::from("/var/lib/skithus")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid_and_tailscale_scoped() {
        let cfg = SkitConfig::default();
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.bind_addr, DEFAULT_BIND_ADDR);
        assert!(!cfg.allow_public_bind);
        assert_eq!(cfg.runner, RunnerKind::Systemd);
    }

    #[test]
    fn rejects_public_wildcard_bind_by_default() {
        let cfg = SkitConfig {
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 7470)),
            ..SkitConfig::default()
        };
        let err = cfg.validate().expect_err("0.0.0.0 should be rejected");
        assert!(err.to_string().contains("allow_public_bind"));
    }

    #[test]
    fn allows_public_bind_only_when_opted_in() {
        let cfg = SkitConfig {
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 7470)),
            allow_public_bind: true,
            ..SkitConfig::default()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn data_paths_stay_inside_configured_data_dir() {
        let cfg = SkitConfig {
            data_dir: PathBuf::from("/tmp/skithus-test-data"),
            ..SkitConfig::default()
        };
        assert_eq!(
            cfg.db_path(),
            PathBuf::from("/tmp/skithus-test-data/skithus.db")
        );
        assert_eq!(
            cfg.repos_dir(),
            PathBuf::from("/tmp/skithus-test-data/repos")
        );
        assert_eq!(
            cfg.snapshots_dir(),
            PathBuf::from("/tmp/skithus-test-data/snapshots")
        );
        assert_eq!(
            cfg.blobs_dir(),
            PathBuf::from("/tmp/skithus-test-data/blobs")
        );
    }
}
