use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::models::{AuthProviderKind, UserRole};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSubject {
    pub user_id: i64,
    pub username: String,
    pub role: UserRole,
    pub provider: AuthProviderKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthRequest {
    BearerToken { token: String },
    BasicPassword { username: String, password: String },
    SshPublicKey { fingerprint: String },
    OidcCallback { code: String, state: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthOutcome {
    Authenticated(AuthSubject),
    Denied { reason: String },
}

/// Optional configuration for future Google OIDC login integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleOidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub allowed_emails: Vec<String>,
}

/// Pluggable authentication boundary: local/invite + tokens/SSH keys today,
/// optional Google OIDC provider tomorrow.
#[async_trait]
pub trait AuthProvider: Send + Sync {
    fn kind(&self) -> AuthProviderKind;

    async fn authenticate(&self, req: &AuthRequest) -> Result<AuthOutcome>;

    /// Return an OIDC authorization redirect URL for interactive login providers.
    fn oidc_authorize_url(&self, _state: &str) -> Result<Option<String>> {
        Ok(None)
    }
}
