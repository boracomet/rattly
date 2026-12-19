//! Security headers for HTML sites.

use crate::context::Context;

/// The headers that [`secure_headers_with`] sets.
#[derive(Clone, Debug)]
pub struct SecureHeaders {
    /// `Content-Security-Policy`, or `None` for none.
    pub content_security_policy: Option<String>,
    /// `X-Frame-Options`. Default `DENY`.
    pub frame_options: Option<String>,
    /// `Referrer-Policy`. Default `strict-origin-when-cross-origin`.
    pub referrer_policy: Option<String>,
    /// `Strict-Transport-Security` max-age in seconds. Set it only on a site
    /// served over HTTPS. Default `None`.
    pub hsts_seconds: Option<u64>,
}

impl Default for SecureHeaders {
    fn default() -> SecureHeaders {
        SecureHeaders {
            content_security_policy: Some(
                "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
                    .to_string(),
            ),
            frame_options: Some("DENY".to_string()),
            referrer_policy: Some("strict-origin-when-cross-origin".to_string()),
            hsts_seconds: None,
        }
    }
}

/// Sets safe defaults for `X-Content-Type-Options`, `X-Frame-Options`,
/// `Referrer-Policy` and `Content-Security-Policy`. A handler's own value
/// of any of them wins.
pub fn secure_headers() -> impl Fn(&mut Context) + Send + Sync + 'static {
    secure_headers_with(SecureHeaders::default())
}

/// [`secure_headers`] with settings.
pub fn secure_headers_with(config: SecureHeaders) -> impl Fn(&mut Context) + Send + Sync + 'static {
    move |c: &mut Context| {
        c.next();
        let mut set = |name: &str, value: &str| {
            if !c.response.headers.contains(name) {
                c.response.headers.set(name, value);
            }
        };
        set("X-Content-Type-Options", "nosniff");
        if let Some(value) = &config.frame_options {
            set("X-Frame-Options", value.as_str());
        }
        if let Some(value) = &config.referrer_policy {
            set("Referrer-Policy", value.as_str());
        }
        if let Some(value) = &config.content_security_policy {
            set("Content-Security-Policy", value.as_str());
        }
        if let Some(seconds) = config.hsts_seconds {
            set(
                "Strict-Transport-Security",
                format!("max-age={}; includeSubDomains", seconds).as_str(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::testing::TestClient;

    #[test]
    fn sets_headers_without_overriding() {
        let mut app = Engine::new();
        app.use_middleware(secure_headers());
        app.get("/", |c: &mut Context| c.string(200, "ok"));
        app.get("/framed", |c: &mut Context| {
            c.set_header("X-Frame-Options", "SAMEORIGIN");
            c.string(200, "ok");
        });
        let client = TestClient::new(app);
        let response = client.get("/");
        assert_eq!(
            response.headers.get("x-content-type-options"),
            Some("nosniff")
        );
        assert_eq!(response.headers.get("x-frame-options"), Some("DENY"));
        assert!(response
            .headers
            .get("content-security-policy")
            .unwrap()
            .contains("default-src 'self'"));
        assert_eq!(response.headers.get("strict-transport-security"), None);
        assert_eq!(
            client.get("/framed").headers.get("x-frame-options"),
            Some("SAMEORIGIN")
        );
        assert_eq!(
            client.get("/missing").headers.get("x-frame-options"),
            Some("DENY")
        );
    }
}
