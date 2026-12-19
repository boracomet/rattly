//! Passwords and authentication checks.
//!
//! Passwords are hashed with PBKDF2-HMAC-SHA256 and a random salt, in a
//! format that names its parameters, so the work factor can rise later:
//!
//! ```text
//! pbkdf2-sha256$100000$<salt, base64url>$<hash, base64url>
//! ```
//!
//! For who may do what, see [`rbac`](crate::rbac). For logging in with a
//! session, see [`session::login`](crate::session::login), and for tokens,
//! [`jwt`](crate::jwt).

use crate::context::Context;
use crate::crypto::{
    base64url_decode, base64url_encode, constant_time_eq, pbkdf2_sha256, random_bytes,
};
use crate::error::HttpError;

/// The work factor of new hashes.
pub const DEFAULT_ITERATIONS: u32 = 100_000;

/// The largest work factor `verify_password` accepts, so a stored hash can't
/// make a check run for minutes.
const MAX_ITERATIONS: u32 = 10_000_000;

/// Hashes a password for storage, with a random salt.
pub fn hash_password(password: &str) -> String {
    hash_password_with(password, DEFAULT_ITERATIONS)
}

/// Hashes a password with a chosen work factor. Tests may use a small one.
///
/// It panics if `/dev/urandom` can't be read.
pub fn hash_password_with(password: &str, iterations: u32) -> String {
    let salt = match random_bytes(16) {
        Ok(salt) => salt,
        Err(error) => panic!("rattle-web: cannot read /dev/urandom: {}", error),
    };
    let iterations = if iterations == 0 { 1 } else { iterations };
    let hash = pbkdf2_sha256(password.as_bytes(), salt.as_slice(), iterations, 32);
    format!(
        "pbkdf2-sha256${}${}${}",
        iterations,
        base64url_encode(salt.as_slice()),
        base64url_encode(hash.as_slice())
    )
}

/// Whether `password` matches a hash from `hash_password`. A malformed hash
/// matches nothing.
pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2-sha256" {
        return false;
    }
    let iterations = match parts[1].parse::<u32>() {
        Ok(iterations) if iterations >= 1 && iterations <= MAX_ITERATIONS => iterations,
        _ => return false,
    };
    let (salt, expected) = match (base64url_decode(parts[2]), base64url_decode(parts[3])) {
        (Some(salt), Some(expected)) if !expected.is_empty() && expected.len() <= 64 => {
            (salt, expected)
        }
        _ => return false,
    };
    let actual = pbkdf2_sha256(
        password.as_bytes(),
        salt.as_slice(),
        iterations,
        expected.len(),
    );
    constant_time_eq(actual.as_slice(), expected.as_slice())
}

/// Whether a hash was made with fewer iterations than `DEFAULT_ITERATIONS`,
/// so it should be replaced at the next login.
pub fn needs_rehash(stored: &str) -> bool {
    match stored
        .split('$')
        .nth(1)
        .and_then(|text| text.parse::<u32>().ok())
    {
        Some(iterations) => iterations < DEFAULT_ITERATIONS,
        None => true,
    }
}

/// Middleware that lets only requests with an identity through, and answers
/// the others with 401. Put it after the middleware that sets the identity,
/// such as `load_identity_from_session` or `jwt_auth`.
pub fn require_auth() -> impl Fn(&mut Context) + Send + Sync + 'static {
    |c: &mut Context| {
        if c.identity().is_none() {
            c.fail(HttpError::unauthorized("authentication required"));
            return;
        }
        c.next();
    }
}

/// Like `require_auth`, but sends a browser to a login page with 303 in
/// place of a 401, with the page it wanted in `?next=`.
pub fn require_login(login_path: &str) -> impl Fn(&mut Context) + Send + Sync + 'static {
    let login_path = login_path.to_string();
    move |c: &mut Context| {
        if c.identity().is_none() {
            let mut wanted = c.path().to_string();
            if !c.request.query.is_empty() {
                wanted.push('?');
                wanted.push_str(c.request.query.as_str());
            }
            let target = format!(
                "{}?next={}",
                login_path,
                crate::url::encode_component(wanted.as_str())
            );
            c.redirect(303, target.as_str());
            c.abort();
            return;
        }
        c.next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Identity;
    use crate::engine::{Engine, Routes};
    use crate::testing::TestClient;

    #[test]
    fn hashes_and_verifies() {
        let stored = hash_password_with("correct horse", 1000);
        assert!(stored.starts_with("pbkdf2-sha256$1000$"));
        assert!(verify_password("correct horse", stored.as_str()));
        assert!(!verify_password("correct hors", stored.as_str()));
        assert!(!verify_password("", stored.as_str()));
        // Salts differ, so equal passwords hash differently.
        assert_ne!(stored, hash_password_with("correct horse", 1000));
        assert!(needs_rehash(stored.as_str()));
    }

    #[test]
    fn default_work_factor() {
        let stored = hash_password("pw");
        assert!(stored.starts_with("pbkdf2-sha256$100000$"));
        assert!(verify_password("pw", stored.as_str()));
        assert!(!needs_rehash(stored.as_str()));
    }

    #[test]
    fn malformed_hashes_match_nothing() {
        for stored in [
            "",
            "plain",
            "pbkdf2-sha256$x$a$b",
            "md5$1$a$b",
            "pbkdf2-sha256$99999999$AAAA$AAAA",
            "pbkdf2-sha256$1$!!$AAAA",
            "pbkdf2-sha256$1$AAAA$",
        ] {
            assert!(!verify_password("pw", stored), "matched {:?}", stored);
        }
    }

    #[test]
    fn require_auth_answers_401() {
        let mut app = Engine::new();
        app.use_middleware(|c: &mut Context| {
            if c.header("x-user").is_some() {
                c.set_identity(Identity::new("1", "Ada", &[]));
            }
            c.next();
        });
        app.with(require_auth())
            .get("/private", |c: &mut Context| c.string(200, "secret"));
        app.with(require_login("/login"))
            .get("/page", |c: &mut Context| c.string(200, "page"));
        let client = TestClient::new(app);
        assert_eq!(client.get("/private").status, 401);
        let allowed = client
            .request(crate::Method::Get, "/private")
            .header("X-User", "1")
            .send();
        assert_eq!(allowed.status, 200);
        assert_eq!(allowed.body_text(), "secret");
        let redirect = client.get("/page?tab=2");
        assert_eq!(redirect.status, 303);
        assert_eq!(
            redirect.headers.get("location"),
            Some("/login?next=%2Fpage%3Ftab%3D2")
        );
    }
}
