//! Reading HTTP/1.1 requests from a byte stream.
//!
//! The parser is strict and bounded: the head, the number of headers and the
//! body each have a limit, and a request that breaks one gets the matching
//! status code instead of a partial parse.

use super::{Headers, Method, Request};
use std::io::Read;

/// Limits on what one request may hold.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The request line and headers, in bytes.
    pub max_head: usize,
    pub max_headers: usize,
    /// The decoded body, in bytes.
    pub max_body: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_head: 16 * 1024,
            max_headers: 100,
            max_body: 10 * 1024 * 1024,
        }
    }
}

/// Why a request could not be read.
#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The peer closed the connection before sending a request.
    Closed,
    /// Reading failed or timed out.
    Io(String),
    BadRequest(&'static str),
    UnknownMethod,
    UriTooLong,
    HeadTooLarge,
    PayloadTooLarge,
    VersionNotSupported,
}

impl ParseError {
    /// The status code to answer with, or `None` when no answer can be sent.
    pub fn status(&self) -> Option<u16> {
        match self {
            ParseError::Closed | ParseError::Io(_) => None,
            ParseError::BadRequest(_) => Some(400),
            ParseError::UnknownMethod => Some(501),
            ParseError::UriTooLong => Some(414),
            ParseError::HeadTooLarge => Some(431),
            ParseError::PayloadTooLarge => Some(413),
            ParseError::VersionNotSupported => Some(505),
        }
    }
}

/// A buffered reader over one connection. It keeps bytes that arrived after
/// a request, so pipelined requests on a kept-alive connection are not lost.
pub struct Connection<R: Read> {
    stream: R,
    buffer: Vec<u8>,
    start: usize,
}

impl<R: Read> Connection<R> {
    pub fn new(stream: R) -> Connection<R> {
        Connection {
            stream,
            buffer: Vec::new(),
            start: 0,
        }
    }

    pub fn get_mut(&mut self) -> &mut R {
        &mut self.stream
    }

    fn pending(&self) -> &[u8] {
        &self.buffer.as_slice()[self.start..]
    }

    /// Reads more bytes into the buffer. Returns how many arrived.
    fn fill(&mut self) -> Result<usize, ParseError> {
        if self.start > 0 && self.start == self.buffer.len() {
            self.buffer.clear();
            self.start = 0;
        }
        let mut chunk = [0u8; 8192];
        match self.stream.read(&mut chunk) {
            Ok(count) => {
                self.buffer.extend_from_slice(&chunk[..count]);
                Ok(count)
            }
            Err(error) => Err(ParseError::Io(error.to_string())),
        }
    }

    fn consume(&mut self, count: usize) {
        self.start += count;
        if self.start == self.buffer.len() {
            self.buffer.clear();
            self.start = 0;
        }
    }

    /// Reads the request line and headers. The body is read by `read_body`.
    pub fn read_head(&mut self, limits: &Limits) -> Result<Request, ParseError> {
        // Skip empty lines between pipelined requests, as RFC 9112 allows.
        loop {
            let pending = self.pending();
            if pending.starts_with(b"\r\n") {
                self.consume(2);
            } else if pending.starts_with(b"\n") {
                self.consume(1);
            } else {
                break;
            }
        }
        let end = loop {
            if let Some(end) = find_head_end(self.pending()) {
                break end;
            }
            if self.pending().len() > limits.max_head {
                return Err(ParseError::HeadTooLarge);
            }
            let count = self.fill()?;
            if count == 0 {
                return if self.pending().is_empty() {
                    Err(ParseError::Closed)
                } else {
                    Err(ParseError::BadRequest(
                        "the connection closed inside the head",
                    ))
                };
            }
        };
        if end > limits.max_head {
            return Err(ParseError::HeadTooLarge);
        }
        let head = self.pending()[..end].to_vec();
        self.consume(end);
        parse_head(head.as_slice(), limits)
    }

    /// Reads the body that the head announced, decoding chunks.
    pub fn read_body(&mut self, request: &Request, limits: &Limits) -> Result<Vec<u8>, ParseError> {
        let chunked = match request.headers.get("transfer-encoding") {
            Some(value) => {
                if value.trim().eq_ignore_ascii_case("chunked") {
                    true
                } else {
                    return Err(ParseError::BadRequest("unsupported transfer encoding"));
                }
            }
            None => false,
        };
        if chunked {
            if request.headers.contains("content-length") {
                return Err(ParseError::BadRequest("both a length and chunks"));
            }
            return self.read_chunked(limits);
        }
        let lengths = request.headers.get_all("content-length");
        if lengths.is_empty() {
            return Ok(Vec::new());
        }
        let length = parse_length(lengths[0])?;
        for other in lengths.iter() {
            if parse_length(other)? != length {
                return Err(ParseError::BadRequest("conflicting lengths"));
            }
        }
        if length > limits.max_body {
            return Err(ParseError::PayloadTooLarge);
        }
        self.read_exact_body(length)
    }

    fn read_exact_body(&mut self, length: usize) -> Result<Vec<u8>, ParseError> {
        while self.pending().len() < length {
            if self.fill()? == 0 {
                return Err(ParseError::BadRequest("the body ended early"));
            }
        }
        let body = self.pending()[..length].to_vec();
        self.consume(length);
        Ok(body)
    }

    fn read_line(&mut self, limit: usize) -> Result<Vec<u8>, ParseError> {
        loop {
            if let Some(at) = self.pending().iter().position(|byte| *byte == b'\n') {
                let mut line = self.pending()[..at].to_vec();
                self.consume(at + 1);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(line);
            }
            if self.pending().len() > limit {
                return Err(ParseError::BadRequest("a chunk line is too long"));
            }
            if self.fill()? == 0 {
                return Err(ParseError::BadRequest("the body ended early"));
            }
        }
    }

    fn read_chunked(&mut self, limits: &Limits) -> Result<Vec<u8>, ParseError> {
        let mut body = Vec::new();
        loop {
            let line = self.read_line(1024)?;
            let text = String::from_utf8_lossy(line.as_slice()).into_owned();
            let size_text = match text.as_str().find(';') {
                Some(at) => &text.as_str()[..at],
                None => text.as_str(),
            };
            let size = match usize::from_str_radix(size_text.trim(), 16) {
                Ok(size) => size,
                Err(_) => return Err(ParseError::BadRequest("a bad chunk size")),
            };
            if size == 0 {
                // Trailers are read and dropped.
                loop {
                    let trailer = self.read_line(limits.max_head)?;
                    if trailer.is_empty() {
                        return Ok(body);
                    }
                }
            }
            if size > limits.max_body || body.len() + size > limits.max_body {
                return Err(ParseError::PayloadTooLarge);
            }
            let chunk = self.read_exact_body(size)?;
            body.extend_from_slice(chunk.as_slice());
            let end = self.read_line(2)?;
            if !end.is_empty() {
                return Err(ParseError::BadRequest("a chunk is longer than its size"));
            }
        }
    }
}

fn parse_length(text: &str) -> Result<usize, ParseError> {
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ParseError::BadRequest("a bad content length"));
    }
    match trimmed.parse::<usize>() {
        Ok(length) => Ok(length),
        Err(_) => Err(ParseError::PayloadTooLarge),
    }
}

/// The index just past the blank line that ends a head.
fn find_head_end(bytes: &[u8]) -> Option<usize> {
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\n' {
            if index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                return Some(index + 2);
            }
            if index + 2 < bytes.len() && bytes[index + 1] == b'\r' && bytes[index + 2] == b'\n' {
                return Some(index + 3);
            }
        }
        index += 1;
    }
    None
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

/// Parses a request line and its headers, which end with a blank line.
pub fn parse_head(head: &[u8], limits: &Limits) -> Result<Request, ParseError> {
    let text = match std::str::from_utf8(head) {
        Ok(text) => text,
        Err(_) => return Err(ParseError::BadRequest("the head is not UTF-8")),
    };
    let mut lines = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split(' ');
    let method_text = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("");
    if parts.next().is_some() || method_text.is_empty() || target.is_empty() {
        return Err(ParseError::BadRequest("a bad request line"));
    }
    if !method_text.bytes().all(is_token_byte) {
        return Err(ParseError::BadRequest("a bad method"));
    }
    let method = match Method::parse(method_text) {
        Some(method) => method,
        None => return Err(ParseError::UnknownMethod),
    };
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return if version.starts_with("HTTP/") {
            Err(ParseError::VersionNotSupported)
        } else {
            Err(ParseError::BadRequest("a bad version"))
        };
    }
    if target.len() > 8 * 1024 {
        return Err(ParseError::UriTooLong);
    }
    if !target.starts_with('/') {
        // Absolute and authority forms are for proxies, which this is not.
        return Err(ParseError::BadRequest("the target must start with /"));
    }
    let (raw_path, query) = match target.find('?') {
        Some(at) => (&target[..at], &target[at + 1..]),
        None => (target, ""),
    };
    let raw_path = match raw_path.find('#') {
        Some(at) => &raw_path[..at],
        None => raw_path,
    };
    let path = match crate::url::decode_path(raw_path) {
        Some(path) => path,
        None => return Err(ParseError::BadRequest("a bad percent escape in the path")),
    };

    let mut headers = Headers::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(ParseError::BadRequest("folded headers are obsolete"));
        }
        let colon = match line.find(':') {
            Some(colon) => colon,
            None => return Err(ParseError::BadRequest("a header with no colon")),
        };
        let name = &line[..colon];
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Err(ParseError::BadRequest("a bad header name"));
        }
        let value = line[colon + 1..].trim_matches(|c| c == ' ' || c == '\t');
        if value.bytes().any(|byte| byte == 0 || byte == b'\r') {
            return Err(ParseError::BadRequest("a bad header value"));
        }
        headers.append(name, value);
        if headers.len() > limits.max_headers {
            return Err(ParseError::HeadTooLarge);
        }
    }
    if version == "HTTP/1.1" && !headers.contains("host") {
        return Err(ParseError::BadRequest("HTTP/1.1 needs a Host header"));
    }
    Ok(Request {
        method,
        path,
        query: query.to_string(),
        version: version.to_string(),
        headers,
        body: Vec::new(),
        remote_addr: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(raw: &[u8]) -> Result<Request, ParseError> {
        let limits = Limits::default();
        let mut connection = Connection::new(raw);
        let mut request = connection.read_head(&limits)?;
        request.body = connection.read_body(&request, &limits)?;
        Ok(request)
    }

    #[test]
    fn simple_get() {
        let request =
            read_all(b"GET /users/7?sort=name HTTP/1.1\r\nHost: x\r\nAccept: */*\r\n\r\n").unwrap();
        assert_eq!(request.method, Method::Get);
        assert_eq!(request.path, "/users/7");
        assert_eq!(request.query, "sort=name");
        assert_eq!(request.headers.get("accept"), Some("*/*"));
    }

    #[test]
    fn body_by_length() {
        let request =
            read_all(b"POST /p HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello").unwrap();
        assert_eq!(request.body, b"hello".to_vec());
    }

    #[test]
    fn chunked_body() {
        let raw = b"POST /p HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\nX-Trailer: y\r\n\r\n";
        let request = read_all(raw).unwrap();
        assert_eq!(request.body, b"Wikipedia".to_vec());
    }

    #[test]
    fn pipelined_requests() {
        let raw: &[u8] = b"GET /a HTTP/1.1\r\nHost: x\r\n\r\nGET /b HTTP/1.1\r\nHost: x\r\n\r\n";
        let limits = Limits::default();
        let mut connection = Connection::new(raw);
        assert_eq!(connection.read_head(&limits).unwrap().path, "/a");
        assert_eq!(connection.read_head(&limits).unwrap().path, "/b");
        assert_eq!(
            connection.read_head(&limits).unwrap_err(),
            ParseError::Closed
        );
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(
            read_all(b"GET / HTTP/1.1\r\n\r\n").unwrap_err().status(),
            Some(400)
        );
        assert_eq!(
            read_all(b"BREW / HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap_err()
                .status(),
            Some(501)
        );
        assert_eq!(
            read_all(b"GET / HTTP/2.0\r\nHost: x\r\n\r\n")
                .unwrap_err()
                .status(),
            Some(505)
        );
        assert_eq!(
            read_all(b"GET http://x/ HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap_err()
                .status(),
            Some(400)
        );
        assert_eq!(
            read_all(
                b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab"
            )
            .unwrap_err()
            .status(),
            Some(400)
        );
        assert_eq!(
            read_all(b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 99999999999\r\n\r\n")
                .unwrap_err()
                .status(),
            Some(413)
        );
        assert_eq!(
            read_all(b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n")
                .unwrap_err()
                .status(),
            Some(400)
        );
    }

    #[test]
    fn head_limit() {
        let mut raw = b"GET / HTTP/1.1\r\nHost: x\r\nX-Big: ".to_vec();
        raw.extend(std::iter::repeat(b'a').take(20_000));
        raw.extend_from_slice(b"\r\n\r\n");
        assert_eq!(
            read_all(raw.as_slice()).unwrap_err(),
            ParseError::HeadTooLarge
        );
    }
}
