//! # rattle-web
//!
//! A web framework for [Rattle](https://github.com/anthropics/rattle), in the
//! spirit of Go's Gin: a fast router, middleware, JSON, forms, templates,
//! sessions and role-based access control, with no dependencies beyond `std`.
//!
//! It is written in Rattle's Rust dialect, and is at an early stage.
//!
//! ```ignore
//! use rattle_web::prelude::*;
//!
//! fn main() {
//!     let mut app = Engine::default();
//!     app.get("/ping", |c: &mut Context| c.json(200, json!({"message": "pong"})));
//!     app.get("/users/:id", |c: &mut Context| -> HandlerResult {
//!         let id: u64 = c.param_as("id")?;
//!         c.json(200, json!({"id": id}));
//!         Ok(())
//!     });
//!     app.run("0.0.0.0:8080").unwrap();
//! }
//! ```

pub mod auth;
pub mod context;
pub mod cookie;
pub mod crypto;
pub mod csrf;
pub mod engine;
pub mod error;
pub mod form;
pub mod http;
pub mod json;
pub mod jwt;
pub mod middleware;
pub mod rbac;
pub mod resource;
pub mod router;
pub mod session;
pub mod static_files;
pub mod store;
pub mod template;
pub mod testing;
pub mod time;
pub mod url;
pub mod validate;

pub use context::{Context, Identity};
pub use engine::{Config, Engine, Group, Handler, Routes, Service};
pub use error::{HandlerResult, HttpError};
pub use http::{Method, Request, Response};
pub use json::{FromJson, JsonError, ToJson, Value};

/// The names that most applications use.
pub mod prelude {
    pub use crate::context::{Context, Identity};
    pub use crate::cookie::{Cookie, SameSite};
    pub use crate::engine::{Config, Engine, Group, Routes};
    pub use crate::error::{HandlerResult, HttpError};
    pub use crate::http::{Method, Request, Response};
    pub use crate::json::{FromJson, JsonError, ToJson, Value};
    pub use crate::middleware::*;
    pub use crate::{json, json_struct};
}
