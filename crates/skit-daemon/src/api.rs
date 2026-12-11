use std::path::PathBuf;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skit_core::models::{AuthProviderKind, RepoVisibility, UserRole};
use skit_core::traits::backup::BackupTarget;
use skit_core::traits::harness::{HarnessLimits, HarnessRequest};
use skit_core::{
    BareRepo, DEFAULT_LICENSE_SPDX, FlushDecision, FlushRequest, FlushTarget, LocalDirBackupTarget,
    RcloneBackupTarget, RepoStack, RsyncBackupTarget, ScaffoldOptions, audit_bare_repo,
    create_atomic_snapshot, derive_repo_name_from_url, derive_username_from_email,
    evaluate_flush_guard, generate_secret, hash_password, hash_secret, nudge_ref_name,
    petri_ref_name, render_repo_scaffold, run_plunger, validate_import_url, validate_slug,
};
use tempfile::TempDir;

use crate::state::{ApiError, AppState};

pub async fn healthz() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "service": "skitd",
        "vibe": "septiktank operational"
    }))
}

#[derive(Debug, Deserialize)]
pub struct BootstrapRequest {
    pub username: String,
    pub display_name: Option<String>,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct AuthTokenResponse {
    pub user: skit_core::models::User,
    pub token: String,
}

pub async fn bootstrap_admin(
    State(state): State<AppState>,
    Json(req): Json<BootstrapRequest>,
) -> Result<(StatusCode, Json<AuthTokenResponse>), ApiError> {
    validate_slug(&req.username)?;
    let pw_hash = hash_password(&req.password)?;
    let raw_token = generate_secret("skit");
    let token_hash = hash_secret(&raw_token);
    let display = req.display_name.unwrap_or_else(|| req.username.clone());

    let user = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        if store.count_users()? > 0 {
            return Err(ApiError::conflict(
                "instance is already bootstrapped; use an invite code to register",
            ));
        }
        let user = store.create_user(
            &req.username,
            &display,
            UserRole::Admin,
            AuthProviderKind::Local,
            Some(&pw_hash),
        )?;
        store.create_api_token(user.id, "bootstrap-admin", &token_hash, "read,write,admin")?;
        user
    };

    Ok((
        StatusCode::CREATED,
        Json(AuthTokenResponse {
            user,
            token: raw_token,
        }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct CreateInviteRequest {
    pub max_uses: Option<i64>,
}

pub async fn create_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateInviteRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    if subject.role != UserRole::Admin {
        return Err(ApiError::forbidden("only admins can mint invite codes"));
    }
    let max_uses = req.max_uses.unwrap_or(1);
    if max_uses <= 0 {
        return Err(ApiError::bad_request("max_uses must be positive"));
    }
    let raw_code = generate_secret("inv");
    let code_hash = hash_secret(&raw_code);
    let invite_id = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.create_invite(&code_hash, subject.user_id, max_uses, None)?
    };

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "invite_id": invite_id,
            "invite_code": raw_code,
            "max_uses": max_uses
        })),
    ))
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub invite_code: String,
    pub username: String,
    pub display_name: Option<String>,
    pub password: String,
}

pub async fn register_with_invite(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<AuthTokenResponse>), ApiError> {
    validate_slug(&req.username)?;
    let pw_hash = hash_password(&req.password)?;
    let code_hash = hash_secret(&req.invite_code);
    let raw_token = generate_secret("skit");
    let token_hash = hash_secret(&raw_token);
    let display = req.display_name.unwrap_or_else(|| req.username.clone());

    let user = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.redeem_invite(&code_hash)?;
        let user = store.create_user(
            &req.username,
            &display,
            UserRole::Member,
            AuthProviderKind::Local,
            Some(&pw_hash),
        )?;
        store.create_api_token(user.id, "default", &token_hash, "read,write")?;
        user
    };

    Ok((
        StatusCode::CREATED,
        Json(AuthTokenResponse {
            user,
            token: raw_token,
        }),
    ))
}

pub async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    Ok(Json(json!({ "subject": subject })))
}

#[derive(Debug, Deserialize)]
pub struct CreateRepoRequest {
    pub name: String,
    pub description: Option<String>,
    pub default_branch: Option<String>,
    pub visibility: Option<RepoVisibility>,
    pub license_spdx: Option<String>,
    pub stack: Option<RepoStack>,
    pub include_pixi: Option<bool>,
    pub seed_scaffold: Option<bool>,
}

pub async fn create_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateRepoRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    validate_slug(&req.name)?;
    let default_branch = req.default_branch.unwrap_or_else(|| "main".to_string());
    validate_slug(&default_branch)?;
    let description = req
        .description
        .unwrap_or_else(|| "Created on SkitHus".to_string());
    let visibility = req.visibility.unwrap_or(RepoVisibility::Tailnet);
    let license_spdx = req
        .license_spdx
        .unwrap_or_else(|| DEFAULT_LICENSE_SPDX.to_string());
    let stack = req.stack.unwrap_or(RepoStack::Python);
    let seed_scaffold = req.seed_scaffold.unwrap_or(true);

    let bare_path = state.bare_repo_path(&subject.username, &req.name);
    let bare = BareRepo::init(&bare_path, &default_branch)?;

    let mut initial_commit_oid = None;
    let mut scaffold_files_count = 0_usize;
    if seed_scaffold {
        let mut opts = ScaffoldOptions::new(&subject.username, &req.name, stack);
        opts.description.clone_from(&description);
        opts.default_branch.clone_from(&default_branch);
        opts.include_pixi = req.include_pixi;
        opts.license_spdx.clone_from(&license_spdx);

        let files = render_repo_scaffold(&opts)?;
        scaffold_files_count = files.len();
        let email = format!("{}@skithus.local", subject.username);
        let oid = bare.seed_initial_commit(&default_branch, &subject.username, &email, &files)?;
        initial_commit_oid = Some(oid);
    }

    let repo = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.create_repository(
            subject.user_id,
            &req.name,
            &description,
            &default_branch,
            visibility,
            Some(&license_spdx),
        )?
    };

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "owner": subject.username,
            "repository": repo,
            "stack": stack,
            "scaffold_files_count": scaffold_files_count,
            "initial_commit_oid": initial_commit_oid,
            "clone_path": format!("/{}/{}.git", subject.username, req.name)
        })),
    ))
}

#[derive(Debug, Deserialize)]
pub struct ImportRepoRequest {
    pub source_url: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<RepoVisibility>,
    pub source_token: Option<String>,
}

pub async fn import_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ImportRepoRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    validate_import_url(&req.source_url)?;

    let repo_name = match req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            validate_slug(custom)?;
            custom.to_string()
        }
        None => derive_repo_name_from_url(&req.source_url)?,
    };

    let bare_path = state.bare_repo_path(&subject.username, &repo_name);
    if bare_path.exists() {
        return Err(ApiError::conflict(format!(
            "repository '{}/{repo_name}' already exists",
            subject.username
        )));
    }

    let src_url = req.source_url.clone();
    let src_tok = req.source_token.clone();
    let bare_path_bg = bare_path.clone();
    let (bare, default_branch) = tokio::task::spawn_blocking(move || {
        BareRepo::import_from_url(&bare_path_bg, &src_url, src_tok.as_deref())
    })
    .await
    .map_err(|e| ApiError::internal(format!("import worker panicked: {e}")))??;

    let refs_count = bare.list_refs(None)?.len();
    let default_ref = format!("refs/heads/{default_branch}");
    let detected_spdx = bare
        .resolve_ref(&default_ref)?
        .and_then(|_| audit_bare_repo(&bare, &default_ref, None).ok())
        .and_then(|r| r.detected_license_spdx);

    let description = req
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || format!("Imported from {}", req.source_url),
            str::to_string,
        );
    let visibility = req.visibility.unwrap_or(RepoVisibility::Tailnet);

    let repo = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.create_repository(
            subject.user_id,
            &repo_name,
            &description,
            &default_branch,
            visibility,
            detected_spdx.as_deref(),
        )?
    };

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "owner": subject.username,
            "repository": repo,
            "imported_from": req.source_url,
            "default_branch": default_branch,
            "refs_count": refs_count,
            "clone_path": format!("/{}/{repo_name}.git", subject.username)
        })),
    ))
}

pub async fn list_repos(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let repos = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.list_repositories_with_owners()?
    };
    let items: Vec<Value> = repos
        .into_iter()
        .map(|(owner, repo)| {
            json!({
                "owner": owner,
                "repository": repo,
                "clone_path": format!("/{owner}/{}.git", repo.name)
            })
        })
        .collect();
    Ok(Json(json!({ "repositories": items })))
}

pub async fn get_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let (repo, experiments, nudges) = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        let experiments = store.list_experiments(repo.id)?;
        let nudges = store.list_nudges(repo.id)?;
        (repo, experiments, nudges)
    };

    let bare = BareRepo::open(&state.bare_repo_path(&owner, &name))?;
    let default_ref = format!("refs/heads/{}", repo.default_branch);
    let files = bare.list_tree(&default_ref)?;
    let refs = bare.list_refs(None)?;

    Ok(Json(json!({
        "owner": owner,
        "repository": repo,
        "files": files,
        "refs": refs,
        "petri": experiments,
        "nudges": nudges
    })))
}

#[derive(Debug, Deserialize)]
pub struct DeleteRepoQuery {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub force: bool,
}

pub async fn delete_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Query(query): Query<DeleteRepoQuery>,
) -> Result<Json<Value>, ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    let decision = evaluate_flush_guard(&FlushRequest {
        target: Some(FlushTarget::Repo {
            owner: owner.clone(),
            name: name.clone(),
        }),
        dry_run: query.dry_run,
        force: query.force,
    })?;

    let repo = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?
    };

    if subject.user_id != repo.owner_id && subject.role != UserRole::Admin {
        return Err(ApiError::forbidden(
            "only the repository owner or an admin can flush a repository",
        ));
    }

    match decision {
        FlushDecision::DryRunPreview { target_description } => Ok(Json(json!({
            "mode": "dry_run",
            "would_flush": target_description,
            "modified": false
        }))),
        FlushDecision::Proceed { target_description } => {
            {
                let store = state
                    .store
                    .lock()
                    .map_err(|_| ApiError::internal("store lock poisoned"))?;
                store.delete_repository(repo.id)?;
            }
            let bare_path = state.bare_repo_path(&owner, &name);
            if bare_path.exists() {
                std::fs::remove_dir_all(&bare_path).map_err(|e| {
                    ApiError::internal(format!(
                        "removed DB record, but failed removing bare repo {}: {e}",
                        bare_path.display()
                    ))
                })?;
            }
            Ok(Json(json!({
                "mode": "flushed",
                "flushed": target_description,
                "modified": true
            })))
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreatePetriRequest {
    pub slug: String,
    pub title: String,
    pub base_ref: Option<String>,
    pub harness_cmd: Option<String>,
}

pub async fn create_petri(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Json(req): Json<CreatePetriRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    let petri_ref = petri_ref_name(&req.slug)?;

    let (repo_id, base_ref, exp) = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        let base = req
            .base_ref
            .unwrap_or_else(|| format!("refs/heads/{}", repo.default_branch));
        let exp = store.create_experiment(
            repo.id,
            &req.slug,
            &req.title,
            subject.user_id,
            &base,
            req.harness_cmd.as_deref(),
        )?;
        (repo.id, base, exp)
    };

    // If base_ref already points to a commit, initialize refs/petri/<slug> at that commit too.
    let bare = BareRepo::open(&state.bare_repo_path(&owner, &name))?;
    if let Some(oid) = bare.resolve_ref(&base_ref)?
        && bare.resolve_ref(&petri_ref)?.is_none()
    {
        bare.update_ref(&petri_ref, &oid)?;
    }

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "repo_id": repo_id,
            "petri": exp
        })),
    ))
}

pub async fn list_petri(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let experiments = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        store.list_experiments(repo.id)?
    };
    Ok(Json(json!({ "petri": experiments })))
}

#[derive(Debug, Deserialize)]
pub struct CreateNudgeRequest {
    pub title: String,
    pub body_md: Option<String>,
    pub target_branch: Option<String>,
}

pub async fn create_nudge(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Json(req): Json<CreateNudgeRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    let nudge = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        let target = req.target_branch.unwrap_or(repo.default_branch);
        store.create_nudge(
            repo.id,
            &req.title,
            req.body_md.as_deref().unwrap_or(""),
            subject.user_id,
            &target,
        )?
    };
    Ok((StatusCode::CREATED, Json(json!({ "nudge": nudge }))))
}

pub async fn list_nudges(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let nudges = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        store.list_nudges(repo.id)?
    };
    Ok(Json(json!({ "nudges": nudges })))
}

pub async fn weld_nudge(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name, number)): Path<(String, String, i64)>,
) -> Result<Json<Value>, ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    let (repo_id, nudge) = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        let nudge = store
            .get_nudge_by_number(repo.id, number)?
            .ok_or_else(|| ApiError::not_found(format!("nudge #{number} not found")))?;
        (repo.id, nudge)
    };

    let bare = BareRepo::open(&state.bare_repo_path(&owner, &name))?;
    let email = format!("{}@skithus.local", subject.username);
    let msg = format!("weld nudge #{}: {}", nudge.number, nudge.title);
    let welded_oid = bare.weld_ref(
        &nudge.source_ref,
        &nudge.target_branch,
        &subject.username,
        &email,
        &msg,
    )?;

    {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.mark_nudge_welded(repo_id, number, &welded_oid)?;
    }

    Ok(Json(json!({
        "status": "welded",
        "nudge_number": number,
        "target_branch": nudge.target_branch,
        "welded_commit_oid": welded_oid
    })))
}

#[derive(Debug, Deserialize)]
pub struct ApiFlushRequest {
    pub petri: Option<String>,
    pub nudge: Option<i64>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub force: bool,
}

pub async fn flush_target(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Json(req): Json<ApiFlushRequest>,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;

    if req.petri.is_some() && req.nudge.is_some() {
        return Err(ApiError::bad_request(
            "specify either 'petri' or 'nudge', not both",
        ));
    }

    let target = if let Some(slug) = req.petri {
        Some(FlushTarget::Petri { slug })
    } else {
        req.nudge.map(|number| FlushTarget::Nudge { number })
    };

    let decision = evaluate_flush_guard(&FlushRequest {
        target: target.clone(),
        dry_run: req.dry_run,
        force: req.force,
    })?;

    match decision {
        FlushDecision::DryRunPreview { target_description } => Ok(Json(json!({
            "mode": "dry_run",
            "would_flush": target_description,
            "modified": false
        }))),
        FlushDecision::Proceed { target_description } => {
            let repo_id = {
                let store = state
                    .store
                    .lock()
                    .map_err(|_| ApiError::internal("store lock poisoned"))?;
                let repo = store
                    .get_repository_by_owner_and_name(&owner, &name)?
                    .ok_or_else(|| {
                        ApiError::not_found(format!("repo '{owner}/{name}' not found"))
                    })?;
                repo.id
            };

            let bare = BareRepo::open(&state.bare_repo_path(&owner, &name))?;
            match target {
                Some(FlushTarget::Petri { slug }) => {
                    let reference = petri_ref_name(&slug)?;
                    if bare.resolve_ref(&reference)?.is_some() {
                        bare.delete_ref(&reference)?;
                    }
                    let store = state
                        .store
                        .lock()
                        .map_err(|_| ApiError::internal("store lock poisoned"))?;
                    store.mark_experiment_flushed(repo_id, &slug)?;
                }
                Some(FlushTarget::Nudge { number }) => {
                    let reference = nudge_ref_name(number)?;
                    if bare.resolve_ref(&reference)?.is_some() {
                        bare.delete_ref(&reference)?;
                    }
                    let store = state
                        .store
                        .lock()
                        .map_err(|_| ApiError::internal("store lock poisoned"))?;
                    store.mark_nudge_flushed(repo_id, number)?;
                }
                _ => {}
            }

            Ok(Json(json!({
                "mode": "flushed",
                "flushed": target_description,
                "modified": true
            })))
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct RunPetriRequest {
    pub command: Option<Vec<String>>,
    pub timeout_secs: Option<u64>,
    pub memory_limit_mb: Option<u64>,
    pub cpu_millicores: Option<u32>,
    #[serde(default)]
    pub allow_network: bool,
}

pub async fn run_petri_harness(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name, slug)): Path<(String, String, String)>,
    Json(req): Json<RunPetriRequest>,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let _permit = state.harness_semaphore.try_acquire().map_err(|_| {
        ApiError::too_many_requests(
            "harness concurrency limit reached; wait for an active petri run to finish",
        )
    })?;
    let (exp, _repo) = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        let exp = store
            .get_experiment_by_slug(repo.id, &slug)?
            .ok_or_else(|| ApiError::not_found(format!("petri '{slug}' not found")))?;
        (exp, repo)
    };

    let command = if let Some(cmd) = req.command {
        cmd
    } else if let Some(cmd_str) = &exp.harness_cmd {
        vec!["/bin/sh".to_string(), "-c".to_string(), cmd_str.clone()]
    } else {
        return Err(ApiError::bad_request(
            "no harness command supplied in request or petri definition",
        ));
    };

    let bare = BareRepo::open(&state.bare_repo_path(&owner, &name))?;
    let checkout_tmp = TempDir::new().map_err(|e| ApiError::internal(e.to_string()))?;
    let commit_oid = bare.checkout_ref_to_dir(&exp.petri_ref, checkout_tmp.path())?;

    let timeout_secs = req
        .timeout_secs
        .unwrap_or(state.config.default_timeout_secs);
    let memory_limit_mb = req
        .memory_limit_mb
        .unwrap_or(state.config.default_memory_limit_mb);
    let cpu_millicores = req
        .cpu_millicores
        .unwrap_or(state.config.default_cpu_millicores);
    let runner_kind = state.runner.kind();

    let run_id = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.create_experiment_run(
            exp.id,
            &commit_oid,
            runner_kind.as_str(),
            i64::try_from(memory_limit_mb).unwrap_or(512),
            i64::try_from(timeout_secs).unwrap_or(120),
        )?
    };

    let harness_req = HarnessRequest {
        run_id: format!("exp-{}-run-{run_id}", exp.slug),
        repo_name: format!("{owner}-{name}"),
        commit_oid: commit_oid.clone(),
        workspace_dir: checkout_tmp.path().to_path_buf(),
        command,
        env: vec![],
        limits: HarnessLimits {
            timeout_secs,
            memory_limit_mb,
            cpu_millicores,
            allow_network: req.allow_network,
        },
    };

    let result = state.runner.execute(&harness_req).await?;
    let status = if result.timed_out {
        "timed_out"
    } else if result.exit_code == 0 {
        "passed"
    } else {
        "failed"
    };

    {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.finish_experiment_run(
            run_id,
            status,
            Some(result.exit_code),
            &result.stdout_excerpt,
            &result.stderr_excerpt,
            i64::try_from(result.duration_ms).unwrap_or(i64::MAX),
        )?;
    }

    Ok(Json(json!({
        "run_id": run_id,
        "commit_oid": commit_oid,
        "status": status,
        "result": result
    })))
}

pub async fn list_petri_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name, slug)): Path<(String, String, String)>,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let runs = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        let exp = store
            .get_experiment_by_slug(repo.id, &slug)?
            .ok_or_else(|| ApiError::not_found(format!("petri '{slug}' not found")))?;
        store.list_experiment_runs(exp.id)?
    };
    Ok(Json(json!({ "runs": runs })))
}

pub async fn run_bajs_check(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let repo = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?
    };

    let bare = BareRepo::open(&state.bare_repo_path(&owner, &name))?;
    let default_ref = format!("refs/heads/{}", repo.default_branch);
    let commit_oid = bare
        .resolve_ref(&default_ref)?
        .unwrap_or_else(|| "empty".to_string());
    let report = audit_bare_repo(&bare, &default_ref, repo.license_spdx.as_deref())?;
    let findings_json =
        serde_json::to_string(&report.findings).unwrap_or_else(|_| "[]".to_string());

    let audit = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.record_license_audit(
            repo.id,
            &commit_oid,
            Some(&report.expected_spdx),
            report.status,
            &findings_json,
        )?
    };

    Ok(Json(json!({
        "audit": audit,
        "report": report
    })))
}

pub async fn get_deed(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let (repo, latest_audit) = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        let latest = store.latest_license_audit(repo.id)?;
        (repo, latest)
    };
    Ok(Json(json!({
        "owner": owner,
        "name": name,
        "license_spdx": repo.license_spdx.unwrap_or_else(|| DEFAULT_LICENSE_SPDX.to_string()),
        "latest_audit": latest_audit
    })))
}

#[derive(Debug, Deserialize)]
pub struct SnapshotRequest {
    /// Optional sync target kind: `local`, `rsync`, or `rclone`
    pub target_kind: Option<String>,
    /// Destination path or rclone/rsync remote URI when `target_kind` is set
    pub destination: Option<String>,
}

pub async fn create_septiktank_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<SnapshotRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    if subject.role != UserRole::Admin {
        return Err(ApiError::forbidden(
            "only admins can trigger septiktank snapshots",
        ));
    }

    let target_label = req.target_kind.as_deref().unwrap_or("local");
    let (snap_dir, manifest) = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        create_atomic_snapshot(&state.config, &store, target_label)?
    };

    let sync_report = if let (Some(kind), Some(dest)) = (req.target_kind, req.destination) {
        let target: Box<dyn BackupTarget> = match kind.as_str() {
            "local" => Box::new(LocalDirBackupTarget {
                root: PathBuf::from(dest),
            }),
            "rsync" => Box::new(RsyncBackupTarget { destination: dest }),
            "rclone" => Box::new(RcloneBackupTarget::new(dest)),
            other => {
                return Err(ApiError::bad_request(format!(
                    "unsupported backup target '{other}'; expected local, rsync, or rclone"
                )));
            }
        };
        Some(target.sync_snapshot(&snap_dir, &manifest).await?)
    } else {
        None
    };

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "snapshot_dir": snap_dir,
            "manifest": manifest,
            "sync_report": sync_report
        })),
    ))
}

pub async fn list_septiktank_snapshots(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _subject = state.authenticate_headers(&headers).await?;
    let snapshots = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.list_snapshots()?
    };
    Ok(Json(json!({ "snapshots": snapshots })))
}

#[derive(Debug, Deserialize)]
pub struct PlungerRequest {
    #[serde(default)]
    pub unclog: bool,
}

pub async fn run_plunger_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PlungerRequest>,
) -> Result<Json<Value>, ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    if subject.role != UserRole::Admin {
        return Err(ApiError::forbidden("only admins can wield the plunger"));
    }
    let report = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        run_plunger(&state.config, &store, req.unclog)?
    };
    Ok(Json(json!({ "plunger": report })))
}

pub async fn google_oidc_login(State(state): State<AppState>) -> Result<Response, ApiError> {
    let Some(oidc) = &state.oidc else {
        return Err(ApiError::bad_request(
            "Google OIDC is not configured yet (set SKITHUS_GOOGLE_OIDC_CLIENT_ID and SECRET)",
        ));
    };
    let csrf_state = generate_secret("st");
    {
        let mut guard = state
            .oidc_states
            .lock()
            .map_err(|_| ApiError::internal("oidc state lock poisoned"))?;
        guard.insert(csrf_state.clone());
    }
    let url = oidc.authorize_url(&csrf_state);
    Ok(Redirect::temporary(&url).into_response())
}

#[derive(Debug, Deserialize)]
pub struct GoogleCallbackQuery {
    pub code: String,
    pub state: String,
}

pub async fn google_oidc_callback(
    State(state): State<AppState>,
    Query(query): Query<GoogleCallbackQuery>,
) -> Result<Response, ApiError> {
    let Some(oidc) = &state.oidc else {
        return Err(ApiError::bad_request("Google OIDC is not configured"));
    };

    let valid_state = {
        let mut guard = state
            .oidc_states
            .lock()
            .map_err(|_| ApiError::internal("oidc state lock poisoned"))?;
        guard.remove(&query.state)
    };
    if !valid_state {
        return Err(ApiError::unauthorized(
            "invalid or expired OIDC state token",
        ));
    }

    let profile = oidc.exchange_code(&query.code).await?;
    let preferred_username = derive_username_from_email(&profile.email);
    let raw_token = generate_secret("skit");
    let token_hash = hash_secret(&raw_token);

    let (user, backup_cfg) = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let role = if store.count_users()? == 0 {
            UserRole::Admin
        } else {
            UserRole::Member
        };
        let user = store.upsert_oidc_user(
            &profile.subject,
            &preferred_username,
            &profile.display_name,
            role,
        )?;
        store.create_api_token(user.id, "google-oidc", &token_hash, "read,write")?;
        let backup = store.upsert_user_backup_config(
            user.id,
            "google_drive",
            "SkitHus-Backups",
            None,
            profile.drive_backup_granted,
        )?;
        (user, backup)
    };

    let public_base = state
        .config
        .public_url
        .as_deref()
        .unwrap_or("https://skithus.hejai.se");
    let drive_status = if backup_cfg.auto_backup_enabled {
        format!(
            "Enabled — atomic snapshots sync to your Google Drive folder <code>{}</code>",
            backup_cfg.drive_folder_name
        )
    } else {
        "Not granted yet (you can enable Drive backup anytime in /api/v1/me/drive-backup)"
            .to_string()
    };

    let html = Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"/><link rel=\"icon\" type=\"image/png\" href=\"/assets/logo.png\"/><title>Welcome — SkitHus</title>\
         <style>body{{font-family:ui-sans-serif,system-ui,sans-serif;max-width:48rem;margin:2rem auto;padding:0 1rem;line-height:1.55;color:#111}}\
         code,pre{{font-family:ui-monospace,monospace;background:#f4f4f5;padding:.15rem .35rem}}pre{{padding:.8rem;overflow-x:auto}}\
         .btn{{display:inline-block;padding:.5rem 1rem;background:#111;color:#fff;text-decoration:none}}</style></head><body>\
         <p><img src=\"/assets/logo.png\" alt=\"SkitHus logo\" style=\"width:72px;height:72px;border-radius:8px\"/></p>\
         <h1>Welcome, {}!</h1>\
         <p>Signed in via Google as <code>{}</code> (username: <strong>{}</strong>).</p>\
         <p><strong>Google Drive backup:</strong> {drive_status}</p>\
         <h2>Your Personal Token (for git &amp; CLI — copy once)</h2>\
         <pre>{raw_token}</pre>\
         <h2>Kick Off Your First Repo</h2>\
         <pre>skit init my-first-repo --server {public_base} --token {raw_token}</pre>\
         <p><a class=\"btn\" href=\"/ui/new\">+ Plant your first repo in the browser</a> &nbsp; <a href=\"/\">Go to dashboard</a></p>\
         </body></html>",
        user.display_name, profile.email, user.username
    ));

    let secure_attr = if public_base.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let cookie_val = format!(
        "skithus_session={raw_token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000{secure_attr}"
    );
    let mut resp = html.into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie_val) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    Ok(resp)
}

pub async fn get_my_drive_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    let cfg = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.get_user_backup_config(subject.user_id)?
    };
    Ok(Json(json!({ "backup_config": cfg })))
}

#[derive(Debug, Deserialize)]
pub struct UpdateDriveBackupRequest {
    pub provider: Option<String>,
    pub drive_folder_name: Option<String>,
    pub remote_target: Option<String>,
    pub auto_backup_enabled: bool,
}

pub async fn update_my_drive_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateDriveBackupRequest>,
) -> Result<Json<Value>, ApiError> {
    let subject = state.authenticate_headers(&headers).await?;
    let provider = req.provider.as_deref().unwrap_or("google_drive");
    if !matches!(provider, "google_drive" | "rclone" | "rsync") {
        return Err(ApiError::bad_request(
            "provider must be google_drive, rclone, or rsync",
        ));
    }
    let folder = req
        .drive_folder_name
        .as_deref()
        .unwrap_or("SkitHus-Backups");
    let cfg = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.upsert_user_backup_config(
            subject.user_id,
            provider,
            folder,
            req.remote_target.as_deref(),
            req.auto_backup_enabled,
        )?
    };
    Ok(Json(json!({ "backup_config": cfg })))
}
