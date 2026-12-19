//! Limiting how often one client may call.

use crate::context::Context;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Bucket {
    tokens: f64,
    last: Instant,
}

/// Allows each client address `max` requests per `per`, refilled smoothly,
/// and answers others with `429 Too Many Requests` and `Retry-After`.
///
/// The count lives in this process. Behind a proxy, turn on the engine's
/// `trust_proxy` so each client is told apart.
pub fn rate_limit(max: u32, per: Duration) -> impl Fn(&mut Context) + Send + Sync + 'static {
    let capacity = (max.max(1)) as f64;
    let seconds = per.as_secs_f64().max(0.001);
    let rate = capacity / seconds;
    let buckets: Mutex<HashMap<String, Bucket>> = Mutex::new(HashMap::new());
    move |c: &mut Context| {
        let key = c.client_ip();
        let now = Instant::now();
        let (allowed, remaining, wait) = {
            let mut map = match buckets.lock() {
                Ok(map) => map,
                Err(poisoned) => poisoned.into_inner(),
            };
            if map.len() > 10_000 {
                map.retain(|_, bucket| now.duration_since(bucket.last).as_secs_f64() < seconds);
            }
            let bucket = map.entry(key).or_insert(Bucket {
                tokens: capacity,
                last: now,
            });
            let elapsed = now.duration_since(bucket.last).as_secs_f64();
            bucket.tokens = (bucket.tokens + elapsed * rate).min(capacity);
            bucket.last = now;
            if bucket.tokens >= 1.0 {
                bucket.tokens -= 1.0;
                (true, bucket.tokens.floor() as u64, 0u64)
            } else {
                let wait = ((1.0 - bucket.tokens) / rate).ceil().max(1.0) as u64;
                (false, 0, wait)
            }
        };
        c.set_header("X-RateLimit-Limit", (capacity as u64).to_string().as_str());
        c.set_header("X-RateLimit-Remaining", remaining.to_string().as_str());
        if allowed {
            c.next();
        } else {
            c.set_header("Retry-After", wait.to_string().as_str());
            c.error(429, "too many requests");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::testing::TestClient;

    #[test]
    fn limits_each_client() {
        let mut app = Engine::new();
        app.config_mut().trust_proxy = true;
        app.use_middleware(rate_limit(2, Duration::from_secs(60)));
        app.get("/", |c: &mut Context| c.string(200, "ok"));
        let client = TestClient::new(app);
        let send = |ip: &str| {
            client
                .request(crate::http::Method::Get, "/")
                .header("X-Forwarded-For", ip)
                .send()
        };
        assert_eq!(send("1.1.1.1").status, 200);
        assert_eq!(send("1.1.1.1").status, 200);
        let limited = send("1.1.1.1");
        assert_eq!(limited.status, 429);
        assert_eq!(limited.headers.get("retry-after"), Some("30"));
        assert_eq!(send("2.2.2.2").status, 200);
    }
}
