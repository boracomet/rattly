<p align="center">
  <img src="assets/mascot/rattly.svg" width="260" alt="Rattly, a pixel rattlesnake coiled around a web globe">
</p>

<h1 align="center">Rattly</h1>

<p align="center">
  <b>A Gin-style web framework for <a href="https://github.com/anthropics/rattle">Rattle</a>.</b><br>
  Routing, middleware, JSON, forms, templates, sessions and role-based access control, on <code>std</code> alone.
</p>

<p align="center">
  <a href="https://github.com/boracomet/rattly/actions/workflows/ci.yml"><img src="https://github.com/boracomet/rattly/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/status-early%20development-orange" alt="Status: early development">
  <img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="License: Apache-2.0">
</p>

> [!CAUTION]
> **There is no official Rattly token.** The RATTLY token was not created by me. I did not
> authorize it and I have no involvement with it. This project does not have an official token.
> Any coin, token or NFT that uses the Rattly name is unrelated to this repository.

> [!WARNING]
> **Rattly is in early development.** The API will change, nothing has been audited, and it is
> not ready for production. [Rattle](https://github.com/anthropics/rattle) itself is a research
> preview that asks not to be used in production either. Please try it, break it and
> [tell us](https://github.com/boracomet/rattly/issues) what you find.
>
> **It has not been built with the Rattle toolchain yet.** The code is written to the rules of
> Rattle's Rust dialect, and CI builds and tests it with `rustc`, which accepts the same sources.
> Rattle's compiler only runs on x86-64 Linux and takes hours to bootstrap. If you have it, a
> report from `bazel build //...` is one of the most useful contributions you can make.

Rattle is a Rust-like, dependently typed language from Anthropic that can prove programs correct
all the way down to their machine code. Rattly brings it to the web: it gives Rattle what
[Gin](https://github.com/gin-gonic/gin) gives Go, so you can build a JSON API, a CRUD back end or
a server-rendered site in a few lines.

The crate is named `rattle_web`.

```rust
use rattle_web::prelude::*;

fn main() {
    let mut app = Engine::default();

    app.get("/ping", |c: &mut Context| {
        c.json(200, json!({"message": "pong"}));
    });

    app.get("/users/:id", |c: &mut Context| -> HandlerResult {
        let id: u64 = c.param_as("id")?;            // 400 if it isn't a number
        c.json(200, json!({"id": id, "name": "Ada"}));
        Ok(())
    });

    app.run("0.0.0.0:8080").unwrap();
}
```

## Contents

- [Features](#features)
- [Getting started](#getting-started)
- [Guide](#guide)
- [Examples](#examples)
- [How it relates to Rattle](#how-it-relates-to-rattle)
- [Roadmap](#roadmap)
- [Contributing](#contributing)

## Features

| Area | What you get |
|---|---|
| **Routing** | `GET` `POST` `PUT` `PATCH` `DELETE` `HEAD` `OPTIONS`, `:params` and `*wildcards`, groups, automatic `404`, `405` with `Allow`, `HEAD` and `OPTIONS` |
| **Middleware** | Gin's `c.next()` / `c.abort()` model; logger, CORS, request ids, rate limiting, security headers |
| **Requests** | Typed path and query parameters, headers, cookies, JSON, urlencoded forms, multipart uploads |
| **JSON** | A parser and writer, `json!` for inline values, `json_struct!` for typed bodies (Rattle has no serde) |
| **Validation** | Field rules that answer `422` with an error for each field |
| **Responses** | JSON, HTML, text, redirects, files, downloads, and errors as JSON or an HTML page |
| **Templates** | Escaped by default, with `if`, `for`, filters, includes and layouts |
| **Static files** | Safe paths, MIME types, `ETag` and `304 Not Modified` |
| **Auth** | Signed sessions, password hashing (PBKDF2), JWT (HS256), CSRF protection |
| **RBAC** | Roles, permissions with wildcards, inheritance, guards, ownership policies |
| **Data** | A thread-safe record store, in memory or persisted to a JSON file, with paging, and CRUD resources in one line |
| **Testing** | `TestClient` calls your app without a socket and keeps cookies |
| **Server** | HTTP/1.1, keep-alive, pipelining, chunked bodies, size limits, timeouts, a thread per connection |

## Getting started

### With the Rattle toolchain

Rattle runs on x86-64 Linux. Build its compiler by following
[Rattle's README](https://github.com/anthropics/rattle/blob/main/rattle/README.md#building-from-source),
then clone Rattly next to it:

```
work/
├── rattle/        # git clone https://github.com/anthropics/rattle
└── rattly/        # git clone https://github.com/boracomet/rattly
```

```sh
cd rattly
bazel run //examples/hello
```

To use Rattly in your own Bazel module, depend on it and on Rattle:

```python
# MODULE.bazel
bazel_dep(name = "rattle")
bazel_dep(name = "rattle_web")
local_path_override(module_name = "rattle", path = "../rattle/rattle")
local_path_override(module_name = "rattle_web", path = "../rattly")
```

```python
# BUILD.bazel
load("@rattle//bazel:rules.bzl", "rattle_binary")

rattle_binary(
    name = "app",
    deps = ["@rattle_web//:rattle_web", "@rattle//library/std"],
    proved = False,
)
```

### With Cargo, for a fast loop

Rattly is written in Rattle's Rust dialect, which accepts Rust syntax, so `rustc` builds the same
sources. That gives you tests in seconds on any machine while you work:

```sh
cargo test
cargo run --example hello
```

Cargo is only a development harness. Rattle is the target.

## Guide

### Routes and parameters

```rust
app.get("/", index);
app.post("/posts", create_post);
app.get("/posts/:id", show_post);
app.get("/files/*path", serve);             // c.param("path") == "css/app.css"

fn show_post(c: &mut Context) -> HandlerResult {
    let id: u64 = c.param_as("id")?;
    let page = c.query_as::<u32>("page")?.unwrap_or(1);
    let sort = c.query_or("sort", "newest");
    // ...
    Ok(())
}
```

A handler returns `()` or `HandlerResult` (`Result<(), HttpError>`), so `?` works: an `Err`
becomes the response, as JSON for API clients and as a small HTML page for browsers.

### Groups and middleware

```rust
let mut app = Engine::default();            // includes the logger
app.use_middleware(secure_headers());

let mut api = app.group("/api/v1");
api.use_middleware(cors(CorsConfig::default()));
api.get("/posts", list_posts);

let mut admin = api.group("/admin");
admin.use_middleware(require_role("admin"));
admin.delete("/posts/:id", delete_post);
```

Middleware is a handler that calls `c.next()`:

```rust
fn timing() -> impl Fn(&mut Context) + Send + Sync + 'static {
    |c: &mut Context| {
        let started = std::time::Instant::now();
        c.next();
        let took = format!("{}us", started.elapsed().as_micros());
        c.set_header("Server-Timing", took.as_str());
    }
}
```

### JSON bodies

```rust
json_struct! {
    pub struct NewPost {
        pub title: String,
        pub body: String,
        pub tags: Vec<String>,
        pub draft: Option<bool>,        // may be left out
    }
}

fn create_post(c: &mut Context) -> HandlerResult {
    let post: NewPost = c.bind_json()?;     // 422 {"error":"invalid fields","details":{"title":"is required"}}
    c.json(201, json!({"title": post.title, "tags": post.tags}));
    Ok(())
}
```

### CRUD in three lines

```rust
let books: Arc<Store<Book>> = Arc::new(Store::open("data/books.json")?);   // or Store::memory()
let mut api = app.group("/api");
resource(&mut api, "/books", crud_json(books).validate(validate_book));
```

That gives `GET /api/books` (paged with `?page=` and `?per_page=`), `POST /api/books`,
`GET`, `PUT`, `PATCH` and `DELETE /api/books/:id`. Implement the `Resource` trait yourself when
you need more control.

### Validation

```rust
fn validate_book(book: &Book) -> Result<(), HttpError> {
    let mut v = Validator::new();
    v.required("title", book.title.as_str())
        .max_len("title", book.title.as_str(), 200)
        .range("year", book.year as i64, 0, 2100);
    v.finish()      // 422 {"error":"invalid fields","details":{"title":["is required"]}}
}
```

### Sessions, sign-in and CSRF

```rust
app.use_middleware(sessions(SessionConfig::new(secret, Arc::new(MemoryStore::new()))));
app.use_middleware(load_identity_from_session());
app.use_middleware(csrf());

app.post("/login", |c: &mut Context| -> HandlerResult {
    let form = c.form()?;
    // ... look the user up and check verify_password(password, &user.password_hash)
    login(c, Identity::new("42", "Ada", &["editor"]));   // a new session id, against fixation
    c.session().set_flash("notice", "Welcome back!");
    c.redirect(303, "/");
    Ok(())
});
```

Session cookies are signed with HMAC-SHA256, `HttpOnly` and `SameSite=Lax`. Passwords are hashed
with PBKDF2-HMAC-SHA256 (`hash_password`, `verify_password`). Forms that change state need the
token from `c.csrf_token()` in a `_csrf` field, or an `X-CSRF-Token` header.

### JWT for APIs

```rust
let jwt = Jwt::new(secret);
let token = jwt.sign_identity(&identity, 3600);       // after checking a password

let mut api = app.group("/api");
api.use_middleware(jwt_auth(jwt));                   // 401 without a valid Bearer token
api.get("/me", |c: &mut Context| -> HandlerResult {
    let me = c.require_identity()?;
    c.json(200, json!({"id": me.id, "roles": me.roles}));
    Ok(())
});
```

Only HS256 is accepted, so tokens that claim `alg: none` or another algorithm are refused.

### Roles and permissions

```rust
let rbac = Arc::new(
    Rbac::new()
        .role("reader", &["posts:read"])
        .role("editor", &["posts:write"])
        .inherit("editor", "reader")        // editors can do what readers can
        .role("admin", &["*"]),
);

admin.use_middleware(require_role("admin"));                            // 401, or 403
posts.use_middleware(require_permission(rbac.clone(), "posts:write"));
if c.can(&rbac, "posts:delete") { /* ... */ }
```

For rules about ownership ("only the author may edit this post"), implement `Policy<T>` and
call `authorize(c, &policy, "edit", &post)?`.

### Templates

```rust
app.templates(Templates::load_dir("templates")?);
app.get("/", |c: &mut Context| c.render(200, "index.html", json!({"posts": posts})));
```

```html
{% extends "layout.html" %}
{% block content %}
  {% for post in posts %}
    <h2>{{ post.title }}</h2>                  {# escaped #}
    <p>{{ post.body | truncate(180) }}</p>
  {% else %}
    <p>No posts yet.</p>
  {% endfor %}
{% endblock %}
```

Output is HTML-escaped unless you use `{{{ raw }}}`. There are `if`/`elif`/`else`, `for` with
`loop.index`, `include`, `extends` and `block`, and the filters `upper`, `lower`, `trim`,
`length`, `default`, `json`, `date`, `truncate` and `join`.

### Forms, uploads and static files

```rust
let name = c.form_value("name");                          // urlencoded or multipart
let upload = c.multipart()?;
if let Some(file) = upload.file("avatar") {
    file.save_to("uploads")?;                             // never escapes the folder
}

app.static_dir("/static", "public");                      // ETag, 304, safe paths
```

### Testing

```rust
#[test]
fn ping() {
    let client = TestClient::new(app());
    let response = client.get("/ping");
    assert_eq!(response.status, 200);
    assert_eq!(json_of(&response).get("message").and_then(|m| m.as_str()), Some("pong"));
}
```

## Examples

| Example | What it shows |
|---|---|
| [`examples/hello`](examples/hello) | The smallest app |
| [`examples/rest_api`](examples/rest_api) | A JSON CRUD API with JWT login, roles and validation |
| [`examples/blog`](examples/blog) | A server-rendered blog with sign-in, sessions, CSRF, an admin panel and RBAC |

```sh
cargo run --example rest_api
cargo run --example blog
```

## How it relates to Rattle

Rattle proves programs correct with contracts written in AnTT. Rattly is written today in
Rattle's **Rust dialect**, where the compiler proves the code memory safe but there are no
contracts yet. That is the quickest way to give Rattle a usable web stack, and it leaves room for
the interesting part.

**Rattly's long-term goal is a web framework with proofs.** Its most security-sensitive pieces are
small and pure, which makes them good targets:

- the **HTTP parser**: never reads out of bounds, and never accepts a request that has two
  conflicting lengths (request smuggling);
- the **router**: a request reaches exactly the route that its pattern describes;
- **RBAC**: a guarded route is never reached without the role it asks for;
- **escaping**: template output can't break out of its HTML context.

Some things to know:

- **A panic aborts the process in Rattle,** so there is no `Recovery` middleware like Gin's.
  Return an `HttpError` instead of panicking, and run the server under a supervisor such as
  systemd that restarts it.
- **There is no TLS.** Put Rattly behind a reverse proxy such as Caddy or nginx for HTTPS, and
  turn on `config.trust_proxy` so client addresses come from `X-Forwarded-For`.
- **There is no database driver yet.** The record store keeps data in memory or in a JSON file.
- **The builds are unproved for now** (`proved = False`), because the crate reaches parts of
  Rattle's `std`, such as networking, that have no proofs yet.

## Roadmap

- **v0.1 (now):** routing, middleware, JSON, forms, uploads, static files, templates, sessions,
  JWT, CSRF, RBAC, record store, CRUD resources, test client
- **v0.2:** a server-rendered UI kit in the style of shadcn/ui (buttons, cards, forms, tables,
  dialogs, toasts) with a small htmx-like interaction layer, for admin panels and CRUD screens;
  graceful shutdown; compression
- **v0.3:** a PostgreSQL driver written in Rattle over its wire protocol; WebSockets
- **v0.4:** the first proved modules: the HTTP parser and the RBAC checks

Ideas and help on any of these are welcome. Open an issue to talk about one.

## Contributing

Contributions are welcome! Read [CONTRIBUTING.md](CONTRIBUTING.md) to get set up, and the
rules for writing code that Rattle accepts. Every pull request is reviewed by the maintainer
before it merges.

## License

[Apache License 2.0](LICENSE).

Rattly is a community project with no affiliation with or endorsement by Anthropic. Rattle is
Anthropic's. The mascot, Rattly, is original to this project; see [`assets/mascot`](assets/mascot).
