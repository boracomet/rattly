//! A server-rendered blog: sign in, sessions, CSRF, an admin panel and roles.
//!
//!     cargo run --example blog                # or: bazel run //examples/blog
//!
//! Then open http://127.0.0.1:8080 and sign in as `admin` / `admin-pass`,
//! `editor` / `editor-pass` or `reader` / `reader-pass`. Readers can only read,
//! editors can write, and only admins can delete. Posts are saved in
//! `examples/blog/data/posts.json`.
//!
//! `BLOG_DIR` sets the folder with `templates/` and `public/` if you run it
//! from elsewhere.

use rattle_web::prelude::*;
use std::sync::Arc;

json_struct! {
    #[derive(Clone, Debug)]
    pub struct Post {
        pub title: String,
        pub body: String,
        pub author: String,
        pub published: bool,
    }
}

json_struct! {
    #[derive(Clone, Debug)]
    pub struct User {
        pub username: String,
        pub name: String,
        pub password_hash: String,
        pub role: String,
    }
}

fn roles() -> Rbac {
    Rbac::new()
        .role("reader", &["posts:read"])
        .role("editor", &["posts:write"])
        .inherit("editor", "reader")
        .role("admin", &["*"])
}

/// Everything shared by the handlers.
struct Blog {
    posts: Store<Post>,
    users: Store<User>,
    rbac: Rbac,
}

/// A post as the templates see it, with a short date.
fn post_view(record: &Record<Post>) -> Value {
    let mut view = record.to_json();
    let date = rattle_web::time::iso_date(record.created_at);
    view.set("created_at", Value::String(date.as_str()[..10].to_string()));
    view
}

/// The values that every page's layout needs, plus the page's own.
fn page(c: &mut Context, blog: &Blog, mut data: Value) -> Value {
    let csrf = c.csrf_token();
    let flash = c.session().take_flash("notice");
    let user = c
        .identity()
        .map(|identity| json!({"id": identity.id, "name": identity.name}));
    let can_write = c.can(&blog.rbac, "posts:write");
    data.set("csrf", Value::String(csrf));
    data.set("flash", flash.to_json());
    data.set("user", user.to_json());
    data.set("can_write", Value::Bool(can_write));
    data
}

fn post_from_form(c: &mut Context, author: &str) -> Result<(Post, Vec<String>), HttpError> {
    let form = c.form()?;
    let post = Post {
        title: form.get("title").unwrap_or("").trim().to_string(),
        body: form.get("body").unwrap_or("").to_string(),
        author: author.to_string(),
        published: form.get("published") == Some("on"),
    };
    let mut v = Validator::new();
    v.required("title", post.title.as_str())
        .max_len("title", post.title.as_str(), 120)
        .required("body", post.body.as_str())
        .max_len("body", post.body.as_str(), 20_000);
    let errors: Vec<String> = match v.finish() {
        Ok(()) => Vec::new(),
        Err(error) => match &error.details {
            Some(Value::Object(fields)) => fields
                .iter()
                .flat_map(|(field, messages)| {
                    let list = messages.as_array().cloned().unwrap_or_default();
                    list.into_iter()
                        .map(|message| {
                            format!("{} {}", field, message.as_str().unwrap_or("is invalid"))
                        })
                        .collect::<Vec<String>>()
                })
                .collect(),
            _ => vec![error.message.clone()],
        },
    };
    Ok((post, errors))
}

fn seed(blog: &Blog, iterations: u32) {
    if blog.users.count() == 0 {
        for (username, name, role) in [
            ("admin", "Ada Admin", "admin"),
            ("editor", "Ed Editor", "editor"),
            ("reader", "Rae Reader", "reader"),
        ] {
            let password = format!("{}-pass", username);
            let _ = blog.users.insert(User {
                username: username.to_string(),
                name: name.to_string(),
                password_hash: rattle_web::auth::hash_password_with(password.as_str(), iterations),
                role: role.to_string(),
            });
        }
    }
    if blog.posts.count() == 0 {
        let _ = blog.posts.insert(Post {
            title: "Hello from Rattly".to_string(),
            body: "This blog is a Rattly example: server-rendered pages, sessions, CSRF tokens and roles, on std alone.\n\nSign in as an editor to write a post.".to_string(),
            author: "Ada Admin".to_string(),
            published: true,
        });
    }
}

/// Builds the application. `data_dir` keeps the posts on disk; `None` keeps
/// them in memory, as the tests do.
pub fn app(base: &str, data_dir: Option<&str>, secret: &[u8], hash_iterations: u32) -> Engine {
    let posts = match data_dir {
        Some(dir) => {
            let _ = std::fs::create_dir_all(dir);
            Store::open(format!("{}/posts.json", dir).as_str())
                .expect("could not open the posts file")
        }
        None => Store::memory(),
    };
    let blog = Arc::new(Blog {
        posts,
        users: Store::memory(),
        rbac: roles(),
    });
    seed(&blog, hash_iterations);

    let templates = Templates::load_dir(format!("{}/templates", base).as_str())
        .expect("could not load the templates");

    let mut app = Engine::default();
    app.templates(templates);
    app.use_middleware(secure_headers());
    app.use_middleware(sessions(SessionConfig::new(
        secret,
        Arc::new(MemoryStore::new()),
    )));
    app.use_middleware(load_identity_from_session());
    app.use_middleware(csrf());
    app.static_dir("/static", format!("{}/public", base).as_str());

    let b = blog.clone();
    app.get("/", move |c: &mut Context| -> HandlerResult {
        let mut posts: Vec<Value> = b
            .posts
            .find(|post| post.published)
            .iter()
            .map(post_view)
            .collect();
        posts.reverse();
        let data = page(c, &b, json!({"posts": posts}));
        c.render(200, "index.html", data)
    });

    let b = blog.clone();
    app.get("/posts/:id", move |c: &mut Context| -> HandlerResult {
        let id: u64 = c
            .param_as("id")
            .map_err(|_| HttpError::not_found("no such post"))?;
        let record = match b.posts.get(id) {
            Some(record) if record.data.published || c.can(&b.rbac, "posts:write") => record,
            _ => return Err(HttpError::not_found("no such post")),
        };
        let data = page(c, &b, json!({"post": post_view(&record)}));
        c.render(200, "post.html", data)
    });

    let b = blog.clone();
    app.get("/login", move |c: &mut Context| -> HandlerResult {
        let data = page(c, &b, json!({"username": ""}));
        c.render(200, "login.html", data)
    });

    let b = blog.clone();
    app.post("/login", move |c: &mut Context| -> HandlerResult {
        let form = c.form()?;
        let username = form.get("username").unwrap_or("").to_string();
        let password = form.get("password").unwrap_or("").to_string();
        let user = b.users.find_one(|user| user.username == username);
        let stored = match &user {
            Some(record) => record.data.password_hash.clone(),
            None => rattle_web::auth::hash_password_with("not a user", 1),
        };
        let valid = verify_password(password.as_str(), stored.as_str());
        match user {
            Some(record) if valid => {
                let identity = Identity::new(
                    record.id.to_string().as_str(),
                    record.data.name.as_str(),
                    &[record.data.role.as_str()],
                );
                login(c, identity);
                c.session()
                    .set_flash("notice", format!("Welcome, {}!", record.data.name).as_str());
                // Only follow a local path, never another site.
                let next = c
                    .query("next")
                    .filter(|next| next.starts_with('/') && !next.starts_with("//"));
                let target = next.unwrap_or_else(|| "/".to_string());
                c.redirect(303, target.as_str());
                Ok(())
            }
            _ => {
                let data = page(
                    c,
                    &b,
                    json!({"username": username, "error": "Wrong username or password."}),
                );
                c.render(401, "login.html", data)
            }
        }
    });

    app.post("/logout", |c: &mut Context| {
        logout(c);
        c.redirect(303, "/");
    });

    let mut admin = app.group("/admin");
    admin.use_middleware(require_login("/login"));
    admin.use_middleware(require_permission(Arc::new(roles()), "posts:write"));

    let b = blog.clone();
    admin.get("/", move |c: &mut Context| -> HandlerResult {
        let mut posts: Vec<Value> = b.posts.list().iter().map(post_view).collect();
        posts.reverse();
        let can_delete = c.can(&b.rbac, "posts:delete");
        let data = page(c, &b, json!({"posts": posts, "can_delete": can_delete}));
        c.render(200, "admin/posts.html", data)
    });

    let b = blog.clone();
    admin.get("/posts/new", move |c: &mut Context| -> HandlerResult {
        let data = page(c, &b, json!({"post": {"title": "", "body": "", "published": false}, "action": "/admin/posts"}));
        c.render(200, "admin/edit.html", data)
    });

    let b = blog.clone();
    admin.post("/posts", move |c: &mut Context| -> HandlerResult {
        let author = c.require_identity()?.name;
        let (post, errors) = post_from_form(c, author.as_str())?;
        if !errors.is_empty() {
            let data = page(
                c,
                &b,
                json!({"post": post, "errors": errors, "action": "/admin/posts"}),
            );
            return c.render(422, "admin/edit.html", data);
        }
        b.posts.insert(post)?;
        c.session().set_flash("notice", "Post created.");
        c.redirect(303, "/admin");
        Ok(())
    });

    let b = blog.clone();
    admin.get("/posts/:id/edit", move |c: &mut Context| -> HandlerResult {
        let id: u64 = c.param_as("id")?;
        let record = b
            .posts
            .get(id)
            .ok_or_else(|| HttpError::not_found("no such post"))?;
        let action = format!("/admin/posts/{}", id);
        let data = page(c, &b, json!({"post": post_view(&record), "action": action}));
        c.render(200, "admin/edit.html", data)
    });

    let b = blog.clone();
    admin.post("/posts/:id", move |c: &mut Context| -> HandlerResult {
        let id: u64 = c.param_as("id")?;
        let existing = b
            .posts
            .get(id)
            .ok_or_else(|| HttpError::not_found("no such post"))?;
        let (post, errors) = post_from_form(c, existing.data.author.as_str())?;
        if !errors.is_empty() {
            let mut view = post.to_json();
            view.set("id", Value::Int(id as i64));
            let action = format!("/admin/posts/{}", id);
            let data = page(
                c,
                &b,
                json!({"post": view, "errors": errors, "action": action}),
            );
            return c.render(422, "admin/edit.html", data);
        }
        b.posts.update(id, post)?;
        c.session().set_flash("notice", "Post saved.");
        c.redirect(303, "/admin");
        Ok(())
    });

    let b = blog.clone();
    admin.post(
        "/posts/:id/delete",
        move |c: &mut Context| -> HandlerResult {
            if !c.can(&b.rbac, "posts:delete") {
                return Err(HttpError::forbidden("only admins can delete posts"));
            }
            let id: u64 = c.param_as("id")?;
            if !b.posts.delete(id)? {
                return Err(HttpError::not_found("no such post"));
            }
            c.session().set_flash("notice", "Post deleted.");
            c.redirect(303, "/admin");
            Ok(())
        },
    );

    drop(admin);
    app
}

fn main() {
    let base = std::env::var("BLOG_DIR").unwrap_or_else(|_| "examples/blog".to_string());
    let secret = match std::env::var("SESSION_SECRET") {
        Ok(secret) if secret.len() >= 32 => secret.into_bytes(),
        _ => {
            eprintln!("SESSION_SECRET is unset or shorter than 32 bytes, so sessions use a random secret and end with the process.");
            rattle_web::crypto::random_bytes(32).expect("/dev/urandom")
        }
    };
    let data_dir = format!("{}/data", base);
    let address = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_string());
    let app = app(
        base.as_str(),
        Some(data_dir.as_str()),
        secret.as_slice(),
        rattle_web::auth::DEFAULT_ITERATIONS,
    );
    if let Err(error) = app.run(address.as_str()) {
        eprintln!("could not start: {}", error);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> TestClient {
        let base = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/blog");
        TestClient::new(app(base, None, b"a test secret that is long enough!!", 10))
    }

    /// The CSRF token in the last page's form.
    fn csrf_of(response: &Response) -> String {
        let body = response.body_text();
        let marker = "name=\"_csrf\" value=\"";
        let start = body.find(marker).expect("a CSRF field") + marker.len();
        let end = body[start..].find('"').unwrap() + start;
        body[start..end].to_string()
    }

    fn sign_in(client: &TestClient, user: &str) {
        let token = csrf_of(&client.get("/login"));
        let password = format!("{}-pass", user);
        let response = client.post_form(
            "/login",
            &[
                ("_csrf", token.as_str()),
                ("username", user),
                ("password", password.as_str()),
            ],
        );
        assert_eq!(response.status, 303, "{}", response.body_text());
    }

    #[test]
    fn home_page_lists_published_posts() {
        let client = client();
        let home = client.get("/");
        assert_eq!(home.status, 200);
        assert!(home.body_text().contains("Hello from Rattly"));
        assert!(client
            .get("/static/style.css")
            .body_text()
            .contains("--accent"));
    }

    #[test]
    fn admin_needs_sign_in() {
        let client = client();
        let response = client.get("/admin");
        assert_eq!(response.status, 303);
        assert_eq!(
            response.headers.get("location"),
            Some("/login?next=%2Fadmin")
        );
    }

    #[test]
    fn forms_need_csrf_tokens() {
        let client = client();
        let response = client.post_form(
            "/login",
            &[("username", "admin"), ("password", "admin-pass")],
        );
        assert_eq!(response.status, 403);
    }

    #[test]
    fn wrong_password_is_refused() {
        let client = client();
        let token = csrf_of(&client.get("/login"));
        let response = client.post_form(
            "/login",
            &[
                ("_csrf", token.as_str()),
                ("username", "admin"),
                ("password", "nope"),
            ],
        );
        assert_eq!(response.status, 401);
        assert!(response.body_text().contains("Wrong username or password"));
    }

    #[test]
    fn editors_write_and_admins_delete() {
        let client = client();
        sign_in(&client, "editor");
        let form = client.get("/admin/posts/new");
        assert_eq!(form.status, 200);
        let token = csrf_of(&form);

        let invalid = client.post_form(
            "/admin/posts",
            &[("_csrf", token.as_str()), ("title", ""), ("body", "x")],
        );
        assert_eq!(invalid.status, 422);

        let created = client.post_form(
            "/admin/posts",
            &[
                ("_csrf", token.as_str()),
                ("title", "<b>Second</b>"),
                ("body", "Body"),
                ("published", "on"),
            ],
        );
        assert_eq!(created.status, 303, "{}", created.body_text());
        let home = client.get("/");
        assert!(
            home.body_text().contains("&lt;b&gt;Second&lt;/b&gt;"),
            "titles are escaped"
        );
        assert!(home.body_text().contains("Post created."));

        let refused = client.post_form("/admin/posts/1/delete", &[("_csrf", token.as_str())]);
        assert_eq!(refused.status, 403);

        client.clear_cookies();
        sign_in(&client, "admin");
        let token = csrf_of(&client.get("/admin"));
        let deleted = client.post_form("/admin/posts/1/delete", &[("_csrf", token.as_str())]);
        assert_eq!(deleted.status, 303);
        assert_eq!(client.get("/posts/1").status, 404);
    }

    #[test]
    fn readers_cannot_open_admin() {
        let client = client();
        sign_in(&client, "reader");
        assert_eq!(client.get("/admin").status, 403);
    }
}
