use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use async_trait::async_trait;
use rand::RngCore;
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};

use crate::db::Store;
use crate::error::{Result, SkitError};
use crate::models::AuthProviderKind;
use crate::traits::auth::{AuthOutcome, AuthProvider, AuthRequest, AuthSubject};

/// Hash a plaintext password using Argon2id.
pub fn hash_password(password: &str) -> Result<String> {
    if password.len() < 8 {
        return Err(SkitError::Auth(
            "password must be at least 8 characters".to_string(),
        ));
    }
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| SkitError::Auth(format!("password hashing failed: {e}")))?
        .to_string();
    Ok(hash)
}

/// Verify a plaintext password against a stored Argon2 PHC string.
pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Generate a cryptographically random prefixed secret (e.g. `skit_<hex>` or `inv_<hex>`).
pub fn generate_secret(prefix: &str) -> String {
    let mut bytes = [0_u8; 24];
    OsRng.fill_bytes(&mut bytes);
    let mut out = String::with_capacity(prefix.len() + 1 + bytes.len() * 2);
    out.push_str(prefix);
    out.push('_');
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Deterministic SHA-256 hex digest for storing high-entropy tokens and invite codes safely.
pub fn hash_secret(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// SQLite-backed local/invite + API token authentication provider.
pub struct LocalAuthProvider {
    store: Arc<Mutex<Store>>,
}

impl LocalAuthProvider {
    pub fn new(store: Arc<Mutex<Store>>) -> Self {
        Self { store }
    }
}

#[async_trait]
impl AuthProvider for LocalAuthProvider {
    fn kind(&self) -> AuthProviderKind {
        AuthProviderKind::Local
    }

    async fn authenticate(&self, req: &AuthRequest) -> Result<AuthOutcome> {
        let store = self
            .store
            .lock()
            .map_err(|_| SkitError::Auth("auth store lock poisoned".to_string()))?;

        match req {
            AuthRequest::BearerToken { token } => {
                let token_hash = hash_secret(token);
                if let Some(user) = store.find_user_by_token_hash(&token_hash)? {
                    if user.disabled_at.is_some() {
                        return Ok(AuthOutcome::Denied {
                            reason: "account is disabled".to_string(),
                        });
                    }
                    return Ok(AuthOutcome::Authenticated(AuthSubject {
                        user_id: user.id,
                        username: user.username,
                        role: user.role,
                        provider: user.auth_provider,
                    }));
                }
                Ok(AuthOutcome::Denied {
                    reason: "invalid API token".to_string(),
                })
            }
            AuthRequest::BasicPassword { username, password } => {
                // Allow Git Basic Auth with either an API token or the user's password.
                let token_hash = hash_secret(password);
                if let Some(user) = store.find_user_by_token_hash(&token_hash)?
                    && user.username == *username
                    && user.disabled_at.is_none()
                {
                    return Ok(AuthOutcome::Authenticated(AuthSubject {
                        user_id: user.id,
                        username: user.username,
                        role: user.role,
                        provider: user.auth_provider,
                    }));
                }

                if let Some((user, Some(pw_hash))) = store.get_user_with_password_hash(username)?
                    && user.disabled_at.is_none()
                    && verify_password(password, &pw_hash)
                {
                    return Ok(AuthOutcome::Authenticated(AuthSubject {
                        user_id: user.id,
                        username: user.username,
                        role: user.role,
                        provider: user.auth_provider,
                    }));
                }

                Ok(AuthOutcome::Denied {
                    reason: "invalid username or credentials".to_string(),
                })
            }
            AuthRequest::SshPublicKey { fingerprint } => {
                if let Some(user) = store.find_user_by_ssh_fingerprint(fingerprint)?
                    && user.disabled_at.is_none()
                {
                    return Ok(AuthOutcome::Authenticated(AuthSubject {
                        user_id: user.id,
                        username: user.username,
                        role: user.role,
                        provider: user.auth_provider,
                    }));
                }
                Ok(AuthOutcome::Denied {
                    reason: "unknown SSH key".to_string(),
                })
            }
            AuthRequest::OidcCallback { .. } => Ok(AuthOutcome::Denied {
                reason: "OIDC callbacks are not handled by LocalAuthProvider".to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UserRole;

    #[tokio::test]
    async fn local_auth_verifies_bearer_tokens_and_basic_passwords() {
        let store = Arc::new(Mutex::new(Store::open_in_memory().expect("store")));
        let pw_hash = hash_password("super-secret-pass").expect("hash");
        let raw_token = generate_secret("skit");

        {
            let guard = store.lock().expect("lock");
            let user = guard
                .create_user(
                    "jonas",
                    "Jonas",
                    UserRole::Admin,
                    AuthProviderKind::Local,
                    Some(&pw_hash),
                )
                .expect("create user");
            guard
                .create_api_token(user.id, "cli", &hash_secret(&raw_token), "read,write")
                .expect("create token");
        }

        let provider = LocalAuthProvider::new(Arc::clone(&store));

        let bearer = provider
            .authenticate(&AuthRequest::BearerToken {
                token: raw_token.clone(),
            })
            .await
            .expect("auth");
        assert!(matches!(bearer, AuthOutcome::Authenticated(ref s) if s.username == "jonas"));

        let basic_pw = provider
            .authenticate(&AuthRequest::BasicPassword {
                username: "jonas".to_string(),
                password: "super-secret-pass".to_string(),
            })
            .await
            .expect("auth");
        assert!(matches!(basic_pw, AuthOutcome::Authenticated(_)));

        let basic_tok = provider
            .authenticate(&AuthRequest::BasicPassword {
                username: "jonas".to_string(),
                password: raw_token,
            })
            .await
            .expect("auth");
        assert!(matches!(basic_tok, AuthOutcome::Authenticated(_)));

        let bad = provider
            .authenticate(&AuthRequest::BearerToken {
                token: "skit_wrong".to_string(),
            })
            .await
            .expect("auth");
        assert!(matches!(bad, AuthOutcome::Denied { .. }));
    }
}
