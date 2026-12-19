//! Reading request cookies and setting response cookies.

use crate::context::Context;

/// The `SameSite` attribute of a cookie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    Strict,
    Lax,
    None,
}

/// A cookie to set on the response.
///
/// It is `HttpOnly` and `SameSite=Lax` by default, which suits a session.
/// Turn `secure` on when the site is served over HTTPS.
#[derive(Clone, Debug, PartialEq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub path: String,
    pub domain: Option<String>,
    /// Seconds until it expires. `None` makes a session cookie, and `Some(0)`
    /// deletes it.
    pub max_age: Option<u64>,
    pub http_only: bool,
    pub secure: bool,
    pub same_site: SameSite,
}

impl Cookie {
    pub fn new(name: &str, value: &str) -> Cookie {
        Cookie {
            name: name.to_string(),
            value: value.to_string(),
            path: "/".to_string(),
            domain: None,
            max_age: None,
            http_only: true,
            secure: false,
            same_site: SameSite::Lax,
        }
    }

    /// A cookie that tells the browser to delete one of this name.
    pub fn removal(name: &str) -> Cookie {
        let mut cookie = Cookie::new(name, "");
        cookie.max_age = Some(0);
        cookie
    }

    pub fn max_age(mut self, seconds: u64) -> Cookie {
        self.max_age = Some(seconds);
        self
    }

    pub fn secure(mut self, secure: bool) -> Cookie {
        self.secure = secure;
        self
    }

    pub fn http_only(mut self, http_only: bool) -> Cookie {
        self.http_only = http_only;
        self
    }

    pub fn same_site(mut self, same_site: SameSite) -> Cookie {
        self.same_site = same_site;
        self
    }

    pub fn path(mut self, path: &str) -> Cookie {
        self.path = path.to_string();
        self
    }

    /// The `Set-Cookie` header's value.
    pub fn to_header(&self) -> String {
        let mut out = format!("{}={}", self.name, self.value);
        if !self.path.is_empty() {
            out.push_str("; Path=");
            out.push_str(self.path.as_str());
        }
        if let Some(domain) = &self.domain {
            out.push_str("; Domain=");
            out.push_str(domain.as_str());
        }
        if let Some(seconds) = self.max_age {
            out.push_str(format!("; Max-Age={}", seconds).as_str());
            let expires = if seconds == 0 {
                0
            } else {
                crate::time::unix_now() + seconds
            };
            out.push_str("; Expires=");
            out.push_str(crate::time::http_date(expires).as_str());
        }
        if self.http_only {
            out.push_str("; HttpOnly");
        }
        // A browser accepts SameSite=None only on a secure cookie.
        if self.secure || self.same_site == SameSite::None {
            out.push_str("; Secure");
        }
        out.push_str(match self.same_site {
            SameSite::Strict => "; SameSite=Strict",
            SameSite::Lax => "; SameSite=Lax",
            SameSite::None => "; SameSite=None",
        });
        out
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn valid_value(value: &str) -> bool {
    value.bytes().all(|byte| {
        byte > 0x20 && byte < 0x7f && byte != b'"' && byte != b',' && byte != b';' && byte != b'\\'
    })
}

/// Parses a `Cookie` header into pairs.
pub fn parse_cookie_header(header: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in header.split(';') {
        let part = part.trim();
        if let Some(at) = part.find('=') {
            let name = part[..at].trim();
            let mut value = part[at + 1..].trim();
            if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
                value = &value[1..value.len() - 1];
            }
            if valid_name(name) {
                out.push((name.to_string(), value.to_string()));
            }
        }
    }
    out
}

impl Context {
    /// A cookie that the request sent.
    pub fn cookie(&self, name: &str) -> Option<String> {
        for header in self.request.headers.get_all("cookie") {
            for (key, value) in parse_cookie_header(header) {
                if key.as_str() == name {
                    return Some(value);
                }
            }
        }
        None
    }

    /// Adds a `Set-Cookie` header. It panics on a name or a value that a
    /// cookie can't hold, which is a mistake in the program. Encode such a
    /// value first, as `url::encode_component` or base64url does.
    pub fn set_cookie(&mut self, cookie: Cookie) {
        if !valid_name(cookie.name.as_str()) || !valid_value(cookie.value.as_str()) {
            panic!(
                "rattle-web: cookie {:?} has a name or a value that needs encoding",
                cookie.name
            );
        }
        self.response
            .headers
            .append("Set-Cookie", cookie.to_header().as_str());
    }

    /// Tells the browser to delete a cookie.
    pub fn remove_cookie(&mut self, name: &str) {
        self.set_cookie(Cookie::removal(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cookies() {
        let pairs = parse_cookie_header("a=1; b=\"two\";  c = 3 ; bad name=x; d=");
        let names: Vec<&str> = pairs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["a", "b", "c", "d"]);
        assert_eq!(pairs[1].1, "two");
    }

    #[test]
    fn writes_set_cookie() {
        let header = Cookie::new("sid", "abc").to_header();
        assert_eq!(header, "sid=abc; Path=/; HttpOnly; SameSite=Lax");
        let removal = Cookie::removal("sid").to_header();
        assert!(removal.contains("Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT"));
    }
}
