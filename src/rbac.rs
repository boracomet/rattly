//! Role-based access control.
//!
//! Roles grant permissions, and a role may inherit another's. A permission is
//! text such as `posts:write`. A grant may end in `:*` to cover everything
//! under it, and `*` alone covers everything.
//!
//! ```ignore
//! let rbac = Arc::new(
//!     Rbac::new()
//!         .role("viewer", &["posts:read"])
//!         .role("editor", &["posts:write", "comments:*"])
//!         .inherit("editor", "viewer")
//!         .role("admin", &["*"]),
//! );
//! app.with(require_permission(rbac.clone(), "posts:write")).post("/posts", create_post);
//! app.with(require_role("admin")).get("/admin", dashboard);
//! ```
//!
//! For checks that depend on the resource, such as "only its author may edit
//! a post", implement [`Policy`] and call [`authorize`] in the handler.

use crate::context::{Context, Identity};
use crate::error::HttpError;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
struct Role {
    permissions: Vec<String>,
    parents: Vec<String>,
}

/// Roles, their permissions and what they inherit.
#[derive(Clone, Debug, Default)]
pub struct Rbac {
    roles: BTreeMap<String, Role>,
}

/// Whether a granted permission covers a wanted one.
pub fn permission_matches(granted: &str, wanted: &str) -> bool {
    if wanted.is_empty() {
        return false;
    }
    if granted == "*" || granted == wanted {
        return true;
    }
    match granted.strip_suffix('*') {
        Some(prefix) if prefix.ends_with(':') => {
            wanted.starts_with(prefix) && wanted.len() > prefix.len()
        }
        _ => false,
    }
}

impl Rbac {
    pub fn new() -> Rbac {
        Rbac::default()
    }

    /// Grants permissions to a role, creating it if needed.
    pub fn role(mut self, name: &str, permissions: &[&str]) -> Rbac {
        let role = self.roles.entry(name.to_string()).or_default();
        for permission in permissions {
            if !role
                .permissions
                .iter()
                .any(|own| own.as_str() == *permission)
            {
                role.permissions.push(permission.to_string());
            }
        }
        self
    }

    /// Makes `role` inherit every permission of `parent`.
    pub fn inherit(mut self, role: &str, parent: &str) -> Rbac {
        self.roles.entry(parent.to_string()).or_default();
        let entry = self.roles.entry(role.to_string()).or_default();
        if !entry.parents.iter().any(|own| own.as_str() == parent) {
            entry.parents.push(parent.to_string());
        }
        self
    }

    /// Every role it knows.
    pub fn roles(&self) -> Vec<String> {
        self.roles.keys().cloned().collect()
    }

    /// The permissions of a role, inherited ones included, sorted.
    pub fn permissions_of(&self, role: &str) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut permissions = BTreeSet::new();
        let mut pending = vec![role.to_string()];
        while let Some(name) = pending.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(entry) = self.roles.get(name.as_str()) {
                for permission in entry.permissions.iter() {
                    permissions.insert(permission.clone());
                }
                for parent in entry.parents.iter() {
                    pending.push(parent.clone());
                }
            }
        }
        permissions.into_iter().collect()
    }

    /// Whether a role, with what it inherits, has a permission.
    pub fn role_can(&self, role: &str, permission: &str) -> bool {
        self.permissions_of(role)
            .iter()
            .any(|granted| permission_matches(granted.as_str(), permission))
    }

    /// Whether any of an identity's roles has a permission.
    pub fn can(&self, identity: &Identity, permission: &str) -> bool {
        identity
            .roles
            .iter()
            .any(|role| self.role_can(role.as_str(), permission))
    }
}

impl Context {
    /// Whether this request's identity has a permission. An anonymous request
    /// has none.
    pub fn can(&self, rbac: &Rbac, permission: &str) -> bool {
        match self.identity() {
            Some(identity) => rbac.can(identity, permission),
            None => false,
        }
    }
}

fn deny(c: &mut Context) {
    if c.identity().is_none() {
        c.fail(HttpError::unauthorized("authentication required"));
    } else {
        c.fail(HttpError::forbidden("you do not have access to this"));
    }
}

/// Middleware that lets through only an identity with this role: 401 for an
/// anonymous request, 403 for one without the role.
pub fn require_role(role: &str) -> impl Fn(&mut Context) + Send + Sync + 'static {
    let role = role.to_string();
    move |c: &mut Context| {
        if c.identity()
            .map_or(false, |identity| identity.has_role(role.as_str()))
        {
            c.next();
        } else {
            deny(c);
        }
    }
}

/// Middleware that lets through an identity with any of these roles.
pub fn require_any_role(roles: &[&str]) -> impl Fn(&mut Context) + Send + Sync + 'static {
    let roles: Vec<String> = roles.iter().map(|role| role.to_string()).collect();
    move |c: &mut Context| {
        let allowed = match c.identity() {
            Some(identity) => roles.iter().any(|role| identity.has_role(role.as_str())),
            None => false,
        };
        if allowed {
            c.next();
        } else {
            deny(c);
        }
    }
}

/// Middleware that lets through an identity with a permission.
pub fn require_permission(
    rbac: Arc<Rbac>,
    permission: &str,
) -> impl Fn(&mut Context) + Send + Sync + 'static {
    let permission = permission.to_string();
    move |c: &mut Context| {
        if c.can(rbac.as_ref(), permission.as_str()) {
            c.next();
        } else {
            deny(c);
        }
    }
}

/// A rule about who may act on a resource, such as an author on their post.
///
/// ```ignore
/// struct PostPolicy;
/// impl Policy<Post> for PostPolicy {
///     fn allows(&self, who: &Identity, action: &str, post: &Post) -> bool {
///         who.has_role("admin") || (action != "delete" && post.author_id == who.id)
///     }
/// }
/// authorize(c, &PostPolicy, "update", &post)?;
/// ```
pub trait Policy<T> {
    fn allows(&self, identity: &Identity, action: &str, resource: &T) -> bool;
}

/// Checks a policy for this request: 401 if anonymous, 403 if not allowed.
pub fn authorize<T, P: Policy<T>>(
    c: &Context,
    policy: &P,
    action: &str,
    resource: &T,
) -> Result<(), HttpError> {
    match c.identity() {
        None => Err(HttpError::unauthorized("authentication required")),
        Some(identity) => {
            if policy.allows(identity, action, resource) {
                Ok(())
            } else {
                Err(HttpError::forbidden("you do not have access to this"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::error::HandlerResult;
    use crate::testing::TestClient;

    fn rbac() -> Rbac {
        Rbac::new()
            .role("viewer", &["posts:read"])
            .role("editor", &["posts:write", "comments:*"])
            .inherit("editor", "viewer")
            .role("admin", &["*"])
            .inherit("chief", "editor")
    }

    #[test]
    fn matches_wildcards() {
        assert!(permission_matches("*", "anything:at:all"));
        assert!(permission_matches("posts:*", "posts:read"));
        assert!(permission_matches("posts:*", "posts:comments:write"));
        assert!(!permission_matches("posts:*", "posts:"));
        assert!(!permission_matches("posts:*", "postsx:read"));
        assert!(!permission_matches("posts:*", "users:read"));
        assert!(!permission_matches("posts:read", "posts:write"));
        assert!(!permission_matches("post*", "posts:read"));
        assert!(!permission_matches("*", ""));
    }

    #[test]
    fn inherits_permissions() {
        let rbac = rbac();
        assert_eq!(
            rbac.permissions_of("editor"),
            vec!["comments:*", "posts:read", "posts:write"]
        );
        assert!(rbac.role_can("chief", "posts:read"), "two levels deep");
        assert!(rbac.role_can("editor", "comments:delete"));
        assert!(!rbac.role_can("viewer", "posts:write"));
        assert!(rbac.role_can("admin", "users:delete"));
        assert!(!rbac.role_can("nobody", "posts:read"));
        let reader = Identity::new("1", "R", &["viewer"]);
        assert!(rbac.can(&reader, "posts:read"));
        assert!(!rbac.can(&reader, "posts:write"));
        assert!(!rbac.can(&Identity::new("2", "N", &[]), "posts:read"));
    }

    #[test]
    fn survives_cycles() {
        let rbac = Rbac::new()
            .role("a", &["x"])
            .role("b", &["y"])
            .inherit("a", "b")
            .inherit("b", "a");
        assert_eq!(rbac.permissions_of("a"), vec!["x", "y"]);
    }

    struct Post {
        author: String,
    }

    struct PostPolicy;

    impl Policy<Post> for PostPolicy {
        fn allows(&self, who: &Identity, action: &str, post: &Post) -> bool {
            who.has_role("admin") || (action == "update" && post.author == who.id)
        }
    }

    fn client() -> TestClient {
        let rbac = Arc::new(rbac());
        let mut app = Engine::new();
        // A stand-in for real authentication: `X-Roles: a,b` as user `X-User`.
        app.use_middleware(|c: &mut Context| {
            if let Some(user) = c.header("x-user").map(|u| u.to_string()) {
                let roles: Vec<String> = c
                    .header("x-roles")
                    .unwrap_or("")
                    .split(',')
                    .filter(|r| !r.is_empty())
                    .map(|r| r.to_string())
                    .collect();
                c.set_identity(Identity {
                    id: user.clone(),
                    name: user,
                    roles,
                });
            }
            c.next();
        });
        app.with(require_role("admin"))
            .get("/admin", |c: &mut Context| c.string(200, "admin"));
        app.with(require_any_role(&["editor", "admin"]))
            .get("/desk", |c: &mut Context| c.string(200, "desk"));
        app.with(require_permission(rbac.clone(), "posts:write"))
            .post("/posts", |c: &mut Context| c.string(201, "made"));
        app.put("/posts/:author", |c: &mut Context| -> HandlerResult {
            let post = Post {
                author: c.param("author").to_string(),
            };
            authorize(c, &PostPolicy, "update", &post)?;
            c.string(200, "updated");
            Ok(())
        });
        TestClient::new(app)
    }

    fn as_user(
        client: &TestClient,
        method: crate::Method,
        path: &str,
        user: &str,
        roles: &str,
    ) -> u16 {
        client
            .request(method, path)
            .header("X-User", user)
            .header("X-Roles", roles)
            .send()
            .status
    }

    #[test]
    fn guards_routes() {
        let client = client();
        use crate::Method::{Get, Post, Put};
        assert_eq!(client.get("/admin").status, 401);
        assert_eq!(as_user(&client, Get, "/admin", "1", "editor"), 403);
        assert_eq!(as_user(&client, Get, "/admin", "1", "editor,admin"), 200);
        assert_eq!(as_user(&client, Get, "/desk", "1", "editor"), 200);
        assert_eq!(as_user(&client, Get, "/desk", "1", "viewer"), 403);
        assert_eq!(as_user(&client, Post, "/posts", "1", "viewer"), 403);
        assert_eq!(as_user(&client, Post, "/posts", "1", "chief"), 201);
        assert_eq!(as_user(&client, Post, "/posts", "1", "admin"), 201);
        assert_eq!(client.request(Post, "/posts").send().status, 401);
        assert_eq!(as_user(&client, Put, "/posts/ada", "ada", ""), 200);
        assert_eq!(as_user(&client, Put, "/posts/ada", "bob", "editor"), 403);
        assert_eq!(as_user(&client, Put, "/posts/ada", "root", "admin"), 200);
        assert_eq!(client.request(Put, "/posts/ada").send().status, 401);
    }
}
