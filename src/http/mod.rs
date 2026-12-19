//! HTTP/1.1 types: methods, headers, requests and responses.

pub mod parse;
pub mod status;

pub use status::status_text;

use std::fmt;

/// An HTTP request method.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
    Options,
}

impl Method {
    pub const ALL: [Method; 7] = [
        Method::Get,
        Method::Head,
        Method::Post,
        Method::Put,
        Method::Patch,
        Method::Delete,
        Method::Options,
    ];

    pub fn parse(text: &str) -> Option<Method> {
        match text {
            "GET" => Some(Method::Get),
            "HEAD" => Some(Method::Head),
            "POST" => Some(Method::Post),
            "PUT" => Some(Method::Put),
            "PATCH" => Some(Method::Patch),
            "DELETE" => Some(Method::Delete),
            "OPTIONS" => Some(Method::Options),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
            Method::Options => "OPTIONS",
        }
    }

    /// Whether a request with this method is expected to change state.
    pub fn is_unsafe(&self) -> bool {
        matches!(
            self,
            Method::Post | Method::Put | Method::Patch | Method::Delete
        )
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An ordered list of headers. Names compare case-insensitively.
#[derive(Clone, Debug, Default)]
pub struct Headers {
    entries: Vec<(String, String)>,
}

impl Headers {
    pub fn new() -> Headers {
        Headers {
            entries: Vec::new(),
        }
    }

    /// The first value of a header.
    pub fn get(&self, name: &str) -> Option<&str> {
        for (key, value) in self.entries.iter() {
            if key.as_str().eq_ignore_ascii_case(name) {
                return Some(value.as_str());
            }
        }
        None
    }

    /// Every value of a header, in order.
    pub fn get_all(&self, name: &str) -> Vec<&str> {
        let mut found = Vec::new();
        for (key, value) in self.entries.iter() {
            if key.as_str().eq_ignore_ascii_case(name) {
                found.push(value.as_str());
            }
        }
        found
    }

    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Replaces every value of a header with this one.
    pub fn set(&mut self, name: &str, value: &str) {
        self.remove(name);
        self.entries.push((name.to_string(), value.to_string()));
    }

    /// Adds a value, keeping any others, as `Set-Cookie` needs.
    pub fn append(&mut self, name: &str, value: &str) {
        self.entries.push((name.to_string(), value.to_string()));
    }

    pub fn remove(&mut self, name: &str) {
        self.entries
            .retain(|(key, _)| !key.as_str().eq_ignore_ascii_case(name));
    }

    pub fn iter(&self) -> std::slice::Iter<'_, (String, String)> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// A parsed request.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: Method,
    /// The path, percent-decoded, without the query.
    pub path: String,
    /// The raw query string, without the `?`.
    pub query: String,
    /// `HTTP/1.0` or `HTTP/1.1`.
    pub version: String,
    pub headers: Headers,
    pub body: Vec<u8>,
    /// The peer's address, such as `127.0.0.1:52144`, when known.
    pub remote_addr: String,
}

impl Request {
    /// A request with no headers or body, as tests and the test client build.
    pub fn new(method: Method, target: &str) -> Request {
        let (path, query) = match target.find('?') {
            Some(at) => (&target[..at], &target[at + 1..]),
            None => (target, ""),
        };
        Request {
            method,
            path: crate::url::decode_path(path).unwrap_or_else(|| path.to_string()),
            query: query.to_string(),
            version: "HTTP/1.1".to_string(),
            headers: Headers::new(),
            body: Vec::new(),
            remote_addr: String::new(),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }

    /// Whether the connection should stay open after this request.
    pub fn keep_alive(&self) -> bool {
        let connection = self.headers.get("connection").unwrap_or("");
        if self.version.as_str() == "HTTP/1.0" {
            connection.eq_ignore_ascii_case("keep-alive")
        } else {
            !connection.eq_ignore_ascii_case("close")
        }
    }

    /// The media type of the body, lowercased, without parameters.
    pub fn content_type(&self) -> String {
        let value = self.headers.get("content-type").unwrap_or("");
        let main = match value.find(';') {
            Some(at) => &value[..at],
            None => value,
        };
        main.trim().to_ascii_lowercase()
    }
}

/// A response that a handler builds.
#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}

impl Default for Response {
    fn default() -> Response {
        Response::new(200)
    }
}

impl Response {
    pub fn new(status: u16) -> Response {
        Response {
            status,
            headers: Headers::new(),
            body: Vec::new(),
        }
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(self.body.as_slice()).into_owned()
    }

    /// Writes the status line, the headers and the body.
    ///
    /// `include_body` is false for `HEAD`, whose response keeps the length of
    /// the body that a `GET` would have had.
    pub fn to_bytes(&self, keep_alive: bool, include_body: bool) -> Vec<u8> {
        let mut head = String::new();
        head.push_str("HTTP/1.1 ");
        head.push_str(self.status.to_string().as_str());
        head.push(' ');
        head.push_str(status_text(self.status));
        head.push_str("\r\n");
        for (name, value) in self.headers.iter() {
            if name.as_str().eq_ignore_ascii_case("content-length")
                || name.as_str().eq_ignore_ascii_case("connection")
            {
                continue;
            }
            head.push_str(name.as_str());
            head.push_str(": ");
            head.push_str(value.as_str());
            head.push_str("\r\n");
        }
        let no_body =
            self.status == 204 || self.status == 304 || (self.status >= 100 && self.status < 200);
        if !no_body {
            head.push_str("Content-Length: ");
            head.push_str(self.body.len().to_string().as_str());
            head.push_str("\r\n");
        }
        head.push_str(if keep_alive {
            "Connection: keep-alive\r\n"
        } else {
            "Connection: close\r\n"
        });
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        if include_body && !no_body {
            bytes.extend_from_slice(self.body.as_slice());
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_ignore_case() {
        let mut headers = Headers::new();
        headers.set("Content-Type", "text/plain");
        assert_eq!(headers.get("content-type"), Some("text/plain"));
        headers.set("CONTENT-TYPE", "text/html");
        assert_eq!(headers.len(), 1);
        headers.append("Set-Cookie", "a=1");
        headers.append("Set-Cookie", "b=2");
        assert_eq!(headers.get_all("set-cookie"), vec!["a=1", "b=2"]);
    }

    #[test]
    fn response_bytes() {
        let mut response = Response::new(200);
        response.headers.set("Content-Type", "text/plain");
        response.body = b"hi".to_vec();
        let text = String::from_utf8(response.to_bytes(false, true)).unwrap();
        assert_eq!(
            text,
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi"
        );
        let head = String::from_utf8(response.to_bytes(true, false)).unwrap();
        assert!(head.ends_with("Content-Length: 2\r\nConnection: keep-alive\r\n\r\n"));
    }

    #[test]
    fn request_target_splits_query() {
        let request = Request::new(Method::Get, "/a%20b?x=1&y=2");
        assert_eq!(request.path, "/a b");
        assert_eq!(request.query, "x=1&y=2");
        assert!(request.keep_alive());
    }
}
