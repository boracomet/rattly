//! Calling an application in tests, without a socket.

use crate::engine::{Engine, Service};
use crate::http::{Method, Request, Response};
use crate::json::{ToJson, Value};

/// Sends requests straight to an engine's handlers.
///
/// ```ignore
/// let client = TestClient::new(app);
/// let response = client.get("/ping");
/// assert_eq!(response.status, 200);
/// ```
pub struct TestClient {
    service: Service,
    cookies: std::sync::Mutex<Vec<(String, String)>>,
}

/// A request that a test builds.
pub struct TestRequest<'a> {
    client: &'a TestClient,
    request: Request,
}

impl TestClient {
    pub fn new(engine: Engine) -> TestClient {
        TestClient {
            service: engine.into_service(),
            cookies: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn request(&self, method: Method, target: &str) -> TestRequest<'_> {
        let mut request = Request::new(method, target);
        request.headers.set("Host", "localhost");
        request.remote_addr = "127.0.0.1:40000".to_string();
        TestRequest {
            client: self,
            request,
        }
    }

    pub fn get(&self, target: &str) -> Response {
        self.request(Method::Get, target).send()
    }

    pub fn delete(&self, target: &str) -> Response {
        self.request(Method::Delete, target).send()
    }

    pub fn post_json<T: ToJson>(&self, target: &str, body: T) -> Response {
        self.request(Method::Post, target).json(body).send()
    }

    pub fn put_json<T: ToJson>(&self, target: &str, body: T) -> Response {
        self.request(Method::Put, target).json(body).send()
    }

    pub fn post_form(&self, target: &str, pairs: &[(&str, &str)]) -> Response {
        self.request(Method::Post, target).form(pairs).send()
    }

    /// Forgets the cookies that earlier responses set.
    pub fn clear_cookies(&self) {
        if let Ok(mut cookies) = self.cookies.lock() {
            cookies.clear();
        }
    }

    /// A cookie that an earlier response set, as the client keeps it.
    pub fn cookie(&self, name: &str) -> Option<String> {
        let cookies = self.cookies.lock().ok()?;
        cookies
            .iter()
            .find(|(key, _)| key.as_str() == name)
            .map(|(_, value)| value.clone())
    }

    fn remember(&self, response: &Response) {
        let mut cookies = match self.cookies.lock() {
            Ok(cookies) => cookies,
            Err(_) => return,
        };
        for header in response.headers.get_all("set-cookie") {
            let first = header.split(';').next().unwrap_or("");
            if let Some(at) = first.find('=') {
                let name = first[..at].trim().to_string();
                let value = first[at + 1..].trim().to_string();
                cookies.retain(|(key, _)| *key != name);
                if !value.is_empty() && !header.contains("Max-Age=0") {
                    cookies.push((name, value));
                }
            }
        }
    }
}

impl<'a> TestRequest<'a> {
    pub fn header(mut self, name: &str, value: &str) -> TestRequest<'a> {
        self.request.headers.set(name, value);
        self
    }

    pub fn body(mut self, content_type: &str, body: &[u8]) -> TestRequest<'a> {
        self.request.headers.set("Content-Type", content_type);
        self.request.body = body.to_vec();
        self
    }

    pub fn json<T: ToJson>(self, value: T) -> TestRequest<'a> {
        let text = value.to_json().to_string();
        self.body("application/json", text.as_bytes())
    }

    pub fn form(self, pairs: &[(&str, &str)]) -> TestRequest<'a> {
        let mut values = crate::url::Values::new();
        for (key, value) in pairs {
            values.push(key, value);
        }
        let text = values.encode();
        self.body("application/x-www-form-urlencoded", text.as_bytes())
    }

    pub fn bearer(self, token: &str) -> TestRequest<'a> {
        let value = format!("Bearer {}", token);
        self.header("Authorization", value.as_str())
    }

    /// Sends the request with the cookies that the client keeps.
    pub fn send(mut self) -> Response {
        if !self.request.headers.contains("cookie") {
            if let Ok(cookies) = self.client.cookies.lock() {
                if !cookies.is_empty() {
                    let pairs: Vec<String> = cookies
                        .iter()
                        .map(|(k, v)| format!("{}={}", k, v))
                        .collect();
                    self.request
                        .headers
                        .set("Cookie", pairs.join("; ").as_str());
                }
            }
        }
        let response = self.client.service.handle(self.request);
        self.client.remember(&response);
        response
    }
}

/// Reads a response's body as JSON, for assertions.
pub fn json_of(response: &Response) -> Value {
    crate::json::parse_bytes(response.body.as_slice()).unwrap_or(Value::Null)
}
