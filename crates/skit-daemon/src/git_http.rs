use std::process::Stdio;

use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use skit_core::validate_slug;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::state::{ApiError, AppState};

const MAX_GIT_BODY_BYTES: usize = 64 * 1024 * 1024;

/// Serve standard Git Smart HTTP (`git clone`, `git push`, `git pull`) via `git-http-backend`.
pub async fn handle_git_http(
    State(state): State<AppState>,
    Path((owner, repo_git, git_subpath)): Path<(String, String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    let subject = state.authenticate_headers(req.headers()).await?;

    let Some(repo_name) = repo_git.strip_suffix(".git") else {
        return Err(ApiError::not_found("repository URL must end in .git"));
    };
    validate_slug(&owner)?;
    validate_slug(repo_name)?;

    let bare_path = state.bare_repo_path(&owner, repo_name);
    if !bare_path.join("HEAD").is_file() {
        return Err(ApiError::not_found(format!(
            "repository '{owner}/{repo_name}' not found"
        )));
    }

    let method = req.method().as_str().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body_bytes = to_bytes(req.into_body(), MAX_GIT_BODY_BYTES)
        .await
        .map_err(|e| ApiError::bad_request(format!("failed to read git request body: {e}")))?;

    let backend_bin = find_git_http_backend()?;
    let path_info = format!("/{owner}/{repo_name}.git/{git_subpath}");

    let mut child = Command::new(&backend_bin)
        .env("GIT_PROJECT_ROOT", state.config.repos_dir())
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", &path_info)
        .env("REQUEST_METHOD", &method)
        .env("QUERY_STRING", &query)
        .env("CONTENT_TYPE", &content_type)
        .env("CONTENT_LENGTH", body_bytes.len().to_string())
        .env("REMOTE_USER", &subject.username)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ApiError::internal(format!("failed to spawn git-http-backend: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(&body_bytes)
            .await
            .map_err(|e| ApiError::internal(format!("failed writing git request body: {e}")))?;
        drop(stdin);
    }

    let output = child
        .wait_with_output()
        .await
        .map_err(|e| ApiError::internal(format!("git-http-backend failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::internal(format!(
            "git-http-backend exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    parse_cgi_response(&output.stdout)
}

fn find_git_http_backend() -> Result<String, ApiError> {
    for candidate in [
        "/usr/lib/git-core/git-http-backend",
        "/usr/libexec/git-core/git-http-backend",
    ] {
        if std::path::Path::new(candidate).is_file() {
            return Ok(candidate.to_string());
        }
    }
    Err(ApiError::internal(
        "git-http-backend binary not found on host",
    ))
}

fn parse_cgi_response(raw: &[u8]) -> Result<Response, ApiError> {
    let (header_bytes, body_bytes) = if let Some(idx) = find_subslice(raw, b"\r\n\r\n") {
        (&raw[..idx], &raw[idx + 4..])
    } else if let Some(idx) = find_subslice(raw, b"\n\n") {
        (&raw[..idx], &raw[idx + 2..])
    } else {
        return Err(ApiError::internal(
            "malformed CGI output from git-http-backend",
        ));
    };

    let header_text = String::from_utf8_lossy(header_bytes);
    let mut status = StatusCode::OK;
    let mut builder = Response::builder();

    for line in header_text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some((name, val)) = line.split_once(':') {
            let name_trim = name.trim();
            let val_trim = val.trim();
            if name_trim.eq_ignore_ascii_case("Status") {
                if let Some(code_str) = val_trim.split_whitespace().next()
                    && let Ok(code) = code_str.parse::<u16>()
                    && let Ok(parsed) = StatusCode::from_u16(code)
                {
                    status = parsed;
                }
            } else if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(name_trim.as_bytes()),
                HeaderValue::from_str(val_trim),
            ) {
                builder = builder.header(hn, hv);
            }
        }
    }

    builder
        .status(status)
        .body(Body::from(body_bytes.to_vec()))
        .map_err(|e| ApiError::internal(format!("failed to build git HTTP response: {e}")))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
