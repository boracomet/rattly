//! A request id for tracing a request through logs.

use crate::context::Context;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

fn usable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

/// Keeps a sane incoming `X-Request-Id` or makes one, sets it on the
/// response and stores it as `c.get("request_id")`.
pub fn request_id() -> impl Fn(&mut Context) + Send + Sync + 'static {
    let counter = Arc::new(AtomicU64::new(0));
    move |c: &mut Context| {
        let id = match c.header("x-request-id") {
            Some(incoming) if usable(incoming) => incoming.to_string(),
            _ => {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0);
                let count = counter.fetch_add(1, Ordering::Relaxed);
                format!("{:x}-{:x}", nanos, count)
            }
        };
        c.set("request_id", id.as_str());
        c.set_header("X-Request-Id", id.as_str());
        c.next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::http::Method;
    use crate::testing::TestClient;

    #[test]
    fn keeps_or_makes_ids() {
        let mut app = Engine::new();
        app.use_middleware(request_id());
        app.get("/", |c: &mut Context| {
            let id = c.get("request_id").unwrap_or("").to_string();
            c.string(200, id.as_str());
        });
        let client = TestClient::new(app);
        let kept = client
            .request(Method::Get, "/")
            .header("X-Request-Id", "abc-123")
            .send();
        assert_eq!(kept.body_text(), "abc-123");
        let made = client
            .request(Method::Get, "/")
            .header("X-Request-Id", "bad id\u{7f}")
            .send();
        assert_ne!(made.body_text(), "bad id\u{7f}");
        assert_eq!(
            made.headers.get("x-request-id"),
            Some(made.body_text().as_str())
        );
        assert_ne!(client.get("/").body_text(), client.get("/").body_text());
    }
}
