//! The engine: routes, middleware and the server.

use crate::context::Context;
use crate::error::{HttpError, Outcome};
use crate::http::parse::{Connection, Limits, ParseError};
use crate::http::{Method, Request, Response};
use crate::router::{join_paths, Router};
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A boxed handler or middleware.
pub type Handler = Box<dyn Fn(&mut Context) + Send + Sync>;

type ErrorRenderer = Box<dyn Fn(&mut Context, &HttpError) + Send + Sync>;

/// Settings for the server.
#[derive(Clone, Debug)]
pub struct Config {
    /// The largest body accepted, in bytes. Default 10 MiB.
    pub max_body: usize,
    /// The largest request line and headers, in bytes. Default 16 KiB.
    pub max_head: usize,
    /// How long to wait for a request on an idle connection.
    pub read_timeout: Duration,
    pub write_timeout: Duration,
    /// Connections served at once. Others get a 503.
    pub max_connections: usize,
    /// Requests served on one kept-alive connection before it closes.
    pub max_requests_per_connection: usize,
    /// Whether to believe `X-Forwarded-For` and `X-Real-IP`. Turn it on
    /// only behind a reverse proxy that sets them.
    pub trust_proxy: bool,
    /// Whether `run` prints the routes as it starts.
    pub print_routes: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            max_body: 10 * 1024 * 1024,
            max_head: 16 * 1024,
            read_timeout: Duration::from_secs(30),
            write_timeout: Duration::from_secs(30),
            max_connections: 1024,
            max_requests_per_connection: 1000,
            trust_proxy: false,
            print_routes: true,
        }
    }
}

/// What every request shares once the server runs.
pub struct Shared {
    pub(crate) handlers: Vec<Handler>,
    pub(crate) router: Router,
    pub(crate) globals: Vec<usize>,
    pub(crate) error_renderer: ErrorRenderer,
    pub(crate) config: Config,
    pub(crate) templates: Option<crate::template::Templates>,
}

const NOT_FOUND: usize = 0;
const METHOD_NOT_ALLOWED: usize = 1;
const AUTO_OPTIONS: usize = 2;

fn boxed<F, R>(handler: F) -> Handler
where
    F: Fn(&mut Context) -> R + Send + Sync + 'static,
    R: Outcome,
{
    Box::new(move |context: &mut Context| {
        let outcome = handler(context);
        outcome.apply(context);
    })
}

/// The default error page: JSON, or a small HTML page for browsers.
pub fn default_error_renderer(context: &mut Context, error: &HttpError) {
    if context.wants_html() {
        let title = format!(
            "{} {}",
            error.status,
            crate::http::status_text(error.status)
        );
        let page = format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
             <style>body{{font-family:system-ui,sans-serif;max-width:40rem;margin:4rem auto;padding:0 1rem;color:#222}}\
             h1{{font-size:1.5rem}}p{{color:#555}}</style></head>\
             <body><h1>{title}</h1><p>{message}</p></body></html>",
            title = crate::template::escape_html(title.as_str()),
            message = crate::template::escape_html(error.message.as_str()),
        );
        context.html(error.status, page.as_str());
    } else {
        context.json(error.status, error.to_json());
    }
}

/// The application: its routes, middleware and settings.
///
/// ```ignore
/// use rattle_web::prelude::*;
///
/// fn main() {
///     let mut app = Engine::default();
///     app.get("/ping", |c: &mut Context| c.json(200, json!({"message": "pong"})));
///     app.run("0.0.0.0:8080").unwrap();
/// }
/// ```
pub struct Engine {
    shared: Shared,
}

impl Default for Engine {
    /// An engine with the logger middleware.
    fn default() -> Engine {
        let mut engine = Engine::new();
        engine.use_middleware(crate::middleware::logger());
        engine
    }
}

impl Engine {
    /// An engine with no middleware.
    pub fn new() -> Engine {
        let mut handlers: Vec<Handler> = Vec::new();
        handlers.push(boxed(|c: &mut Context| {
            c.fail(HttpError::not_found("not found"))
        }));
        handlers.push(boxed(|c: &mut Context| {
            let allow = allow_header(c);
            c.set_header("Allow", allow.as_str());
            c.fail(HttpError::new(405, "method not allowed"));
        }));
        handlers.push(boxed(|c: &mut Context| {
            let allow = allow_header(c);
            c.set_header("Allow", allow.as_str());
            c.no_content();
        }));
        Engine {
            shared: Shared {
                handlers,
                router: Router::new(),
                globals: Vec::new(),
                error_renderer: Box::new(default_error_renderer),
                config: Config::default(),
                templates: None,
            },
        }
    }

    pub fn config(&self) -> &Config {
        &self.shared.config
    }

    pub fn config_mut(&mut self) -> &mut Config {
        &mut self.shared.config
    }

    pub(crate) fn register(&mut self, handler: Handler) -> usize {
        self.shared.handlers.push(handler);
        self.shared.handlers.len() - 1
    }

    /// Adds middleware that runs for every request, including those that
    /// match no route. It runs in the order it was added.
    pub fn use_middleware<F, R>(&mut self, middleware: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
    {
        let id = self.register(boxed(middleware));
        self.shared.globals.push(id);
    }

    /// Replaces the handler for requests that match no route.
    pub fn not_found<F, R>(&mut self, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
    {
        self.shared.handlers[NOT_FOUND] = boxed(handler);
    }

    /// Replaces how errors become responses.
    pub fn error_renderer<F>(&mut self, renderer: F)
    where
        F: Fn(&mut Context, &HttpError) + Send + Sync + 'static,
    {
        self.shared.error_renderer = Box::new(renderer);
    }

    /// Sets the templates that `Context::render` uses.
    pub fn templates(&mut self, templates: crate::template::Templates) {
        self.shared.templates = Some(templates);
    }

    /// A group of routes under a prefix, with middleware of its own.
    pub fn group(&mut self, prefix: &str) -> Group<'_> {
        Group {
            engine: self,
            prefix: join_paths("", prefix),
            middleware: Vec::new(),
        }
    }

    /// A group with no prefix and one middleware, for a guarded route:
    /// `app.with(require_role("admin")).get("/admin", dashboard)`.
    pub fn with<F, R>(&mut self, middleware: F) -> Group<'_>
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
    {
        let mut group = self.group("/");
        group.use_middleware(middleware);
        group
    }

    /// Every route, as `(method, pattern)`.
    pub fn routes(&self) -> Vec<(Method, String)> {
        self.shared.router.routes()
    }

    /// Freezes the routes into a service that can answer requests, as the
    /// server and tests do.
    pub fn into_service(self) -> Service {
        Service {
            shared: Arc::new(self.shared),
        }
    }

    /// Serves on an address such as `0.0.0.0:8080`, until the process ends.
    pub fn run(self, address: &str) -> std::io::Result<()> {
        let print_routes = self.shared.config.print_routes;
        if print_routes {
            for (method, pattern) in self.routes() {
                println!("[rattle-web] {:<7} {}", method.as_str(), pattern);
            }
        }
        let listener = TcpListener::bind(address)?;
        println!("[rattle-web] listening on http://{}", address);
        self.into_service().serve(listener)
    }
}

fn allow_header(context: &Context) -> String {
    let mut methods = context.shared().router.allowed(context.path());
    if methods.contains(&Method::Get) && !methods.contains(&Method::Head) {
        methods.push(Method::Head);
    }
    if !methods.contains(&Method::Options) {
        methods.push(Method::Options);
    }
    let names: Vec<&str> = methods.iter().map(|method| method.as_str()).collect();
    names.join(", ")
}

/// Where routes are added: the engine itself or a group of it.
pub trait Routes {
    #[doc(hidden)]
    fn add_route(&mut self, method: Method, path: &str, handler: Handler);

    /// Routes a method and a path to a handler. A handler returns `()` or a
    /// `Result<(), HttpError>`, so it can use `?`.
    fn handle<F, R>(&mut self, method: Method, path: &str, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
        Self: Sized,
    {
        self.add_route(method, path, boxed(handler));
    }

    fn get<F, R>(&mut self, path: &str, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
        Self: Sized,
    {
        self.handle(Method::Get, path, handler);
    }

    fn post<F, R>(&mut self, path: &str, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
        Self: Sized,
    {
        self.handle(Method::Post, path, handler);
    }

    fn put<F, R>(&mut self, path: &str, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
        Self: Sized,
    {
        self.handle(Method::Put, path, handler);
    }

    fn patch<F, R>(&mut self, path: &str, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
        Self: Sized,
    {
        self.handle(Method::Patch, path, handler);
    }

    fn delete<F, R>(&mut self, path: &str, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
        Self: Sized,
    {
        self.handle(Method::Delete, path, handler);
    }

    fn head<F, R>(&mut self, path: &str, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
        Self: Sized,
    {
        self.handle(Method::Head, path, handler);
    }

    fn options<F, R>(&mut self, path: &str, handler: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
        Self: Sized,
    {
        self.handle(Method::Options, path, handler);
    }
}

impl Routes for Engine {
    fn add_route(&mut self, method: Method, path: &str, handler: Handler) {
        let id = self.register(handler);
        self.shared.router.add(method, path, vec![id]);
    }
}

/// Routes under a shared prefix and middleware.
///
/// ```ignore
/// let mut api = app.group("/api/v1");
/// api.use_middleware(require_auth());
/// api.get("/me", me);
/// ```
pub struct Group<'a> {
    engine: &'a mut Engine,
    prefix: String,
    middleware: Vec<usize>,
}

impl<'a> Group<'a> {
    /// Adds middleware for the routes added to this group after it.
    pub fn use_middleware<F, R>(&mut self, middleware: F)
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
    {
        let id = self.engine.register(boxed(middleware));
        self.middleware.push(id);
    }

    /// A group nested in this one, which keeps this one's middleware.
    pub fn group(&mut self, prefix: &str) -> Group<'_> {
        Group {
            prefix: join_paths(self.prefix.as_str(), prefix),
            middleware: self.middleware.clone(),
            engine: &mut *self.engine,
        }
    }

    /// A nested group with no prefix and one more middleware.
    pub fn with<F, R>(&mut self, middleware: F) -> Group<'_>
    where
        F: Fn(&mut Context) -> R + Send + Sync + 'static,
        R: Outcome,
    {
        let mut group = self.group("/");
        group.use_middleware(middleware);
        group
    }

    pub fn prefix(&self) -> &str {
        self.prefix.as_str()
    }
}

impl<'a> Routes for Group<'a> {
    fn add_route(&mut self, method: Method, path: &str, handler: Handler) {
        let id = self.engine.register(handler);
        let mut chain = self.middleware.clone();
        chain.push(id);
        let pattern = join_paths(self.prefix.as_str(), path);
        self.engine
            .shared
            .router
            .add(method, pattern.as_str(), chain);
    }
}

/// A frozen engine that answers requests. Cloning it is cheap.
#[derive(Clone)]
pub struct Service {
    shared: Arc<Shared>,
}

impl Service {
    /// Runs a request through the middleware and its route.
    pub fn handle(&self, request: Request) -> Response {
        let shared = &self.shared;
        let method = request.method;
        let mut found = shared.router.find(method, request.path.as_str());
        if found.is_none() && method == Method::Head {
            found = shared.router.find(Method::Get, request.path.as_str());
        }
        let (mut chain, params, pattern) = match found {
            Some(found) => (
                found.route.chain.clone(),
                found.params,
                found.route.pattern.clone(),
            ),
            None => {
                let mut allowed = shared.router.allowed(request.path.as_str());
                if method == Method::Head {
                    allowed.retain(|m| *m != Method::Get);
                }
                let fallback = if allowed.is_empty() {
                    NOT_FOUND
                } else if method == Method::Options {
                    AUTO_OPTIONS
                } else {
                    METHOD_NOT_ALLOWED
                };
                (vec![fallback], Vec::new(), String::new())
            }
        };
        let mut full = shared.globals.clone();
        full.append(&mut chain);
        let mut context = Context::new(request, shared.clone(), full, params, pattern);
        context.next();
        context.response
    }

    pub fn config(&self) -> &Config {
        &self.shared.config
    }

    /// Accepts connections and serves each on a thread of its own.
    pub fn serve(self, listener: TcpListener) -> std::io::Result<()> {
        let active = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    eprintln!("[rattle-web] accept failed: {}", error);
                    continue;
                }
            };
            let limit = self.shared.config.max_connections;
            if active.load(Ordering::SeqCst) >= limit {
                let mut busy = Response::new(503);
                busy.headers
                    .set("Content-Type", "text/plain; charset=utf-8");
                busy.headers.set("Retry-After", "1");
                busy.body = b"server busy\n".to_vec();
                let _ = (&stream).write_all(busy.to_bytes(false, true).as_slice());
                continue;
            }
            active.fetch_add(1, Ordering::SeqCst);
            let service = self.clone();
            let counter = active.clone();
            let spawned = std::thread::Builder::new().spawn(move || {
                service.serve_connection(stream);
                counter.fetch_sub(1, Ordering::SeqCst);
            });
            if let Err(error) = spawned {
                active.fetch_sub(1, Ordering::SeqCst);
                eprintln!("[rattle-web] could not start a thread: {}", error);
            }
        }
        Ok(())
    }

    /// Serves the requests of one connection until it closes.
    pub fn serve_connection(&self, stream: TcpStream) {
        let config = &self.shared.config;
        let _ = stream.set_read_timeout(Some(config.read_timeout));
        let _ = stream.set_write_timeout(Some(config.write_timeout));
        let _ = stream.set_nodelay(true);
        let peer = match stream.peer_addr() {
            Ok(address) => address.to_string(),
            Err(_) => String::new(),
        };
        let limits = Limits {
            max_head: config.max_head,
            max_headers: 100,
            max_body: config.max_body,
        };
        let mut connection = Connection::new(&stream);
        let mut writer = &stream;
        let mut served = 0usize;
        loop {
            let mut request = match connection.read_head(&limits) {
                Ok(request) => request,
                Err(error) => {
                    answer_parse_error(&mut writer, &error);
                    return;
                }
            };
            if let Some(expect) = request.headers.get("expect") {
                if expect.eq_ignore_ascii_case("100-continue") {
                    let _ = writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
                } else {
                    let mut response = Response::new(417);
                    response.body = b"unsupported Expect header\n".to_vec();
                    let _ = writer.write_all(response.to_bytes(false, true).as_slice());
                    return;
                }
            }
            request.body = match connection.read_body(&request, &limits) {
                Ok(body) => body,
                Err(error) => {
                    answer_parse_error(&mut writer, &error);
                    return;
                }
            };
            request.remote_addr = peer.clone();
            served += 1;
            let keep_alive = request.keep_alive() && served < config.max_requests_per_connection;
            let is_head = request.method == Method::Head;
            let response = self.handle(request);
            let keep_alive = keep_alive
                && !response
                    .headers
                    .get("connection")
                    .map_or(false, |v| v.eq_ignore_ascii_case("close"));
            if writer
                .write_all(response.to_bytes(keep_alive, !is_head).as_slice())
                .is_err()
            {
                return;
            }
            let _ = writer.flush();
            if !keep_alive {
                return;
            }
        }
    }
}

fn answer_parse_error(writer: &mut &TcpStream, error: &ParseError) {
    if let Some(status) = error.status() {
        let mut response = Response::new(status);
        response
            .headers
            .set("Content-Type", "text/plain; charset=utf-8");
        let text = match error {
            ParseError::BadRequest(reason) => {
                format!("{}: {}\n", crate::http::status_text(status), reason)
            }
            _ => format!("{}\n", crate::http::status_text(status)),
        };
        response.body = text.into_bytes();
        let _ = writer.write_all(response.to_bytes(false, true).as_slice());
    }
}
