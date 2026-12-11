pub mod api;
pub mod git_http;
pub mod state;
pub mod ui;

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::routing::{any, get, post};
use skit_core::traits::harness::HarnessRunner;
use skit_core::{
    BwrapRunner, GoogleOidcClient, KubernetesJobRunner, LocalAuthProvider, Result, RunnerKind,
    SkitConfig, Store, SystemdSandboxRunner,
};
use tokio::net::TcpListener;

use crate::state::AppState;

/// Validate configuration and initialize the SQLite store and runtime directories.
pub fn bootstrap(config: &SkitConfig) -> Result<Store> {
    config.validate()?;
    std::fs::create_dir_all(config.repos_dir())?;
    std::fs::create_dir_all(config.snapshots_dir())?;
    std::fs::create_dir_all(config.blobs_dir())?;
    Store::open(&config.db_path())
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(api::healthz))
        .route("/assets/logo.png", get(ui::logo_png))
        .route("/", get(ui::dashboard))
        .route("/ui/start", get(ui::getting_started))
        .route(
            "/ui/new",
            get(ui::new_repo_form).post(ui::create_repo_from_form),
        )
        .route(
            "/ui/import",
            get(ui::import_repo_form).post(ui::import_repo_from_form),
        )
        .route("/ui/{owner}/{name}", get(ui::repo_overview))
        .route("/ui/{owner}/{name}/flush", post(ui::flush_repo_from_form))
        .route("/ui/{owner}/{name}/doc/{*path}", get(ui::repo_markdown_doc))
        .route("/auth/google/login", get(api::google_oidc_login))
        .route("/auth/google/callback", get(api::google_oidc_callback))
        .route("/api/v1/bootstrap", post(api::bootstrap_admin))
        .route("/api/v1/invites", post(api::create_invite))
        .route("/api/v1/register", post(api::register_with_invite))
        .route("/api/v1/me", get(api::me))
        .route(
            "/api/v1/me/drive-backup",
            get(api::get_my_drive_backup).post(api::update_my_drive_backup),
        )
        .route("/api/v1/repos", get(api::list_repos).post(api::create_repo))
        .route("/api/v1/repos/import", post(api::import_repo))
        .route(
            "/api/v1/repos/{owner}/{name}",
            get(api::get_repo).delete(api::delete_repo),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/petri",
            get(api::list_petri).post(api::create_petri),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/petri/{slug}/run",
            post(api::run_petri_harness),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/petri/{slug}/runs",
            get(api::list_petri_runs),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/bajs-check",
            post(api::run_bajs_check),
        )
        .route("/api/v1/repos/{owner}/{name}/deed", get(api::get_deed))
        .route(
            "/api/v1/repos/{owner}/{name}/nudges",
            get(api::list_nudges).post(api::create_nudge),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/nudges/{number}/weld",
            post(api::weld_nudge),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/flush",
            post(api::flush_target),
        )
        .route(
            "/api/v1/septiktank/snapshot",
            post(api::create_septiktank_snapshot),
        )
        .route(
            "/api/v1/septiktank/snapshots",
            get(api::list_septiktank_snapshots),
        )
        .route("/api/v1/plunger", post(api::run_plunger_endpoint))
        .route(
            "/{owner}/{repo_git}/{*git_path}",
            any(git_http::handle_git_http),
        )
        .with_state(state)
}

/// Bind the TCP listener and return the bound address, listener, and router.
pub async fn bind_server(
    config: SkitConfig,
) -> Result<(SocketAddr, tokio::net::TcpListener, Router)> {
    let store = Arc::new(Mutex::new(bootstrap(&config)?));
    let auth = Arc::new(LocalAuthProvider::new(Arc::clone(&store)));
    let runner: Arc<dyn HarnessRunner> = match config.runner {
        RunnerKind::Systemd => Arc::new(SystemdSandboxRunner::new()),
        RunnerKind::Bwrap => Arc::new(BwrapRunner::new()),
        RunnerKind::Kubernetes => Arc::new(KubernetesJobRunner::new(config.kubernetes.clone())),
    };
    let oidc = config.google_oidc.clone().map(GoogleOidcClient::new);
    let max_runs = config.max_concurrent_runs.max(1);
    let state = AppState {
        config: config.clone(),
        store,
        auth,
        runner,
        harness_semaphore: Arc::new(tokio::sync::Semaphore::new(max_runs)),
        oidc,
        oidc_states: Arc::new(Mutex::new(HashSet::new())),
    };
    let listener = TcpListener::bind(config.bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let router = build_router(state);
    Ok((local_addr, listener, router))
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn bootstrap_creates_isolated_runtime_layout() {
        let dir = TempDir::new().expect("tempdir");
        let cfg = SkitConfig {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            data_dir: dir.path().to_path_buf(),
            ..SkitConfig::default()
        };
        let store = bootstrap(&cfg).expect("bootstrap");
        assert!(cfg.db_path().is_file());
        assert!(cfg.repos_dir().is_dir());
        assert!(cfg.snapshots_dir().is_dir());
        assert!(cfg.blobs_dir().is_dir());
        assert!(store.schema_version().expect("version") >= 1);
    }
}
