//! Protection against cross-site request forgery, for sites with forms.
//!
//! The token lives in the session (synchronizer token pattern). Put a page's
//! token in each form, and `csrf()` checks it on every unsafe request:
//!
//! ```ignore
//! app.use_middleware(sessions(config));
//! app.use_middleware(csrf());
//! // In a handler that shows a form:
//! let token = c.csrf_token();
//! // <input type="hidden" name="_csrf" value="{{ csrf }}">
//! ```
//!
//! JavaScript can send the token in an `X-CSRF-Token` header instead. A
//! request with an `Authorization: Bearer` header is skipped, since a browser
//! never adds one by itself.

use crate::context::Context;
use crate::crypto::{constant_time_eq, random_token};
use crate::error::HttpError;
use crate::url::Values;

const SESSION_KEY: &str = "_csrf";

/// The name of the form field that carries the token.
pub const FIELD: &str = "_csrf";

/// The name of the header that carries the token.
pub const HEADER: &str = "X-CSRF-Token";

impl Context {
    /// This session's CSRF token, made on first use. It needs the `sessions`
    /// middleware to last beyond this request.
    pub fn csrf_token(&mut self) -> String {
        if let Some(token) = self.session().get(SESSION_KEY) {
            return token.to_string();
        }
        let token = random_token(32);
        self.session().set(SESSION_KEY, token.as_str());
        token
    }
}

fn sent_token(c: &Context) -> Option<String> {
    if let Some(header) = c.header(HEADER) {
        return Some(header.trim().to_string());
    }
    if c.request.content_type().as_str() == "application/x-www-form-urlencoded" {
        let text = std::str::from_utf8(c.request.body.as_slice()).ok()?;
        return Values::parse(text)
            .get(FIELD)
            .map(|value| value.to_string());
    }
    None
}

/// Middleware that refuses POST, PUT, PATCH and DELETE requests whose token
/// doesn't match the session's, with 403. Put it after `sessions`.
///
/// For a multipart form, send the token in the `X-CSRF-Token` header, or
/// check `c.form_value("_csrf")` against `c.csrf_token()` in the handler.
pub fn csrf() -> impl Fn(&mut Context) + Send + Sync + 'static {
    |c: &mut Context| {
        let is_bearer = c.header("authorization").map_or(false, |value| {
            value.len() > 7 && value[..7].eq_ignore_ascii_case("bearer ")
        });
        if c.method().is_unsafe() && !is_bearer {
            let expected = c.session().get(SESSION_KEY).map(|token| token.to_string());
            let valid = match (expected, sent_token(c)) {
                (Some(expected), Some(sent)) => {
                    constant_time_eq(expected.as_bytes(), sent.as_bytes())
                }
                _ => false,
            };
            if !valid {
                c.fail(HttpError::forbidden("invalid or missing CSRF token"));
                return;
            }
        }
        c.next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::session::{sessions, MemoryStore, SessionConfig};
    use crate::testing::TestClient;
    use std::sync::Arc;

    fn app() -> TestClient {
        let mut app = Engine::new();
        app.use_middleware(sessions(SessionConfig::new(
            b"secret secret secret secret",
            Arc::new(MemoryStore::new()),
        )));
        app.use_middleware(csrf());
        app.get("/form", |c: &mut Context| {
            let token = c.csrf_token();
            c.string(200, token.as_str());
        });
        app.post("/submit", |c: &mut Context| c.string(200, "done"));
        app.delete("/thing", |c: &mut Context| c.no_content());
        TestClient::new(app)
    }

    #[test]
    fn accepts_the_session_token() {
        let client = app();
        let token = client.get("/form").body_text();
        assert_eq!(
            client.get("/form").body_text(),
            token,
            "the token stays the same"
        );
        assert_eq!(
            client
                .post_form("/submit", &[("_csrf", token.as_str()), ("x", "1")])
                .status,
            200
        );
        let by_header = client
            .request(crate::Method::Delete, "/thing")
            .header("X-CSRF-Token", token.as_str())
            .send();
        assert_eq!(by_header.status, 204);
    }

    #[test]
    fn refuses_missing_or_wrong_tokens() {
        let client = app();
        // No session at all.
        assert_eq!(client.post_form("/submit", &[]).status, 403);
        let token = client.get("/form").body_text();
        assert_eq!(client.post_form("/submit", &[]).status, 403);
        assert_eq!(
            client.post_form("/submit", &[("_csrf", "wrong")]).status,
            403
        );
        let json = client
            .request(crate::Method::Post, "/submit")
            .json(crate::json!({"_csrf": token}))
            .send();
        assert_eq!(json.status, 403, "a JSON body must use the header");
        // Another visitor's token doesn't work in this session.
        let other = app();
        other.get("/form");
        assert_eq!(
            other
                .post_form("/submit", &[("_csrf", token.as_str())])
                .status,
            403
        );
    }

    #[test]
    fn skips_safe_methods_and_bearer_requests() {
        let client = app();
        assert_eq!(client.get("/form").status, 200);
        let api = client
            .request(crate::Method::Post, "/submit")
            .bearer("token")
            .send();
        assert_eq!(api.status, 200);
    }
}
