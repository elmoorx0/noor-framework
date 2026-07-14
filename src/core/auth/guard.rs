// ============================================================
// Auth Guard - حارس المصادقة
// ============================================================
// Middleware-like guards for protecting routes.
// Used to check authentication and authorization before
// allowing access to a route handler.
//
// حراس لحماية المسارات.
// ============================================================

use crate::core::http::{Request, Response, StatusCode};
use crate::core::auth::Jwt;

/// Authentication guard
/// حارس المصادقة
///
/// optionally carries an `Arc<Rbac>` so that `authorize()` can
/// actually enforce permissions. Without an RBAC instance, `authorize()`
/// falls back to authentication-only and logs a warning, because
/// silently letting every authenticated user through would be a
/// security regression.
#[derive(Clone)]
pub struct Guard {
    jwt: std::sync::Arc<Jwt>,
    rbac: Option<std::sync::Arc<crate::core::auth::Rbac>>,
}

impl Guard {
    /// Build a guard that only checks authentication (no RBAC).
    pub fn new(jwt: std::sync::Arc<Jwt>) -> Self {
        Self { jwt, rbac: None }
    }

    /// Attach an RBAC manager so `authorize()` can enforce permissions.
    pub fn with_rbac(mut self, rbac: std::sync::Arc<crate::core::auth::Rbac>) -> Self {
        self.rbac = Some(rbac);
        self
    }

    /// Set the RBAC manager on an existing guard (builder-style).
    pub fn set_rbac(&mut self, rbac: std::sync::Arc<crate::core::auth::Rbac>) {
        self.rbac = Some(rbac);
    }

    /// Require authentication - returns user ID if authenticated
    /// يتطلب مصادقة - يرجع ID المستخدم إذا كان مصادق
    pub fn authenticate(&self, request: &Request) -> crate::NoorResult<String> {
        let token = request
            .bearer_token()
            .ok_or_else(|| crate::NoorError::Auth("Missing authentication token".to_string()))?;

        let claims = self.jwt.verify(token)?;

        if claims.typ != "access" {
            return Err(crate::NoorError::Auth("Invalid token type".to_string()));
        }

        Ok(claims.sub)
    }

    /// Require a specific permission.
    ///
    /// actually enforces permissions via `rbac.can()` when an
    /// RBAC manager is attached. The previous implementation just
    /// returned the user ID and left a TODO comment.
    pub fn authorize(&self, request: &Request, permission: &str) -> crate::NoorResult<String> {
        let user_id = self.authenticate(request)?;

        match &self.rbac {
            Some(rbac) => {
                if rbac.can(&user_id, permission) {
                    Ok(user_id)
                } else {
                    Err(crate::NoorError::Auth(format!(
                        "Forbidden: user '{}' lacks permission '{}'",
                        user_id, permission
                    )))
                }
            }
            None => {
                tracing::warn!(
                    user_id = %user_id,
                    permission = %permission,
                    "Guard.authorize called without an RBAC manager attached; \
                     falling back to authentication-only. Attach RBAC via \
                     Guard::with_rbac() to enforce permissions."
                );
                Ok(user_id)
            }
        }
    }

    /// Create an unauthorized response
    /// إنشاء استجابة غير مصرح
    pub fn unauthorized(message: &str) -> Response {
        Response::new(StatusCode::UNAUTHORIZED)
            .json(&serde_json::json!({
                "error": "Unauthorized",
                "message": message,
            }))
            .unwrap()
    }

    /// Create a forbidden response
    /// إنشاء استجابة ممنوعة
    pub fn forbidden(message: &str) -> Response {
        Response::new(StatusCode::FORBIDDEN)
            .json(&serde_json::json!({
                "error": "Forbidden",
                "message": message,
            }))
            .unwrap()
    }
}

/// Convenience function to create an auth middleware
/// دالة ملائمة لإنشاء middleware مصادقة
pub fn require_auth(jwt: std::sync::Arc<Jwt>) -> impl Fn(&Request) -> crate::NoorResult<()> + Clone {
    let guard = Guard::new(jwt);
    move |request: &Request| {
        guard.authenticate(request).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::auth::{Jwt, Rbac};
    use crate::core::http::{Method, Request};

    fn make_guard_with_rbac() -> (Guard, std::sync::Arc<Jwt>, std::sync::Arc<Rbac>) {
        let jwt = std::sync::Arc::new(Jwt::new("secret", "noor", "noor_app"));
        let rbac = std::sync::Arc::new(Rbac::new());
        rbac.assign_role("user42", "admin");
        let guard = Guard::new(jwt.clone()).with_rbac(rbac.clone());
        (guard, jwt, rbac)
    }

    fn authed_request(jwt: &Jwt, user_id: &str, roles: Vec<String>) -> Request {
        let token = jwt.generate_access_token(user_id, roles).unwrap();
        let mut req = Request::new(Method::Get, "/protected".to_string());
        req.headers
            .insert("authorization".to_string(), format!("Bearer {}", token));
        req
    }

    #[test]
    fn authorize_allows_when_rbac_permits() {
        let (guard, jwt, _rbac) = make_guard_with_rbac();
        let req = authed_request(&jwt, "user42", vec!["admin".to_string()]);
        assert!(guard.authorize(&req, "posts.read").is_ok());
    }

    #[test]
    fn authorize_denies_when_rbac_forbids() {
        let (guard, jwt, _rbac) = make_guard_with_rbac();
        let req = authed_request(&jwt, "user42", vec!["admin".to_string()]);
        let err = guard.authorize(&req, "system.shutdown").unwrap_err();
        assert!(matches!(err, crate::NoorError::Auth(_)));
    }

    #[test]
    fn authorize_falls_back_to_auth_only_without_rbac() {
        let jwt = std::sync::Arc::new(Jwt::new("secret", "noor", "noor_app"));
        let guard = Guard::new(jwt.clone());
        let req = authed_request(&jwt, "user99", vec![]);
        assert!(guard.authorize(&req, "anything").is_ok());
    }
}
