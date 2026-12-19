//! Cross-origin resource sharing.

use crate::context::Context;
use crate::http::Method;

/// Which other origins may call this site from a browser.
#[derive(Clone, Debug)]
pub struct CorsConfig {
    /// Allowed origins, as `https://app.example.com`, or `*` for any.
    pub origins: Vec<String>,
    pub methods: Vec<String>,
    /// Request headers that a caller may send.
    pub headers: Vec<String>,
    /// Response headers that a caller may read.
    pub expose: Vec<String>,
    /// Whether to allow cookies. With it, `*` echoes the caller's origin.
    pub credentials: bool,
    /// How long a browser may cache a preflight answer, in seconds.
    pub max_age: u64,
}

impl Default for CorsConfig {
    /// Any origin, the usual methods, no cookies.
    fn default() -> CorsConfig {
        CorsConfig {
            origins: vec!["*".to_string()],
            methods: ["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"]
                .iter()
                .map(|m| m.to_string())
                .collect(),
            headers: [
                "Content-Type",
                "Authorization",
                "X-Requested-With",
                "X-CSRF-Token",
            ]
            .iter()
            .map(|h| h.to_string())
            .collect(),
            expose: Vec::new(),
            credentials: false,
            max_age: 600,
        }
    }
}

impl CorsConfig {
    /// The default settings, for only these origins.
    pub fn allow_origins(origins: &[&str]) -> CorsConfig {
        CorsConfig {
            origins: origins.iter().map(|o| o.to_string()).collect(),
            ..CorsConfig::default()
        }
    }

    fn allows(&self, origin: &str) -> bool {
        self.origins
            .iter()
            .any(|allowed| allowed.as_str() == "*" || allowed.as_str() == origin)
    }
}

/// Adds CORS headers, and answers preflight requests itself.
pub fn cors(config: CorsConfig) -> impl Fn(&mut Context) + Send + Sync + 'static {
    move |c: &mut Context| {
        let origin = match c.header("origin") {
            Some(origin) => origin.to_string(),
            None => {
                c.next();
                return;
            }
        };
        let preflight =
            c.method() == Method::Options && c.header("access-control-request-method").is_some();
        c.response.headers.append("Vary", "Origin");
        if !config.allows(origin.as_str()) {
            if preflight {
                c.error(403, "origin not allowed");
            } else {
                c.next();
            }
            return;
        }
        let any = config.origins.iter().any(|o| o.as_str() == "*");
        let allow_origin = if any && !config.credentials {
            "*".to_string()
        } else {
            origin
        };
        c.set_header("Access-Control-Allow-Origin", allow_origin.as_str());
        if config.credentials {
            c.set_header("Access-Control-Allow-Credentials", "true");
        }
        if preflight {
            c.set_header(
                "Access-Control-Allow-Methods",
                config.methods.join(", ").as_str(),
            );
            c.set_header(
                "Access-Control-Allow-Headers",
                config.headers.join(", ").as_str(),
            );
            c.set_header(
                "Access-Control-Max-Age",
                config.max_age.to_string().as_str(),
            );
            c.no_content();
            c.abort();
            return;
        }
        if !config.expose.is_empty() {
            c.set_header(
                "Access-Control-Expose-Headers",
                config.expose.join(", ").as_str(),
            );
        }
        c.next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::testing::TestClient;

    #[test]
    fn answers_preflight_and_requests() {
        let mut app = Engine::new();
        let mut config = CorsConfig::allow_origins(&["https://app.example.com"]);
        config.credentials = true;
        app.use_middleware(cors(config));
        app.post("/api", |c: &mut Context| c.string(200, "ok"));
        let client = TestClient::new(app);

        let preflight = client
            .request(Method::Options, "/api")
            .header("Origin", "https://app.example.com")
            .header("Access-Control-Request-Method", "POST")
            .send();
        assert_eq!(preflight.status, 204);
        assert_eq!(
            preflight.headers.get("access-control-allow-origin"),
            Some("https://app.example.com")
        );
        assert_eq!(
            preflight.headers.get("access-control-allow-credentials"),
            Some("true")
        );
        assert!(preflight
            .headers
            .get("access-control-allow-methods")
            .unwrap()
            .contains("POST"));

        let simple = client
            .request(Method::Post, "/api")
            .header("Origin", "https://app.example.com")
            .send();
        assert_eq!(simple.body_text(), "ok");
        assert_eq!(simple.headers.get("vary"), Some("Origin"));

        let evil = client
            .request(Method::Options, "/api")
            .header("Origin", "https://evil.example")
            .header("Access-Control-Request-Method", "POST")
            .send();
        assert_eq!(evil.status, 403);
        let evil = client
            .request(Method::Post, "/api")
            .header("Origin", "https://evil.example")
            .send();
        assert_eq!(evil.headers.get("access-control-allow-origin"), None);
    }

    #[test]
    fn wildcard_without_credentials() {
        let mut app = Engine::new();
        app.use_middleware(cors(CorsConfig::default()));
        app.get("/", |c: &mut Context| c.string(200, "ok"));
        let client = TestClient::new(app);
        let response = client
            .request(Method::Get, "/")
            .header("Origin", "https://x.dev")
            .send();
        assert_eq!(
            response.headers.get("access-control-allow-origin"),
            Some("*")
        );
        assert_eq!(
            client.get("/").headers.get("access-control-allow-origin"),
            None
        );
    }
}
