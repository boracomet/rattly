//! The context of one request: what a handler reads and writes.

use crate::engine::Shared;
use crate::error::HttpError;
use crate::http::{Method, Request, Response};
use crate::json::{FromJson, ToJson, Value};
use crate::url::Values;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

/// Who made a request, as an authentication middleware found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identity {
    /// A stable id, such as a user's primary key.
    pub id: String,
    /// A name to show.
    pub name: String,
    pub roles: Vec<String>,
}

impl Identity {
    pub fn new(id: &str, name: &str, roles: &[&str]) -> Identity {
        Identity {
            id: id.to_string(),
            name: name.to_string(),
            roles: roles.iter().map(|role| role.to_string()).collect(),
        }
    }

    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|own| own.as_str() == role)
    }
}

/// One request on its way through the handlers of its route.
///
/// Middleware calls [`next`](Context::next) to run the rest of the chain and
/// [`abort`](Context::abort) to stop it, as in Gin.
pub struct Context {
    pub request: Request,
    pub response: Response,
    params: Vec<(String, String)>,
    route: String,
    shared: Arc<Shared>,
    chain: Vec<usize>,
    index: usize,
    aborted: bool,
    query: Option<Values>,
    values: HashMap<String, String>,
    pub(crate) identity: Option<Identity>,
    pub(crate) session: Option<crate::session::Session>,
    pub(crate) form_cache: Option<Values>,
}

impl Context {
    pub(crate) fn new(
        request: Request,
        shared: Arc<Shared>,
        chain: Vec<usize>,
        params: Vec<(String, String)>,
        route: String,
    ) -> Context {
        Context {
            request,
            response: Response::new(200),
            params,
            route,
            shared,
            chain,
            index: 0,
            aborted: false,
            query: None,
            values: HashMap::new(),
            identity: None,
            session: None,
            form_cache: None,
        }
    }

    pub(crate) fn shared(&self) -> &Shared {
        &self.shared
    }

    // -----------------------------------------------------------------------
    // The chain

    /// Runs the handlers after this one. Middleware calls it to wrap the rest
    /// of the request, and does its own work before and after.
    pub fn next(&mut self) {
        let shared = self.shared.clone();
        while self.index < self.chain.len() && !self.aborted {
            let id = self.chain[self.index];
            self.index += 1;
            (shared.handlers[id])(self);
        }
    }

    /// Stops the chain: no handler after this one runs.
    pub fn abort(&mut self) {
        self.aborted = true;
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted
    }

    /// Sends an error as the response and stops the chain. The engine's
    /// error renderer decides between JSON and HTML.
    pub fn fail(&mut self, error: HttpError) {
        let shared = self.shared.clone();
        (shared.error_renderer)(self, &error);
        self.abort();
    }

    /// Shorthand for `fail(HttpError::new(status, message))`.
    pub fn error(&mut self, status: u16, message: &str) {
        self.fail(HttpError::new(status, message));
    }

    // -----------------------------------------------------------------------
    // Reading the request

    pub fn method(&self) -> Method {
        self.request.method
    }

    pub fn path(&self) -> &str {
        self.request.path.as_str()
    }

    /// The pattern of the route that matched, such as `/users/:id`.
    pub fn route(&self) -> &str {
        self.route.as_str()
    }

    /// A path parameter, or `""` if the route has none of that name.
    pub fn param(&self, name: &str) -> &str {
        for (key, value) in self.params.iter() {
            if key.as_str() == name {
                return value.as_str();
            }
        }
        ""
    }

    /// A path parameter parsed as `T`, with a 400 error if it doesn't parse.
    pub fn param_as<T: FromStr>(&self, name: &str) -> Result<T, HttpError> {
        match self.param(name).parse::<T>() {
            Ok(value) => Ok(value),
            Err(_) => Err(HttpError::bad_request(
                format!("invalid path parameter `{}`", name).as_str(),
            )),
        }
    }

    pub fn params(&self) -> &[(String, String)] {
        self.params.as_slice()
    }

    fn query_values(&mut self) -> &Values {
        if self.query.is_none() {
            self.query = Some(Values::parse(self.request.query.as_str()));
        }
        match &self.query {
            Some(values) => values,
            None => unreachable!(),
        }
    }

    /// A query parameter.
    pub fn query(&mut self, name: &str) -> Option<String> {
        self.query_values().get(name).map(|value| value.to_string())
    }

    /// A query parameter, or `default` if it is missing.
    pub fn query_or(&mut self, name: &str, default: &str) -> String {
        self.query(name).unwrap_or_else(|| default.to_string())
    }

    /// A query parameter parsed as `T`: `None` if missing, a 400 error if bad.
    pub fn query_as<T: FromStr>(&mut self, name: &str) -> Result<Option<T>, HttpError> {
        match self.query(name) {
            None => Ok(None),
            Some(text) => match text.as_str().parse::<T>() {
                Ok(value) => Ok(Some(value)),
                Err(_) => Err(HttpError::bad_request(
                    format!("invalid query parameter `{}`", name).as_str(),
                )),
            },
        }
    }

    /// Every value of a repeated query parameter, as `?tag=a&tag=b`.
    pub fn query_all(&mut self, name: &str) -> Vec<String> {
        self.query_values()
            .get_all(name)
            .iter()
            .map(|value| value.to_string())
            .collect()
    }

    /// All query parameters.
    pub fn query_map(&mut self) -> Values {
        self.query_values().clone()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.request.headers.get(name)
    }

    pub fn body(&self) -> &[u8] {
        self.request.body.as_slice()
    }

    /// The body as text, with a 400 error if it isn't UTF-8.
    pub fn body_text(&self) -> Result<String, HttpError> {
        match String::from_utf8(self.request.body.clone()) {
            Ok(text) => Ok(text),
            Err(_) => Err(HttpError::bad_request("the body is not UTF-8")),
        }
    }

    /// The body parsed as JSON.
    pub fn json_body(&self) -> Result<Value, HttpError> {
        if self.request.body.is_empty() {
            return Err(HttpError::bad_request("expected a JSON body"));
        }
        let kind = self.request.content_type();
        if !kind.is_empty()
            && kind.as_str() != "application/json"
            && !kind.as_str().ends_with("+json")
        {
            return Err(HttpError::new(
                415,
                "expected Content-Type: application/json",
            ));
        }
        crate::json::parse_bytes(self.request.body.as_slice()).map_err(HttpError::from)
    }

    /// The body parsed as JSON and converted to `T`. A missing or wrongly
    /// typed field gives a 422 error that names it.
    pub fn bind_json<T: FromJson>(&self) -> Result<T, HttpError> {
        let value = self.json_body()?;
        T::from_json(&value).map_err(HttpError::from)
    }

    /// The client's address, without the port. With `trust_proxy` on in the
    /// engine's config, it is the first address in `X-Forwarded-For`.
    pub fn client_ip(&self) -> String {
        if self.shared.config.trust_proxy {
            if let Some(forwarded) = self.request.headers.get("x-forwarded-for") {
                if let Some(first) = forwarded.split(',').next() {
                    let first = first.trim();
                    if !first.is_empty() {
                        return first.to_string();
                    }
                }
            }
            if let Some(real) = self.request.headers.get("x-real-ip") {
                return real.trim().to_string();
            }
        }
        let address = self.request.remote_addr.as_str();
        if let Some(rest) = address.strip_prefix('[') {
            if let Some(end) = rest.find(']') {
                return rest[..end].to_string();
            }
        }
        match address.rfind(':') {
            Some(at) => address[..at].to_string(),
            None => address.to_string(),
        }
    }

    /// Whether the client prefers HTML to JSON, by its `Accept` header.
    pub fn wants_html(&self) -> bool {
        let accept = self.request.headers.get("accept").unwrap_or("");
        accept.contains("text/html")
    }

    // -----------------------------------------------------------------------
    // Values that middleware passes to handlers

    pub fn set(&mut self, key: &str, value: &str) {
        self.values.insert(key.to_string(), value.to_string());
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(|value| value.as_str())
    }

    /// The identity that an authentication middleware set, if any.
    pub fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    pub fn set_identity(&mut self, identity: Identity) {
        self.identity = Some(identity);
    }

    pub fn clear_identity(&mut self) {
        self.identity = None;
    }

    /// The identity, or a 401 error for an anonymous request.
    pub fn require_identity(&self) -> Result<Identity, HttpError> {
        match &self.identity {
            Some(identity) => Ok(identity.clone()),
            None => Err(HttpError::unauthorized("authentication required")),
        }
    }

    // -----------------------------------------------------------------------
    // Writing the response

    pub fn status(&mut self, status: u16) {
        self.response.status = status;
    }

    pub fn set_header(&mut self, name: &str, value: &str) {
        self.response.headers.set(name, value);
    }

    /// Sends bytes with a content type.
    pub fn data(&mut self, status: u16, content_type: &str, body: Vec<u8>) {
        self.response.status = status;
        self.response.headers.set("Content-Type", content_type);
        self.response.body = body;
    }

    /// Sends plain text.
    pub fn string(&mut self, status: u16, text: &str) {
        self.data(
            status,
            "text/plain; charset=utf-8",
            text.as_bytes().to_vec(),
        );
    }

    /// Sends HTML.
    pub fn html(&mut self, status: u16, html: &str) {
        self.data(status, "text/html; charset=utf-8", html.as_bytes().to_vec());
    }

    /// Sends a value as JSON.
    pub fn json<T: ToJson>(&mut self, status: u16, value: T) {
        let text = value.to_json().to_string();
        self.data(status, "application/json; charset=utf-8", text.into_bytes());
    }

    /// Sends a value as indented JSON.
    pub fn json_pretty<T: ToJson>(&mut self, status: u16, value: T) {
        let text = value.to_json().to_string_pretty();
        self.data(status, "application/json; charset=utf-8", text.into_bytes());
    }

    /// Sends a status with no body.
    pub fn no_content(&mut self) {
        self.response.status = 204;
        self.response.body.clear();
    }

    /// Redirects, usually with 302, 303 (after a form) or 301.
    pub fn redirect(&mut self, status: u16, location: &str) {
        self.response.status = status;
        self.response.headers.set("Location", location);
        self.response.body.clear();
    }
}
