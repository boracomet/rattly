//! A JSON API for a small library of books, with login, roles and CRUD.
//!
//!     cargo run --example rest_api            # or: bazel run //examples/rest_api
//!
//! Then:
//!
//!     TOKEN=$(curl -s localhost:8080/api/login -H 'Content-Type: application/json' \
//!         -d '{"username":"editor","password":"editor-pass"}' | sed 's/.*"token":"\([^"]*\)".*/\1/')
//!     curl -s localhost:8080/api/books -H "Authorization: Bearer $TOKEN"
//!     curl -s localhost:8080/api/books -H "Authorization: Bearer $TOKEN" \
//!         -H 'Content-Type: application/json' -d '{"title":"Dune","author":"Frank Herbert","year":1965,"tags":["sf"]}'
//!
//! The demo users are `admin`, `editor` and `reader`, with the passwords
//! `admin-pass`, `editor-pass` and `reader-pass`.

use rattle_web::prelude::*;
use std::sync::Arc;
use std::time::Duration;

json_struct! {
    #[derive(Clone, Debug)]
    pub struct Book {
        pub title: String,
        pub author: String,
        pub year: u32,
        pub tags: Vec<String>,
    }
}

json_struct! {
    #[derive(Clone, Debug)]
    pub struct User {
        pub username: String,
        pub name: String,
        pub password_hash: String,
        pub roles: Vec<String>,
    }
}

json_struct! {
    pub struct LoginRequest {
        pub username: String,
        pub password: String,
    }
}

/// Who may do what. Editors can do everything readers can, and more.
fn roles() -> Rbac {
    Rbac::new()
        .role("reader", &["books:read"])
        .role("editor", &["books:write"])
        .inherit("editor", "reader")
        .role("admin", &["*"])
}

fn validate_book(book: &Book) -> Result<(), HttpError> {
    let mut v = Validator::new();
    v.required("title", book.title.as_str())
        .max_len("title", book.title.as_str(), 200)
        .required("author", book.author.as_str())
        .range("year", book.year as i64, 0, 2100)
        .check("tags", book.tags.len() <= 10, "at most 10 tags");
    v.finish()
}

/// Reading needs `books:read` and anything else `books:write`, so one
/// middleware guards the whole resource.
fn book_permissions(rbac: Arc<Rbac>) -> impl Fn(&mut Context) + Send + Sync + 'static {
    move |c: &mut Context| {
        let needed = if c.method() == Method::Get {
            "books:read"
        } else {
            "books:write"
        };
        if c.identity().is_none() {
            c.error(401, "authentication required");
        } else if !c.can(&rbac, needed) {
            c.error(403, format!("you need the {} permission", needed).as_str());
        } else {
            c.next();
        }
    }
}

fn seed_users(users: &Store<User>, iterations: u32) {
    for (username, name, role) in [
        ("admin", "Ada Admin", "admin"),
        ("editor", "Ed Editor", "editor"),
        ("reader", "Rae Reader", "reader"),
    ] {
        let password = format!("{}-pass", username);
        users
            .insert(User {
                username: username.to_string(),
                name: name.to_string(),
                password_hash: rattle_web::auth::hash_password_with(password.as_str(), iterations),
                roles: vec![role.to_string()],
            })
            .expect("the user store is in memory");
    }
}

/// Builds the application. Tests call this too.
pub fn app(secret: &[u8], hash_iterations: u32) -> Engine {
    let jwt = Jwt::new(secret);
    let rbac = Arc::new(roles());
    let users: Arc<Store<User>> = Arc::new(Store::memory());
    seed_users(&users, hash_iterations);
    let books: Arc<Store<Book>> = Arc::new(Store::memory());

    let mut app = Engine::default();
    app.use_middleware(request_id());
    app.use_middleware(cors(CorsConfig::default()));
    app.use_middleware(rate_limit(120, Duration::from_secs(60)));

    app.get("/", |c: &mut Context| {
        c.json(
            200,
            json!({"name": "Rattly books API", "login": "POST /api/login", "books": "/api/books"}),
        );
    });

    let mut api = app.group("/api");

    {
        let users = users.clone();
        let jwt = jwt.clone();
        api.post("/login", move |c: &mut Context| -> HandlerResult {
            let request: LoginRequest = c.bind_json()?;
            let user = users.find_one(|user| user.username == request.username);
            // Check a password even for an unknown user, so the time taken
            // doesn't tell which usernames exist.
            let stored = match &user {
                Some(record) => record.data.password_hash.clone(),
                None => rattle_web::auth::hash_password_with("not a user", 1),
            };
            let valid = verify_password(request.password.as_str(), stored.as_str());
            let record = match user {
                Some(record) if valid => record,
                _ => return Err(HttpError::unauthorized("wrong username or password")),
            };
            let roles: Vec<&str> = record.data.roles.iter().map(|role| role.as_str()).collect();
            let identity = Identity::new(
                record.id.to_string().as_str(),
                record.data.name.as_str(),
                roles.as_slice(),
            );
            let token = jwt.sign_identity(&identity, 3600);
            c.json(200, json!({"token": token, "expires_in": 3600}));
            Ok(())
        });
    }

    let mut private = api.group("/");
    private.use_middleware(jwt_auth(jwt.clone()));

    private.get("/me", |c: &mut Context| -> HandlerResult {
        let me = c.require_identity()?;
        c.json(
            200,
            json!({"id": me.id, "name": me.name, "roles": me.roles}),
        );
        Ok(())
    });

    {
        let mut admin = private.group("/users");
        admin.use_middleware(require_role("admin"));
        let users = users.clone();
        admin.get("/", move |c: &mut Context| {
            // Never send password hashes back.
            let list: Vec<Value> = users
                .list()
                .iter()
                .map(|record| json!({"id": record.id, "username": record.data.username, "name": record.data.name, "roles": record.data.roles}))
                .collect();
            c.json(200, list);
        });
    }

    let mut library = private.group("/books");
    library.use_middleware(book_permissions(rbac));
    resource(&mut library, "/", crud_json(books).validate(validate_book));

    drop(library);
    drop(private);
    drop(api);
    app
}

fn main() {
    let secret = match std::env::var("JWT_SECRET") {
        Ok(secret) if secret.len() >= 32 => secret.into_bytes(),
        _ => {
            eprintln!("JWT_SECRET is unset or shorter than 32 bytes, so tokens use a random secret and end with the process.");
            rattle_web::crypto::random_bytes(32).expect("/dev/urandom")
        }
    };
    let address = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_string());
    if let Err(error) =
        app(secret.as_slice(), rattle_web::auth::DEFAULT_ITERATIONS).run(address.as_str())
    {
        eprintln!("could not start: {}", error);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"a test secret that is long enough!!";

    fn client() -> TestClient {
        // Few hash iterations, so the tests stay fast.
        TestClient::new(app(SECRET, 10))
    }

    fn token(client: &TestClient, user: &str) -> String {
        let password = format!("{}-pass", user);
        let response = client.post_json(
            "/api/login",
            json!({"username": user, "password": password}),
        );
        assert_eq!(response.status, 200, "{}", response.body_text());
        json_of(&response)
            .get("token")
            .and_then(|t| t.as_str())
            .unwrap()
            .to_string()
    }

    #[test]
    fn login() {
        let client = client();
        assert_eq!(
            client
                .post_json(
                    "/api/login",
                    json!({"username": "editor", "password": "nope"})
                )
                .status,
            401
        );
        assert_eq!(
            client
                .post_json("/api/login", json!({"username": "ghost", "password": "x"}))
                .status,
            401
        );
        assert_eq!(
            client
                .post_json("/api/login", json!({"username": "editor"}))
                .status,
            422
        );
        let token = token(&client, "editor");
        let me = client
            .request(Method::Get, "/api/me")
            .bearer(token.as_str())
            .send();
        assert_eq!(
            json_of(&me).get("name").and_then(|n| n.as_str()),
            Some("Ed Editor")
        );
    }

    #[test]
    fn crud_with_roles() {
        let client = client();
        let editor = token(&client, "editor");
        let reader = token(&client, "reader");
        let book =
            json!({"title": "Dune", "author": "Frank Herbert", "year": 1965, "tags": ["sf"]});

        assert_eq!(client.get("/api/books").status, 401);
        let denied = client
            .request(Method::Post, "/api/books")
            .bearer(reader.as_str())
            .json(book.clone())
            .send();
        assert_eq!(denied.status, 403);

        let created = client
            .request(Method::Post, "/api/books")
            .bearer(editor.as_str())
            .json(book)
            .send();
        assert_eq!(created.status, 201, "{}", created.body_text());
        let id = json_of(&created)
            .get("id")
            .and_then(|id| id.as_i64())
            .unwrap();

        let path = format!("/api/books/{}", id);
        let shown = client
            .request(Method::Get, path.as_str())
            .bearer(reader.as_str())
            .send();
        assert_eq!(
            json_of(&shown).get("title").and_then(|t| t.as_str()),
            Some("Dune")
        );

        let patched = client
            .request(Method::Patch, path.as_str())
            .bearer(editor.as_str())
            .json(json!({"year": 1966}))
            .send();
        assert_eq!(
            json_of(&patched).get("year").and_then(|y| y.as_i64()),
            Some(1966)
        );

        let list = client
            .request(Method::Get, "/api/books")
            .bearer(reader.as_str())
            .send();
        assert_eq!(
            json_of(&list).get("total").and_then(|t| t.as_i64()),
            Some(1)
        );

        let invalid = client
            .request(Method::Post, "/api/books")
            .bearer(editor.as_str())
            .json(json!({"title": "", "author": "x", "year": 3000, "tags": []}))
            .send();
        assert_eq!(invalid.status, 422);

        let deleted = client
            .request(Method::Delete, path.as_str())
            .bearer(editor.as_str())
            .send();
        assert!(deleted.status == 204 || deleted.status == 200);
        assert_eq!(
            client
                .request(Method::Get, path.as_str())
                .bearer(reader.as_str())
                .send()
                .status,
            404
        );
    }

    #[test]
    fn only_admins_list_users() {
        let client = client();
        let editor = token(&client, "editor");
        let admin = token(&client, "admin");
        assert_eq!(
            client
                .request(Method::Get, "/api/users")
                .bearer(editor.as_str())
                .send()
                .status,
            403
        );
        let users = client
            .request(Method::Get, "/api/users")
            .bearer(admin.as_str())
            .send();
        assert_eq!(users.status, 200);
        assert!(!users.body_text().contains("password"));
    }
}
