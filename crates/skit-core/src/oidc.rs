use serde::{Deserialize, Serialize};

use crate::config::GoogleOidcSettings;
use crate::error::{Result, SkitError};

/// Scopes requested for Google login + personal `SkitHus-Backups` Drive folder only.
pub const GOOGLE_OIDC_BASE_SCOPES: &str = "openid email profile";
pub const GOOGLE_DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleUserProfile {
    pub subject: String,
    pub email: String,
    pub email_verified: bool,
    pub display_name: String,
    pub drive_backup_granted: bool,
}

#[derive(Debug, Clone)]
pub struct GoogleOidcClient {
    settings: GoogleOidcSettings,
}

impl GoogleOidcClient {
    pub fn new(settings: GoogleOidcSettings) -> Self {
        Self { settings }
    }

    pub fn settings(&self) -> &GoogleOidcSettings {
        &self.settings
    }

    /// Build the Google OAuth2/OIDC consent redirect URL.
    pub fn authorize_url(&self, state: &str) -> String {
        let scopes = if self.settings.request_drive_backup_scope {
            format!("{GOOGLE_OIDC_BASE_SCOPES} {GOOGLE_DRIVE_FILE_SCOPE}")
        } else {
            GOOGLE_OIDC_BASE_SCOPES.to_string()
        };

        let mut url = format!(
            "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&state={}",
            self.settings.auth_endpoint,
            percent_encode(&self.settings.client_id),
            percent_encode(&self.settings.redirect_uri),
            percent_encode(&scopes),
            percent_encode(state),
        );

        if self.settings.allowed_domains.len() == 1 && self.settings.allowed_emails.is_empty() {
            url.push_str("&hd=");
            url.push_str(&percent_encode(&self.settings.allowed_domains[0]));
        }
        url
    }

    /// Enforce allowlist so public Tailscale Funnel deployments only admit Workspace members
    /// (e.g. `@hejai.se`) and explicitly invited friend emails.
    pub fn is_email_allowed(&self, email: &str) -> bool {
        let normalized = email.trim().to_ascii_lowercase();
        if self
            .settings
            .allowed_emails
            .iter()
            .any(|e| e.trim().eq_ignore_ascii_case(&normalized))
        {
            return true;
        }
        if let Some((_, domain)) = normalized.split_once('@')
            && self
                .settings
                .allowed_domains
                .iter()
                .any(|d| d.trim().eq_ignore_ascii_case(domain))
        {
            return true;
        }
        false
    }

    /// Exchange an authorization code at Google's token endpoint and load the user's profile.
    pub async fn exchange_code(&self, code: &str) -> Result<GoogleUserProfile> {
        #[derive(Deserialize)]
        struct TokenResponse {
            access_token: String,
            scope: Option<String>,
        }

        #[derive(Deserialize)]
        struct UserInfoResponse {
            sub: String,
            email: String,
            email_verified: Option<bool>,
            name: Option<String>,
        }

        let http = reqwest::Client::new();
        let token_resp = http
            .post(&self.settings.token_endpoint)
            .form(&[
                ("code", code),
                ("client_id", self.settings.client_id.as_str()),
                ("client_secret", self.settings.client_secret.as_str()),
                ("redirect_uri", self.settings.redirect_uri.as_str()),
                ("grant_type", "authorization_code"),
            ])
            .send()
            .await
            .map_err(|e| SkitError::Auth(format!("google token exchange failed: {e}")))?;

        if !token_resp.status().is_success() {
            return Err(SkitError::Auth(format!(
                "google token endpoint returned HTTP {}",
                token_resp.status()
            )));
        }
        let tokens: TokenResponse = token_resp
            .json()
            .await
            .map_err(|e| SkitError::Auth(format!("invalid google token response: {e}")))?;

        let userinfo_resp = http
            .get(&self.settings.userinfo_endpoint)
            .bearer_auth(&tokens.access_token)
            .send()
            .await
            .map_err(|e| SkitError::Auth(format!("google userinfo request failed: {e}")))?;

        if !userinfo_resp.status().is_success() {
            return Err(SkitError::Auth(format!(
                "google userinfo endpoint returned HTTP {}",
                userinfo_resp.status()
            )));
        }
        let info: UserInfoResponse = userinfo_resp
            .json()
            .await
            .map_err(|e| SkitError::Auth(format!("invalid google userinfo response: {e}")))?;

        let verified = info.email_verified.unwrap_or(false);
        if !verified {
            return Err(SkitError::Auth(
                "google account email must be verified".to_string(),
            ));
        }
        if !self.is_email_allowed(&info.email) {
            return Err(SkitError::Auth(format!(
                "account '{}' is not on the allowed domain or invite email list",
                info.email
            )));
        }

        let drive_backup_granted = tokens
            .scope
            .as_deref()
            .is_some_and(|s| s.contains("drive.file"));

        Ok(GoogleUserProfile {
            subject: info.sub,
            email: info.email.clone(),
            email_verified: verified,
            display_name: info.name.unwrap_or(info.email),
            drive_backup_granted,
        })
    }
}

/// Derive a clean `SkitHus` username slug from an email address (e.g. `jonas.lind@hejai.se` -> `jonas-lind`).
pub fn derive_username_from_email(email: &str) -> String {
    let local = email.split('@').next().unwrap_or("user");
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in local.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || lower == '_' {
            slug.push(lower);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 32 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "user".to_string()
    } else {
        slug
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_authorize_url_includes_drive_file_scope_and_hejai_domain_hint() {
        let settings = GoogleOidcSettings::google_defaults(
            "client-123",
            "secret-xyz",
            "https://skithus.hejai.se/auth/google/callback",
        );
        let client = GoogleOidcClient::new(settings);
        let url = client.authorize_url("state-abc");

        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        assert!(url.contains("client_id=client-123"));
        assert!(url.contains("drive.file"));
        assert!(url.contains("hd=hejai.se"));
        assert!(url.contains("state=state-abc"));
    }

    #[test]
    fn email_allowlist_permits_hejai_domain_and_invited_friends_only() {
        let mut settings = GoogleOidcSettings::google_defaults(
            "cid",
            "sec",
            "https://skithus.hejai.se/auth/google/callback",
        );
        settings.allowed_emails.push("friend@gmail.com".to_string());
        let client = GoogleOidcClient::new(settings);

        assert!(client.is_email_allowed("jonas@hejai.se"));
        assert!(client.is_email_allowed("FRIEND@gmail.com"));
        assert!(!client.is_email_allowed("stranger@gmail.com"));
        assert!(!client.is_email_allowed("evil@nothejai.se"));
    }

    #[test]
    fn derives_clean_slug_from_email() {
        assert_eq!(
            derive_username_from_email("Jonas.Lind@hejai.se"),
            "jonas-lind"
        );
        assert_eq!(derive_username_from_email("a+tag@example.com"), "a-tag");
    }
}
