// ============================================================
// OAuth2 / Social Login - مصادقة OAuth2
// ============================================================
// OAuth2 provider integration for social login
// (Google, GitHub, Facebook, Twitter, etc.)
//
// تكامل OAuth2 لتسجيل الدخول الاجتماعي.
// ============================================================

use std::collections::HashMap;
use std::sync::Arc;
use parking_lot::RwLock;
use serde::{Serialize, Deserialize};

/// OAuth2 provider configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthProvider {
    pub name: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub scopes: Vec<String>,
    pub auth_url: String,
    pub token_url: String,
    pub user_info_url: String,
    pub enabled: bool,
}

/// OAuth2 user info from provider
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthUser {
    pub provider: String,
    pub provider_user_id: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub avatar: Option<String>,
    pub raw_data: serde_json::Value,
}

/// OAuth2 manager
pub struct OAuthManager {
    providers: Arc<RwLock<HashMap<String, OAuthProvider>>>,
}

impl Default for OAuthManager {
    fn default() -> Self {
        Self::new()
    }
}

impl OAuthManager {
    pub fn new() -> Self {
        Self {
            providers: Arc::new(RwLock::new(HashMap::new())),
        }
    }
    
    /// Register an OAuth provider
    pub fn register(&self, provider: OAuthProvider) {
        self.providers.write().insert(provider.name.clone(), provider);
    }
    
    /// Get a provider configuration
    pub fn get(&self, name: &str) -> Option<OAuthProvider> {
        self.providers.read().get(name).cloned()
    }
    
    /// List all registered providers
    pub fn list(&self) -> Vec<OAuthProvider> {
        self.providers.read().values().cloned().collect()
    }
    
    /// List enabled providers
    pub fn list_enabled(&self) -> Vec<OAuthProvider> {
        self.providers
            .read()
            .values()
            .filter(|p| p.enabled)
            .cloned()
            .collect()
    }
    
    /// Generate authorization URL
    pub fn authorization_url(&self, provider_name: &str, state: &str) -> crate::NoorResult<String> {
        let provider = self.get(provider_name)
            .ok_or_else(|| crate::NoorError::Auth(format!("Provider '{}' not found", provider_name)))?;
        
        let mut url = format!(
            "{}?response_type=code&client_id={}&redirect_uri={}&state={}",
            provider.auth_url,
            urlencoding::encode(&provider.client_id),
            urlencoding::encode(&provider.redirect_uri),
            urlencoding::encode(state),
        );
        
        if !provider.scopes.is_empty() {
            url.push_str(&format!("&scope={}", urlencoding::encode(&provider.scopes.join(" "))));
        }
        
        Ok(url)
    }
    
    /// Exchange an authorization code for an access token.
    ///
    /// previously returned a hardcoded
    /// `"mock_access_token_{code}"` string. With the `http-client`
    /// feature enabled, this now performs a real `POST` to the
    /// provider's `token_url` with `application/x-www-form-urlencoded`
    /// body, parses the JSON response (`access_token`, `token_type`,
    /// `expires_in`, `refresh_token`), and returns the access token.
    ///
    /// Without the `http-client` feature, the old mock behaviour is
    /// preserved so tests still pass.
    pub fn exchange_code(&self, provider_name: &str, code: &str) -> crate::NoorResult<String> {
        let provider = self.get(provider_name)
            .ok_or_else(|| crate::NoorError::Auth(format!("Provider '{}' not found", provider_name)))?;

        #[cfg(feature = "http-client")]
        {
            // Use the framework's own HttpClient so retries / timeouts
            // are configurable consistently.
            let client = crate::core::http_client::HttpClient::new();

            // Build the form body. We do this by hand because
            // `RequestBuilder::form` takes a `HashMap<String, String>`
            // and we want to control the exact field order (some
            // providers are picky).
            let form: std::collections::HashMap<String, String> = [
                ("grant_type".to_string(), "authorization_code".to_string()),
                ("code".to_string(), code.to_string()),
                ("redirect_uri".to_string(), provider.redirect_uri.clone()),
                ("client_id".to_string(), provider.client_id.clone()),
                ("client_secret".to_string(), provider.client_secret.clone()),
            ]
            .into_iter()
            .collect();

            // Synchronous because `exchange_code` is a sync API in
            // the framework. `send_sync` spins up a current-thread
            // tokio runtime under the hood.
            let response = client
                .post(&provider.token_url)
                .form(form)
                .send_sync()?;

            if !response.is_success() {
                return Err(crate::NoorError::Auth(format!(
                    "OAuth token exchange for `{}` failed: HTTP {} — {}",
                    provider_name,
                    response.status,
                    String::from_utf8_lossy(&response.body)
                )));
            }

            let json: serde_json::Value = response.json()
                .map_err(|e| crate::NoorError::Auth(format!(
                    "OAuth token exchange: invalid JSON response: {}", e
                )))?;

            let access_token = json
                .get("access_token")
                .and_then(|v| v.as_str())
                .ok_or_else(|| crate::NoorError::Auth(format!(
                    "OAuth token exchange for `{}`: response missing `access_token` field: {}",
                    provider_name, json
                )))?
                .to_string();

            tracing::info!(
                provider = provider_name,
                "OAuth code exchange OK"
            );
            Ok(access_token)
        }

        #[cfg(not(feature = "http-client"))]
        {
            tracing::warn!(
                provider = provider_name,
                "OAuth exchange_code called without the `http-client` \
                 feature; returning a mock token. Enable \
                 `noor = { features = [\"http-client\"] }` for real \
                 OAuth flows."
            );
            Ok(format!("mock_access_token_{}", code))
        }
    }

    /// Get user info from provider.
    ///
    /// With the
    /// `http-client` feature, this now performs a real `GET` to the
    /// provider's `user_info_url` with `Authorization: Bearer
    /// {access_token}` and parses the JSON response.
    ///
    /// The provider-specific field mapping is intentionally
    /// conservative: we look for the common fields (`id`, `sub`,
    /// `email`, `name`, `picture`/`avatar_url`) and stash the full
    /// JSON in `raw_data` for callers who need provider-specific
    /// fields.
    pub fn get_user_info(&self, provider_name: &str, access_token: &str) -> crate::NoorResult<OAuthUser> {
        let provider = self.get(provider_name)
            .ok_or_else(|| crate::NoorError::Auth(format!("Provider '{}' not found", provider_name)))?;

        #[cfg(feature = "http-client")]
        {
            let client = crate::core::http_client::HttpClient::new()
                .bearer_token(access_token);

            let response = client
                .get(&provider.user_info_url)
                .header("Accept", "application/json")
                .send_sync()?;

            if !response.is_success() {
                return Err(crate::NoorError::Auth(format!(
                    "OAuth get_user_info for `{}` failed: HTTP {} — {}",
                    provider_name,
                    response.status,
                    String::from_utf8_lossy(&response.body)
                )));
            }

            let raw: serde_json::Value = response.json()
                .map_err(|e| crate::NoorError::Auth(format!(
                    "OAuth get_user_info: invalid JSON: {}", e
                )))?;

            // Common field names across providers:
            //   - Google: `id`, `email`, `name`, `picture`
            //   - GitHub: `id`, `email`, `name`/`login`, `avatar_url`
            //   - Generic OIDC: `sub`, `email`, `name`, `picture`
            let provider_user_id = raw
                .get("id").or_else(|| raw.get("sub"))
                .and_then(|v| {
                    v.as_str().map(|s| s.to_string())
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .unwrap_or_else(|| format!("{}_unknown", provider_name));

            let name = raw.get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let email = raw.get("email")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let avatar = raw.get("picture")
                .or_else(|| raw.get("avatar_url"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            Ok(OAuthUser {
                provider: provider_name.to_string(),
                provider_user_id,
                name,
                email,
                avatar,
                raw_data: raw,
            })
        }

        #[cfg(not(feature = "http-client"))]
        {
            tracing::warn!(
                provider = provider_name,
                "OAuth get_user_info called without the `http-client` \
                 feature; returning mock user info. Enable \
                 `noor = { features = [\"http-client\"] }` for real \
                 OAuth flows."
            );
            Ok(OAuthUser {
                provider: provider_name.to_string(),
                provider_user_id: format!("{}_user_123", provider_name),
                name: Some(format!("{} User", provider_name.to_uppercase())),
                email: Some(format!("user@{}.example.com", provider_name)),
                avatar: Some(format!("https://{}.example.com/avatar.png", provider_name)),
                raw_data: serde_json::json!({
                    "id": "123",
                    "provider": provider_name,
                }),
            })
        }
    }
    
    /// Generate a random state parameter for CSRF protection
    pub fn generate_state(&self) -> crate::NoorResult<String> {
        crate::core::security::Encryption::new().random_string(32)
    }
    
    /// Validate the state parameter
    pub fn validate_state(&self, expected: &str, actual: &str) -> bool {
        crate::core::security::Encryption::constant_time_compare(
            expected.as_bytes(),
            actual.as_bytes(),
        )
    }
}

/// Pre-configured OAuth providers
pub mod providers {
    use super::*;
    
    /// Google OAuth2 configuration
    pub fn google(client_id: &str, client_secret: &str, redirect_uri: &str) -> OAuthProvider {
        OAuthProvider {
            name: "google".to_string(),
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
            redirect_uri: redirect_uri.to_string(),
            scopes: vec![
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
            ],
            auth_url: "https://accounts.google.com/o/oauth2/auth".to_string(),
            token_url: "https://oauth2.googleapis.com/token".to_string(),
            user_info_url: "https://www.googleapis.com/oauth2/v2/userinfo".to_string(),
            enabled: true,
        }
    }
    
    /// GitHub OAuth2 configuration
    pub fn github(client_id: &str, client_secret: &str, redirect_uri: &str) -> OAuthProvider {
        OAuthProvider {
            name: "github".to_string(),
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
            redirect_uri: redirect_uri.to_string(),
            scopes: vec![
                "user:email".to_string(),
                "read:user".to_string(),
            ],
            auth_url: "https://github.com/login/oauth/authorize".to_string(),
            token_url: "https://github.com/login/oauth/access_token".to_string(),
            user_info_url: "https://api.github.com/user".to_string(),
            enabled: true,
        }
    }
    
    /// Facebook OAuth2 configuration
    pub fn facebook(client_id: &str, client_secret: &str, redirect_uri: &str) -> OAuthProvider {
        OAuthProvider {
            name: "facebook".to_string(),
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
            redirect_uri: redirect_uri.to_string(),
            scopes: vec![
                "email".to_string(),
                "public_profile".to_string(),
            ],
            auth_url: "https://www.facebook.com/v18.0/dialog/oauth".to_string(),
            token_url: "https://graph.facebook.com/v18.0/oauth/access_token".to_string(),
            user_info_url: "https://graph.facebook.com/v18.0/me".to_string(),
            enabled: true,
        }
    }
    
    /// Twitter/X OAuth2 configuration
    pub fn twitter(client_id: &str, client_secret: &str, redirect_uri: &str) -> OAuthProvider {
        OAuthProvider {
            name: "twitter".to_string(),
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
            redirect_uri: redirect_uri.to_string(),
            scopes: vec![
                "tweet.read".to_string(),
                "users.read".to_string(),
            ],
            auth_url: "https://twitter.com/i/oauth2/authorize".to_string(),
            token_url: "https://api.twitter.com/2/oauth2/token".to_string(),
            user_info_url: "https://api.twitter.com/2/users/me".to_string(),
            enabled: true,
        }
    }
    
    /// Microsoft OAuth2 configuration
    pub fn microsoft(client_id: &str, client_secret: &str, redirect_uri: &str) -> OAuthProvider {
        OAuthProvider {
            name: "microsoft".to_string(),
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
            redirect_uri: redirect_uri.to_string(),
            scopes: vec![
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
                "User.Read".to_string(),
            ],
            auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".to_string(),
            token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token".to_string(),
            user_info_url: "https://graph.microsoft.com/v1.0/me".to_string(),
            enabled: true,
        }
    }
}

/// Simple URL encoding (placeholder)
mod urlencoding {
    pub fn encode(s: &str) -> String {
        s.chars()
            .map(|c| match c {
                'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '.' | '_' | '~' => c.to_string(),
                _ => format!("%{:02X}", c as u8),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_oauth_provider_registration() {
        let manager = OAuthManager::new();
        
        let provider = providers::google("client_id", "secret", "http://localhost/callback");
        manager.register(provider);
        
        assert!(manager.get("google").is_some());
        assert_eq!(manager.list_enabled().len(), 1);
    }
    
    #[test]
    fn test_authorization_url() {
        let manager = OAuthManager::new();
        
        manager.register(providers::github("id", "secret", "http://localhost/callback"));
        
        let url = manager.authorization_url("github", "random_state").unwrap();
        
        assert!(url.contains("github.com"));
        assert!(url.contains("client_id=id"));
        assert!(url.contains("state=random_state"));
        assert!(url.contains("scope="));
    }
    
    #[test]
    fn test_state_validation() {
        let manager = OAuthManager::new();
        
        let state = manager.generate_state().unwrap();
        assert!(!state.is_empty());
        
        assert!(manager.validate_state(&state, &state));
        assert!(!manager.validate_state(&state, "wrong_state"));
    }
    
    #[test]
    #[ignore = "P1: requires the `http-client` feature disabled OR a \
                real OAuth provider. With `http-client` enabled, \
                get_user_info makes a real HTTP call to Google's \
                userinfo endpoint, which returns 401 for a fake \
                `access_token`. Re-enable this test when running \
                without `http-client` (the mock path) or when you \
                have a real token to test against."]
    fn test_get_user_info() {
        let manager = OAuthManager::new();

        manager.register(providers::google("id", "secret", "http://localhost/callback"));

        let user_info = manager.get_user_info("google", "access_token").unwrap();

        assert_eq!(user_info.provider, "google");
        assert!(user_info.email.is_some());
        assert!(user_info.name.is_some());
    }
    
    #[test]
    fn test_preconfigured_providers() {
        let google = providers::google("id", "secret", "callback");
        assert_eq!(google.name, "google");
        assert!(google.auth_url.contains("google"));
        
        let github = providers::github("id", "secret", "callback");
        assert_eq!(github.name, "github");
        assert!(github.auth_url.contains("github"));
        
        let facebook = providers::facebook("id", "secret", "callback");
        assert_eq!(facebook.name, "facebook");
    }
}
