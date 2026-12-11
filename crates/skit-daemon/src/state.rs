use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use serde_json::json;
use skit_core::traits::auth::{AuthOutcome, AuthProvider, AuthRequest, AuthSubject};
use skit_core::traits::harness::HarnessRunner;
use skit_core::{GoogleOidcClient, SkitConfig, SkitError, Store};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct AppState {
    pub config: SkitConfig,
    pub store: Arc<Mutex<Store>>,
    pub auth: Arc<dyn AuthProvider>,
    pub runner: Arc<dyn HarnessRunner>,
    pub harness_semaphore: Arc<Semaphore>,
    pub oidc: Option<GoogleOidcClient>,
    pub oidc_states: Arc<Mutex<HashSet<String>>>,
}

impl AppState {
    pub fn bare_repo_path(&self, owner: &str, name: &str) -> PathBuf {
        self.config
            .repos_dir()
            .join(owner)
            .join(format!("{name}.git"))
    }

    pub async fn authenticate_headers(&self, headers: &HeaderMap) -> Result<AuthSubject, ApiError> {
        let req = if let Some(raw) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(token) = raw.strip_prefix("Bearer ") {
                AuthRequest::BearerToken {
                    token: token.trim().to_string(),
                }
            } else if let Some(encoded) = raw.strip_prefix("Basic ") {
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(encoded.trim())
                    .map_err(|_| ApiError::unauthorized("invalid Basic auth encoding"))?;
                let pair = String::from_utf8(decoded)
                    .map_err(|_| ApiError::unauthorized("invalid UTF-8 in Basic auth"))?;
                let (username, password) = pair
                    .split_once(':')
                    .ok_or_else(|| ApiError::unauthorized("malformed Basic auth credentials"))?;
                AuthRequest::BasicPassword {
                    username: username.to_string(),
                    password: password.to_string(),
                }
            } else {
                return Err(ApiError::unauthorized(
                    "unsupported Authorization scheme; use Bearer or Basic",
                ));
            }
        } else if let Some(cookie_token) = extract_session_cookie(headers) {
            AuthRequest::BearerToken {
                token: cookie_token,
            }
        } else {
            return Err(ApiError::unauthorized("missing Authorization header"));
        };

        match self.auth.authenticate(&req).await? {
            AuthOutcome::Authenticated(subject) => Ok(subject),
            AuthOutcome::Denied { reason } => Err(ApiError::unauthorized(reason)),
        }
    }
}

fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        if let Some((k, v)) = part.trim().split_once('=')
            && k.trim() == "skithus_session"
        {
            let tok = v.trim();
            if !tok.is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    None
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub basic_challenge: bool,
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
            basic_challenge: false,
        }
    }

    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: msg.into(),
            basic_challenge: true,
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: msg.into(),
            basic_challenge: false,
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
            basic_challenge: false,
        }
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
            basic_challenge: false,
        }
    }

    pub fn too_many_requests(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: msg.into(),
            basic_challenge: false,
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
            basic_challenge: false,
        }
    }
}

impl From<SkitError> for ApiError {
    fn from(err: SkitError) -> Self {
        match err {
            SkitError::InvalidIdentifier { .. }
            | SkitError::InvalidRef { .. }
            | SkitError::UnsafeFlush(_)
            | SkitError::Config(_) => Self::bad_request(err.to_string()),
            SkitError::Auth(_) => Self::unauthorized(err.to_string()),
            SkitError::NotFound(_) => Self::not_found(err.to_string()),
            SkitError::Database(ref db_err)
                if db_err.to_string().contains("UNIQUE constraint failed") =>
            {
                Self::conflict(err.to_string())
            }
            _ => Self::internal(err.to_string()),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut resp = (self.status, Json(json!({ "error": self.message }))).into_response();
        if self.basic_challenge {
            resp.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Basic realm=\"SkitHus\""),
            );
        }
        resp
    }
}
