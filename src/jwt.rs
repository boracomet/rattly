//! JSON Web Tokens, signed with HS256 (RFC 7519).
//!
//! ```ignore
//! let jwt = Jwt::new(secret);
//! let token = jwt.sign_identity(&Identity::new("7", "Ada", &["admin"]), 3600);
//! app.group("/api").use_middleware(jwt_auth(jwt.clone()));
//! ```
//!
//! Only HS256 is accepted. A token that names another algorithm, `none`
//! included, is refused, so a client can't choose how it is checked.

use crate::context::{Context, Identity};
use crate::crypto::{base64url_decode, base64url_encode, Hmac};
use crate::error::HttpError;
use crate::json::{parse_bytes, Value};
use std::fmt;

/// Why a token was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JwtError {
    /// Not three base64url parts of JSON.
    Malformed,
    /// An algorithm other than HS256.
    BadAlgorithm,
    BadSignature,
    Expired,
    NotYetValid,
}

impl fmt::Display for JwtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            JwtError::Malformed => "malformed token",
            JwtError::BadAlgorithm => "unsupported token algorithm",
            JwtError::BadSignature => "invalid token signature",
            JwtError::Expired => "token expired",
            JwtError::NotYetValid => "token not yet valid",
        })
    }
}

/// Signs and checks tokens with one secret.
#[derive(Clone)]
pub struct Jwt {
    signer: Hmac,
    /// Seconds of clock skew allowed on `exp` and `nbf`. Default 30.
    pub leeway: u64,
}

impl Jwt {
    /// `secret` should be at least 32 random bytes, kept out of the code.
    pub fn new(secret: &[u8]) -> Jwt {
        Jwt {
            signer: Hmac::new(secret),
            leeway: 30,
        }
    }

    /// Signs claims. An object without `iat` gets the current time. Set `exp`
    /// yourself, or use [`sign_identity`](Jwt::sign_identity).
    pub fn sign(&self, claims: &Value) -> String {
        let mut claims = claims.clone();
        if matches!(claims, Value::Object(_)) && claims.get("iat").is_none() {
            claims.set("iat", Value::Int(crate::time::unix_now() as i64));
        }
        let header = base64url_encode(br#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = base64url_encode(claims.to_string().as_bytes());
        let signed = format!("{}.{}", header, payload);
        let signature = base64url_encode(&self.signer.sign(signed.as_bytes()));
        format!("{}.{}", signed, signature)
    }

    /// A token for an identity, valid for `ttl` seconds: `sub`, `name` and
    /// `roles` hold its fields.
    pub fn sign_identity(&self, identity: &Identity, ttl: u64) -> String {
        let roles: Vec<Value> = identity
            .roles
            .iter()
            .map(|role| Value::String(role.clone()))
            .collect();
        let now = crate::time::unix_now();
        let mut claims = Value::object();
        claims.set("sub", Value::String(identity.id.clone()));
        claims.set("name", Value::String(identity.name.clone()));
        claims.set("roles", Value::Array(roles));
        claims.set("iat", Value::Int(now as i64));
        claims.set("exp", Value::Int(now.saturating_add(ttl) as i64));
        self.sign(&claims)
    }

    /// Checks a token and gives its claims.
    pub fn verify(&self, token: &str) -> Result<Value, JwtError> {
        self.verify_at(token, crate::time::unix_now())
    }

    fn verify_at(&self, token: &str, now: u64) -> Result<Value, JwtError> {
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() != 3 {
            return Err(JwtError::Malformed);
        }
        let header_bytes = base64url_decode(parts[0]).ok_or(JwtError::Malformed)?;
        let header = parse_bytes(header_bytes.as_slice()).map_err(|_| JwtError::Malformed)?;
        if header.get("alg").and_then(|alg| alg.as_str()) != Some("HS256") {
            return Err(JwtError::BadAlgorithm);
        }
        let signature = base64url_decode(parts[2]).ok_or(JwtError::Malformed)?;
        let signed_length = parts[0].len() + 1 + parts[1].len();
        if !self
            .signer
            .verify(&token.as_bytes()[..signed_length], signature.as_slice())
        {
            return Err(JwtError::BadSignature);
        }
        let payload_bytes = base64url_decode(parts[1]).ok_or(JwtError::Malformed)?;
        let claims = parse_bytes(payload_bytes.as_slice()).map_err(|_| JwtError::Malformed)?;
        if !matches!(claims, Value::Object(_)) {
            return Err(JwtError::Malformed);
        }
        let now = now as i64;
        let leeway = self.leeway as i64;
        if let Some(exp) = claims.get("exp") {
            let exp = exp.as_i64().ok_or(JwtError::Malformed)?;
            if now > exp.saturating_add(leeway) {
                return Err(JwtError::Expired);
            }
        }
        if let Some(nbf) = claims.get("nbf") {
            let nbf = nbf.as_i64().ok_or(JwtError::Malformed)?;
            if now.saturating_add(leeway) < nbf {
                return Err(JwtError::NotYetValid);
            }
        }
        Ok(claims)
    }
}

/// The identity in a token's claims: `sub` (text or a number), `name` and
/// `roles` (an array of text).
pub fn identity_from_claims(claims: &Value) -> Option<Identity> {
    let id = match claims.get("sub")? {
        Value::String(text) => text.clone(),
        Value::Int(number) => number.to_string(),
        _ => return None,
    };
    let name = claims
        .get("name")
        .and_then(|name| name.as_str())
        .unwrap_or("")
        .to_string();
    let roles = match claims.get("roles").and_then(|roles| roles.as_array()) {
        Some(items) => items
            .iter()
            .filter_map(|item| item.as_str())
            .map(|role| role.to_string())
            .collect(),
        None => Vec::new(),
    };
    Some(Identity { id, name, roles })
}

/// The token of an `Authorization: Bearer` header.
pub fn bearer_token(c: &Context) -> Option<String> {
    let header = c.header("authorization")?;
    let (scheme, token) = header.split_at(header.find(' ')?);
    if scheme.eq_ignore_ascii_case("bearer") {
        let token = token.trim();
        if !token.is_empty() {
            return Some(token.to_string());
        }
    }
    None
}

/// Middleware that requires a valid bearer token and sets its identity.
/// Others get 401 with a `WWW-Authenticate` header.
pub fn jwt_auth(jwt: Jwt) -> impl Fn(&mut Context) + Send + Sync + 'static {
    move |c: &mut Context| {
        let token = match bearer_token(c) {
            Some(token) => token,
            None => {
                c.set_header("WWW-Authenticate", "Bearer");
                c.fail(HttpError::unauthorized("missing bearer token"));
                return;
            }
        };
        let identity = match jwt.verify(token.as_str()) {
            Ok(claims) => identity_from_claims(&claims),
            Err(error) => {
                c.set_header("WWW-Authenticate", "Bearer error=\"invalid_token\"");
                c.fail(HttpError::unauthorized(error.to_string().as_str()));
                return;
            }
        };
        match identity {
            Some(identity) => c.set_identity(identity),
            None => {
                c.set_header("WWW-Authenticate", "Bearer error=\"invalid_token\"");
                c.fail(HttpError::unauthorized("the token names no subject"));
                return;
            }
        }
        c.next();
    }
}

/// Like `jwt_auth`, but lets requests without a token through anonymously.
/// A token that is present must still be valid.
pub fn jwt_optional(jwt: Jwt) -> impl Fn(&mut Context) + Send + Sync + 'static {
    move |c: &mut Context| {
        if let Some(token) = bearer_token(c) {
            match jwt
                .verify(token.as_str())
                .ok()
                .and_then(|claims| identity_from_claims(&claims))
            {
                Some(identity) => c.set_identity(identity),
                None => {
                    c.set_header("WWW-Authenticate", "Bearer error=\"invalid_token\"");
                    c.fail(HttpError::unauthorized("invalid token"));
                    return;
                }
            }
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
    fn verifies_the_jwt_io_example() {
        let jwt = Jwt::new(b"your-256-bit-secret");
        let token = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        let claims = jwt.verify(token).unwrap();
        assert_eq!(
            claims.get("name").and_then(|n| n.as_str()),
            Some("John Doe")
        );
        assert_eq!(
            Jwt::new(b"other").verify(token),
            Err(JwtError::BadSignature)
        );
    }

    #[test]
    fn round_trips_and_expires() {
        let jwt = Jwt::new(b"secret");
        let token = jwt.sign_identity(&Identity::new("7", "Ada", &["admin"]), 60);
        let claims = jwt.verify(token.as_str()).unwrap();
        assert_eq!(
            identity_from_claims(&claims),
            Some(Identity::new("7", "Ada", &["admin"]))
        );
        let now = crate::time::unix_now();
        assert!(
            jwt.verify_at(token.as_str(), now + 60 + 29).is_ok(),
            "within the leeway"
        );
        assert_eq!(
            jwt.verify_at(token.as_str(), now + 60 + 31),
            Err(JwtError::Expired)
        );

        let early = jwt.sign(&crate::json!({"sub": "1", "nbf": now + 3600}));
        assert_eq!(jwt.verify(early.as_str()), Err(JwtError::NotYetValid));
    }

    #[test]
    fn refuses_tampering() {
        let jwt = Jwt::new(b"secret");
        let token = jwt.sign(&crate::json!({"sub": "1", "roles": ["user"]}));
        let parts: Vec<&str> = token.split('.').collect();

        let forged_payload = base64url_encode(br#"{"sub":"1","roles":["admin"]}"#);
        let forged = format!("{}.{}.{}", parts[0], forged_payload, parts[2]);
        assert_eq!(jwt.verify(forged.as_str()), Err(JwtError::BadSignature));

        let none_header = base64url_encode(br#"{"alg":"none","typ":"JWT"}"#);
        let unsigned = format!("{}.{}.", none_header, parts[1]);
        assert_eq!(jwt.verify(unsigned.as_str()), Err(JwtError::BadAlgorithm));

        let hs512 = base64url_encode(br#"{"alg":"HS512"}"#);
        assert_eq!(
            jwt.verify(format!("{}.{}.{}", hs512, parts[1], parts[2]).as_str()),
            Err(JwtError::BadAlgorithm)
        );

        for bad in ["", "a.b", "a.b.c.d", "!!.!!.!!", "e30.e30"] {
            assert!(jwt.verify(bad).is_err(), "accepted {:?}", bad);
        }
    }

    #[test]
    fn middleware_sets_identity() {
        let jwt = Jwt::new(b"secret");
        let mut app = Engine::new();
        app.with(jwt_auth(jwt.clone()))
            .get("/me", |c: &mut Context| {
                let name = c
                    .identity()
                    .map(|identity| identity.name.clone())
                    .unwrap_or_default();
                c.string(200, name.as_str());
            });
        let client = TestClient::new(app);

        let missing = client.get("/me");
        assert_eq!(missing.status, 401);
        assert_eq!(missing.headers.get("www-authenticate"), Some("Bearer"));

        let token = jwt.sign_identity(&Identity::new("7", "Ada", &[]), 60);
        let ok = client
            .request(crate::Method::Get, "/me")
            .bearer(token.as_str())
            .send();
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body_text(), "Ada");

        let bad = client
            .request(crate::Method::Get, "/me")
            .bearer("x.y.z")
            .send();
        assert_eq!(bad.status, 401);
        let wrong_scheme = client
            .request(crate::Method::Get, "/me")
            .header("Authorization", format!("Basic {}", token).as_str())
            .send();
        assert_eq!(wrong_scheme.status, 401);
    }
}
