//! Logs one line per request.

use crate::context::Context;
use std::time::Instant;

/// Logs each request as it finishes:
///
/// ```text
/// [rattle-web] 2026-12-19 03:14:07 | 200 |   1.234ms | 127.0.0.1 | GET /users/7
/// ```
pub fn logger() -> impl Fn(&mut Context) + Send + Sync + 'static {
    |c: &mut Context| {
        let started = Instant::now();
        c.next();
        let micros = started.elapsed().as_micros();
        let mut target = c.path().to_string();
        if !c.request.query.is_empty() {
            target.push('?');
            target.push_str(c.request.query.as_str());
        }
        println!(
            "[rattle-web] {} | {} | {:>5}.{:03}ms | {} | {} {}",
            crate::time::log_date(crate::time::unix_now()),
            c.response.status,
            micros / 1000,
            micros % 1000,
            c.client_ip(),
            c.method().as_str(),
            target
        );
    }
}
