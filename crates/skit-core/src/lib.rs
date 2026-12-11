pub mod auth;
pub mod backup;
pub mod config;
pub mod db;
pub mod error;
pub mod git;
pub mod license;
pub mod models;
pub mod oidc;
pub mod plunger;
pub mod runner;
pub mod safety;
pub mod scaffold;
pub mod traits;

pub use auth::{LocalAuthProvider, generate_secret, hash_password, hash_secret, verify_password};
pub use backup::{
    LocalBlobStore, LocalDirBackupTarget, RcloneBackupTarget, RestoreReport, RsyncBackupTarget,
    create_atomic_snapshot, restore_atomic_snapshot,
};
pub use config::{
    DEFAULT_BIND_ADDR, DEFAULT_LICENSE_SPDX, GoogleOidcSettings, KubernetesRunnerConfig,
    RunnerKind, SkitConfig,
};
pub use db::Store;
pub use error::{Result, SkitError};
pub use git::{
    BareRepo, branch_ref_name, derive_repo_name_from_url, init_local_repo_with_files,
    nudge_ref_name, petri_ref_name, validate_import_url, validate_slug,
};
pub use license::{
    FindingSeverity, LicenseAuditReport, LicenseFinding, audit_bare_repo, audit_local_dir,
};
pub use oidc::{GoogleOidcClient, GoogleUserProfile, derive_username_from_email};
pub use plunger::{PlungerReport, run_plunger};
pub use runner::{BwrapRunner, KubernetesJobRunner, SystemdSandboxRunner};
pub use safety::{FlushDecision, FlushRequest, FlushTarget, evaluate_flush_guard};
pub use scaffold::{RepoStack, ScaffoldOptions, render_repo_scaffold};
