//! Middleware that comes with rattle-web.

mod cors;
mod logger;
mod rate_limit;
mod request_id;
mod secure_headers;

pub use cors::{cors, CorsConfig};
pub use logger::logger;
pub use rate_limit::rate_limit;
pub use request_id::request_id;
pub use secure_headers::{secure_headers, secure_headers_with, SecureHeaders};
