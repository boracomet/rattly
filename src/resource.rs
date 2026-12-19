//! REST resources: five routes from one type, and JSON CRUD from a store.
//!
//! ```ignore
//! let posts = Arc::new(Store::<Post>::open("data/posts.json")?);
//! resource(&mut app, "/api/posts", crud_json(posts).validate(check_post));
//! ```
//!
//! That routes `GET /api/posts` (a page, with `?page=` and `?per_page=`),
//! `POST /api/posts`, `GET`, `PUT`, `PATCH` and `DELETE /api/posts/:id`.

use crate::context::Context;
use crate::engine::Routes;
use crate::error::{HandlerResult, HttpError};
use crate::json::{FromJson, ToJson, Value};
use crate::store::Store;
use std::sync::Arc;

fn not_allowed() -> HandlerResult {
    Err(HttpError::new(405, "method not allowed"))
}

/// The handlers of a REST resource. Leave out the ones it doesn't have;
/// they answer 405.
pub trait Resource: Send + Sync + 'static {
    /// `GET /items`
    fn index(&self, _c: &mut Context) -> HandlerResult {
        not_allowed()
    }
    /// `GET /items/:id`
    fn show(&self, _c: &mut Context, _id: &str) -> HandlerResult {
        not_allowed()
    }
    /// `POST /items`
    fn create(&self, _c: &mut Context) -> HandlerResult {
        not_allowed()
    }
    /// `PUT /items/:id`
    fn update(&self, _c: &mut Context, _id: &str) -> HandlerResult {
        not_allowed()
    }
    /// `PATCH /items/:id`, which is `update` unless overridden.
    fn patch(&self, c: &mut Context, id: &str) -> HandlerResult {
        self.update(c, id)
    }
    /// `DELETE /items/:id`
    fn destroy(&self, _c: &mut Context, _id: &str) -> HandlerResult {
        not_allowed()
    }
}

/// Routes a resource's handlers under a path.
pub fn resource<G: Routes, R: Resource>(routes: &mut G, path: &str, resource: R) {
    let shared = Arc::new(resource);
    let base = path.trim_end_matches('/').to_string();
    let item = format!("{}/:id", base);
    let base = if base.is_empty() {
        "/".to_string()
    } else {
        base
    };

    let r = shared.clone();
    routes.get(base.as_str(), move |c: &mut Context| r.index(c));
    let r = shared.clone();
    routes.post(base.as_str(), move |c: &mut Context| r.create(c));
    let r = shared.clone();
    routes.get(item.as_str(), move |c: &mut Context| {
        let id = c.param("id").to_string();
        r.show(c, id.as_str())
    });
    let r = shared.clone();
    routes.put(item.as_str(), move |c: &mut Context| {
        let id = c.param("id").to_string();
        r.update(c, id.as_str())
    });
    let r = shared.clone();
    routes.patch(item.as_str(), move |c: &mut Context| {
        let id = c.param("id").to_string();
        r.patch(c, id.as_str())
    });
    let r = shared;
    routes.delete(item.as_str(), move |c: &mut Context| {
        let id = c.param("id").to_string();
        r.destroy(c, id.as_str())
    });
}

type Check<T> = Box<dyn Fn(&T) -> Result<(), HttpError> + Send + Sync>;

/// A JSON CRUD resource over a [`Store`]. Build it with [`crud_json`].
pub struct JsonCrud<T> {
    store: Arc<Store<T>>,
    check: Option<Check<T>>,
}

/// JSON CRUD over a store, ready for [`resource`].
pub fn crud_json<T>(store: Arc<Store<T>>) -> JsonCrud<T>
where
    T: ToJson + FromJson + Clone + Send + Sync + 'static,
{
    JsonCrud { store, check: None }
}

impl<T> JsonCrud<T>
where
    T: ToJson + FromJson + Clone + Send + Sync + 'static,
{
    /// Checks each value before it is created or updated, as with a
    /// [`Validator`](crate::validate::Validator).
    pub fn validate<F>(mut self, check: F) -> JsonCrud<T>
    where
        F: Fn(&T) -> Result<(), HttpError> + Send + Sync + 'static,
    {
        self.check = Some(Box::new(check));
        self
    }

    fn checked(&self, value: &T) -> HandlerResult {
        match &self.check {
            Some(check) => check(value),
            None => Ok(()),
        }
    }
}

fn parse_id(id: &str) -> Result<u64, HttpError> {
    match id.parse::<u64>() {
        Ok(id) => Ok(id),
        Err(_) => Err(HttpError::not_found("not found")),
    }
}

impl<T> Resource for JsonCrud<T>
where
    T: ToJson + FromJson + Clone + Send + Sync + 'static,
{
    fn index(&self, c: &mut Context) -> HandlerResult {
        let page = c.query_as::<usize>("page")?.unwrap_or(1);
        let per_page = c.query_as::<usize>("per_page")?.unwrap_or(20).min(100);
        let page = self.store.page(page, per_page);
        c.json(200, page);
        Ok(())
    }

    fn show(&self, c: &mut Context, id: &str) -> HandlerResult {
        match self.store.get(parse_id(id)?) {
            Some(record) => {
                c.json(200, record);
                Ok(())
            }
            None => Err(HttpError::not_found("not found")),
        }
    }

    fn create(&self, c: &mut Context) -> HandlerResult {
        let value: T = c.bind_json()?;
        self.checked(&value)?;
        let record = self.store.insert(value)?;
        let location = format!("{}/{}", c.path().trim_end_matches('/'), record.id);
        c.set_header("Location", location.as_str());
        c.json(201, record);
        Ok(())
    }

    fn update(&self, c: &mut Context, id: &str) -> HandlerResult {
        let id = parse_id(id)?;
        let value: T = c.bind_json()?;
        self.checked(&value)?;
        match self.store.update(id, value)? {
            Some(record) => {
                c.json(200, record);
                Ok(())
            }
            None => Err(HttpError::not_found("not found")),
        }
    }

    /// Merges the body's fields into the stored value.
    fn patch(&self, c: &mut Context, id: &str) -> HandlerResult {
        let id = parse_id(id)?;
        let current = match self.store.get(id) {
            Some(record) => record.data,
            None => return Err(HttpError::not_found("not found")),
        };
        let changes = c.json_body()?;
        let fields = match changes {
            Value::Object(fields) => fields,
            _ => return Err(HttpError::bad_request("expected a JSON object")),
        };
        let mut merged = current.to_json();
        for (key, value) in fields {
            merged.set(key.as_str(), value);
        }
        let value = T::from_json(&merged).map_err(HttpError::from)?;
        self.checked(&value)?;
        match self.store.update(id, value)? {
            Some(record) => {
                c.json(200, record);
                Ok(())
            }
            None => Err(HttpError::not_found("not found")),
        }
    }

    fn destroy(&self, c: &mut Context, id: &str) -> HandlerResult {
        if self.store.delete(parse_id(id)?)? {
            c.no_content();
            Ok(())
        } else {
            Err(HttpError::not_found("not found"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    use crate::http::Method;
    use crate::testing::{json_of, TestClient};

    crate::json_struct! {
        #[derive(Clone, Debug)]
        struct Post {
            title: String,
            published: bool,
        }
    }

    fn check(post: &Post) -> Result<(), HttpError> {
        let mut v = crate::validate::Validator::new();
        v.required("title", post.title.as_str())
            .max_len("title", post.title.as_str(), 20);
        v.finish()
    }

    #[test]
    fn json_crud() {
        let mut app = Engine::new();
        let store = Arc::new(Store::<Post>::memory());
        resource(
            &mut app.group("/api"),
            "/posts",
            crud_json(store.clone()).validate(check),
        );
        let client = TestClient::new(app);

        let created = client.post_json(
            "/api/posts",
            crate::json!({"title": "Hello", "published": false}),
        );
        assert_eq!(created.status, 201);
        assert_eq!(created.headers.get("location"), Some("/api/posts/1"));
        assert_eq!(
            json_of(&created).get("title").and_then(|v| v.as_str()),
            Some("Hello")
        );

        assert_eq!(
            client
                .post_json("/api/posts", crate::json!({"title": "", "published": true}))
                .status,
            422
        );
        assert_eq!(
            client
                .post_json("/api/posts", crate::json!({"published": true}))
                .status,
            422
        );

        let shown = client.get("/api/posts/1");
        assert_eq!(shown.status, 200);
        assert_eq!(client.get("/api/posts/9").status, 404);
        assert_eq!(client.get("/api/posts/abc").status, 404);

        let patched = client
            .request(Method::Patch, "/api/posts/1")
            .json(crate::json!({"published": true}))
            .send();
        assert_eq!(patched.status, 200);
        assert_eq!(json_of(&patched).get("published"), Some(&Value::Bool(true)));
        assert_eq!(
            json_of(&patched).get("title").and_then(|v| v.as_str()),
            Some("Hello")
        );

        let put = client.put_json(
            "/api/posts/1",
            crate::json!({"title": "New", "published": false}),
        );
        assert_eq!(
            json_of(&put).get("title").and_then(|v| v.as_str()),
            Some("New")
        );

        let list = json_of(&client.get("/api/posts?per_page=10"));
        assert_eq!(list.get("total"), Some(&Value::Int(1)));
        assert_eq!(client.get("/api/posts?page=x").status, 400);

        assert_eq!(client.delete("/api/posts/1").status, 204);
        assert_eq!(client.delete("/api/posts/1").status, 404);
        assert_eq!(store.count(), 0);
    }

    struct ReadOnly;

    impl Resource for ReadOnly {
        fn index(&self, c: &mut Context) -> HandlerResult {
            c.string(200, "all");
            Ok(())
        }
        fn show(&self, c: &mut Context, id: &str) -> HandlerResult {
            c.string(200, format!("one {}", id).as_str());
            Ok(())
        }
    }

    #[test]
    fn default_handlers_refuse() {
        let mut app = Engine::new();
        resource(&mut app, "/things/", ReadOnly);
        let client = TestClient::new(app);
        assert_eq!(client.get("/things").body_text(), "all");
        assert_eq!(client.get("/things/7").body_text(), "one 7");
        assert_eq!(client.delete("/things/7").status, 405);
        assert_eq!(client.post_json("/things", crate::json!({})).status, 405);
    }
}
