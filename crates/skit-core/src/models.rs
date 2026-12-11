use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserRole {
    Admin,
    Member,
}

impl UserRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthProviderKind {
    Local,
    GoogleOidc,
}

impl AuthProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::GoogleOidc => "google_oidc",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub role: UserRole,
    pub auth_provider: AuthProviderKind,
    pub external_subject: Option<String>,
    pub created_at: String,
    pub disabled_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoVisibility {
    Private,
    Tailnet,
}

impl RepoVisibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Tailnet => "tailnet",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    pub id: i64,
    pub owner_id: i64,
    pub name: String,
    pub description: String,
    pub default_branch: String,
    pub visibility: RepoVisibility,
    pub license_spdx: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentStatus {
    Active,
    Welded,
    Flushed,
}

impl ExperimentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Welded => "welded",
            Self::Flushed => "flushed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Experiment {
    pub id: i64,
    pub repo_id: i64,
    pub slug: String,
    pub title: String,
    pub author_id: i64,
    pub base_ref: String,
    pub petri_ref: String,
    pub status: ExperimentStatus,
    pub harness_cmd: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentRun {
    pub id: i64,
    pub experiment_id: i64,
    pub commit_oid: String,
    pub runner_kind: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub stdout_excerpt: String,
    pub stderr_excerpt: String,
    pub duration_ms: Option<i64>,
    pub memory_limit_mb: i64,
    pub timeout_secs: i64,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NudgeStatus {
    Open,
    Welded,
    Closed,
    Flushed,
}

impl NudgeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Welded => "welded",
            Self::Closed => "closed",
            Self::Flushed => "flushed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nudge {
    pub id: i64,
    pub repo_id: i64,
    pub number: i64,
    pub title: String,
    pub body_md: String,
    pub author_id: i64,
    pub source_ref: String,
    pub target_branch: String,
    pub status: NudgeStatus,
    pub welded_commit_oid: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditStatus {
    Pass,
    Warn,
    Fail,
}

impl AuditStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseAudit {
    pub id: i64,
    pub repo_id: i64,
    pub commit_oid: String,
    pub declared_spdx: Option<String>,
    pub status: AuditStatus,
    pub findings_json: String,
    pub checked_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobRecord {
    pub sha256: String,
    pub repo_id: i64,
    pub logical_path: String,
    pub size_bytes: i64,
    pub media_type: String,
    pub remote_target: Option<String>,
    pub uploaded_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRecord {
    pub id: String,
    pub target_name: String,
    pub snapshot_path: String,
    pub db_sha256: String,
    pub bundle_count: i64,
    pub status: String,
    pub created_at: String,
    pub synced_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserBackupConfig {
    pub user_id: i64,
    pub provider: String,
    pub drive_folder_name: String,
    pub remote_target: Option<String>,
    pub auto_backup_enabled: bool,
    pub last_backup_at: Option<String>,
    pub updated_at: String,
}
