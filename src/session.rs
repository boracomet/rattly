//! Server-side sessions, kept in a store and found by a signed cookie.
//!
//! ```ignore
//! let store = Arc::new(MemoryStore::new());
//! app.use_middleware(sessions(SessionConfig::new(secret, store)));
//! app.get("/visit", |c: &mut Context| {
//!     let count: u64 = c.session().get("visits").and_then(|v| v.parse().ok()).unwrap_or(0) + 1;
//!     c.session().set("visits", count.to_string().as_str());
//!     c.string(200, format!("visit {}", count).as_str());
//! });
//! ```
//!
//! The cookie holds only a random id and its HMAC, so a client can neither
//! read the data nor forge another session's id. Without the `sessions`
//! middleware, `c.session()` gives a session that is never saved.

use crate::context::{Context, Identity};
use crate::cookie::{Cookie, SameSite};
use crate::crypto::{base64url_decode, base64url_encode, random_token, Hmac};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The data of one visitor's session.
#[derive(Clone, Debug, Default)]
pub struct Session {
    id: String,
    data: BTreeMap<String, String>,
    changed: bool,
    destroyed: bool,
    /// Whether it came from the store, and so should be kept alive.
    loaded: bool,
    /// An id that `regenerate` replaced, to delete from the store.
    replaced: Option<String>,
}

impl Session {
    /// A new, empty session with a fresh random id.
    pub fn new() -> Session {
        Session {
            id: random_token(32),
            ..Session::default()
        }
    }

    fn loaded(id: String, data: BTreeMap<String, String>) -> Session {
        Session {
            id,
            data,
            loaded: true,
            ..Session::default()
        }
    }

    pub fn id(&self) -> &str {
        self.id.as_str()
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.data.get(key).map(|value| value.as_str())
    }

    pub fn set(&mut self, key: &str, value: &str) {
        self.data.insert(key.to_string(), value.to_string());
        self.changed = true;
    }

    pub fn remove(&mut self, key: &str) -> Option<String> {
        let removed = self.data.remove(key);
        if removed.is_some() {
            self.changed = true;
        }
        removed
    }

    /// Removes every key, keeping the session itself.
    pub fn clear(&mut self) {
        if !self.data.is_empty() {
            self.data.clear();
            self.changed = true;
        }
    }

    pub fn contains(&self, key: &str) -> bool {
        self.data.contains_key(key)
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Every key and value.
    pub fn data(&self) -> &BTreeMap<String, String> {
        &self.data
    }

    /// Keeps a message for the next request only, such as "Post saved".
    pub fn set_flash(&mut self, kind: &str, message: &str) {
        let key = format!("_flash.{}", kind);
        self.set(key.as_str(), message);
    }

    /// Takes a flash message, so it shows once.
    pub fn take_flash(&mut self, kind: &str) -> Option<String> {
        let key = format!("_flash.{}", kind);
        self.remove(key.as_str())
    }

    /// Gives the session a new id and keeps its data. Do this as a user logs
    /// in, so an id that someone planted before can't follow them.
    pub fn regenerate(&mut self) {
        let old = std::mem::replace(&mut self.id, random_token(32));
        if self.loaded && self.replaced.is_none() {
            self.replaced = Some(old);
        }
        self.changed = true;
    }

    /// Empties the session and deletes it from the store and the browser.
    pub fn destroy(&mut self) {
        self.data.clear();
        self.destroyed = true;
    }
}

/// Where sessions are kept between requests.
pub trait SessionStore: Send + Sync + 'static {
    /// The data of a live session.
    fn load(&self, id: &str) -> Option<BTreeMap<String, String>>;
    /// Keeps a session's data for `ttl`.
    fn save(&self, id: &str, data: &BTreeMap<String, String>, ttl: Duration);
    fn destroy(&self, id: &str);
}

/// Sessions in memory. They are lost when the process ends, and each process
/// has its own, so use one process or another store when that matters.
#[derive(Default)]
pub struct MemoryStore {
    entries: Mutex<HashMap<String, (BTreeMap<String, String>, u64)>>,
    saves: Mutex<u64>,
}

impl MemoryStore {
    pub fn new() -> MemoryStore {
        MemoryStore::default()
    }

    /// How many sessions it holds, expired ones included.
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .map(|entries| entries.len())
            .unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl SessionStore for MemoryStore {
    fn load(&self, id: &str) -> Option<BTreeMap<String, String>> {
        let entries = self.entries.lock().ok()?;
        let (data, expires) = entries.get(id)?;
        if *expires <= crate::time::unix_now() {
            return None;
        }
        Some(data.clone())
    }

    fn save(&self, id: &str, data: &BTreeMap<String, String>, ttl: Duration) {
        let now = crate::time::unix_now();
        let mut entries = match self.entries.lock() {
            Ok(entries) => entries,
            Err(_) => return,
        };
        entries.insert(
            id.to_string(),
            (data.clone(), now.saturating_add(ttl.as_secs())),
        );
        // Sweep out expired sessions now and then.
        if let Ok(mut saves) = self.saves.lock() {
            *saves = saves.wrapping_add(1);
            if *saves % 256 == 0 {
                entries.retain(|_, (_, expires)| *expires > now);
            }
        }
    }

    fn destroy(&self, id: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(id);
        }
    }
}

/// How sessions are kept.
pub struct SessionConfig<S: SessionStore> {
    pub store: Arc<S>,
    /// The cookie's name. Default `rw_session`.
    pub cookie_name: String,
    /// How long an idle session lives. Each request that uses it renews it.
    /// Default 7 days.
    pub ttl: Duration,
    /// Whether the cookie is sent over HTTPS only. Turn it on in production.
    pub secure: bool,
    pub same_site: SameSite,
    signer: Hmac,
}

impl<S: SessionStore> SessionConfig<S> {
    /// `secret` signs the cookie. Use at least 32 random bytes, and keep it
    /// out of the code, as in an environment variable.
    pub fn new(secret: &[u8], store: Arc<S>) -> SessionConfig<S> {
        SessionConfig {
            store,
            cookie_name: "rw_session".to_string(),
            ttl: Duration::from_secs(7 * 24 * 60 * 60),
            secure: false,
            same_site: SameSite::Lax,
            signer: Hmac::new(secret),
        }
    }

    pub fn cookie_name(mut self, name: &str) -> SessionConfig<S> {
        self.cookie_name = name.to_string();
        self
    }

    pub fn ttl(mut self, ttl: Duration) -> SessionConfig<S> {
        self.ttl = ttl;
        self
    }

    pub fn secure(mut self, secure: bool) -> SessionConfig<S> {
        self.secure = secure;
        self
    }

    pub fn same_site(mut self, same_site: SameSite) -> SessionConfig<S> {
        self.same_site = same_site;
        self
    }

    fn sign(&self, id: &str) -> String {
        format!(
            "{}.{}",
            id,
            base64url_encode(&self.signer.sign(id.as_bytes()))
        )
    }

    /// The id in a cookie's value, if its signature holds.
    fn verify(&self, value: &str) -> Option<String> {
        let dot = value.rfind('.')?;
        let (id, signature) = (&value[..dot], &value[dot + 1..]);
        let mac = base64url_decode(signature)?;
        if id.is_empty() || !self.signer.verify(id.as_bytes(), mac.as_slice()) {
            return None;
        }
        Some(id.to_string())
    }
}

/// Middleware that loads the session before the handlers and saves it after.
///
/// A visitor gets a cookie only once their session holds something, so
/// anonymous traffic creates no sessions.
pub fn sessions<S: SessionStore>(
    config: SessionConfig<S>,
) -> impl Fn(&mut Context) + Send + Sync + 'static {
    move |c: &mut Context| {
        let loaded = match c.cookie(config.cookie_name.as_str()) {
            Some(value) => match config.verify(value.as_str()) {
                Some(id) => config
                    .store
                    .load(id.as_str())
                    .map(|data| Session::loaded(id, data)),
                None => None,
            },
            None => None,
        };
        let had_cookie = c.cookie(config.cookie_name.as_str()).is_some();
        c.session = Some(loaded.unwrap_or_else(Session::new));
        c.next();
        let session = match c.session.take() {
            Some(session) => session,
            None => return,
        };
        if let Some(old) = &session.replaced {
            config.store.destroy(old.as_str());
        }
        if session.destroyed {
            if session.loaded {
                config.store.destroy(session.id.as_str());
            }
            if had_cookie {
                c.set_cookie(Cookie::removal(config.cookie_name.as_str()));
            }
            return;
        }
        // Save what changed, and renew what was there, unless it is empty.
        if (session.changed || session.loaded) && !session.data.is_empty() {
            config
                .store
                .save(session.id.as_str(), &session.data, config.ttl);
            let cookie = Cookie::new(
                config.cookie_name.as_str(),
                config.sign(session.id.as_str()).as_str(),
            )
            .max_age(config.ttl.as_secs())
            .secure(config.secure)
            .same_site(config.same_site);
            c.set_cookie(cookie);
        } else if session.loaded && session.data.is_empty() {
            config.store.destroy(session.id.as_str());
            c.set_cookie(Cookie::removal(config.cookie_name.as_str()));
        }
    }
}

impl Context {
    /// The session of this request. Without the `sessions` middleware it is
    /// an empty session that is never saved.
    pub fn session(&mut self) -> &mut Session {
        if self.session.is_none() {
            self.session = Some(Session::new());
        }
        match &mut self.session {
            Some(session) => session,
            None => unreachable!(),
        }
    }

    /// Gives the session a new id, keeping its data. See [`Session::regenerate`].
    pub fn regenerate_session(&mut self) {
        self.session().regenerate();
    }

    /// Deletes the session. See [`Session::destroy`].
    pub fn destroy_session(&mut self) {
        self.session().destroy();
    }
}

const USER_ID: &str = "_auth.id";
const USER_NAME: &str = "_auth.name";
const USER_ROLES: &str = "_auth.roles";

/// Logs a user in: keeps their identity in a new session and sets it on this
/// request. Roles must not contain commas.
pub fn login(c: &mut Context, identity: Identity) {
    let session = c.session();
    session.regenerate();
    session.set(USER_ID, identity.id.as_str());
    session.set(USER_NAME, identity.name.as_str());
    session.set(USER_ROLES, identity.roles.join(",").as_str());
    c.set_identity(identity);
}

/// Logs out: deletes the session and clears the identity.
pub fn logout(c: &mut Context) {
    c.destroy_session();
    c.clear_identity();
}

/// Middleware that sets the identity of a user who logged in with [`login`].
/// Put it after `sessions`, and before `require_auth` or any role check.
pub fn load_identity_from_session() -> impl Fn(&mut Context) + Send + Sync + 'static {
    |c: &mut Context| {
        let identity = {
            let session = c.session();
            match session.get(USER_ID) {
                Some(id) => {
                    let roles = session.get(USER_ROLES).unwrap_or("");
                    Some(Identity {
                        id: id.to_string(),
                        name: session.get(USER_NAME).unwrap_or("").to_string(),
                        roles: roles
                            .split(',')
                            .filter(|role| !role.is_empty())
                            .map(|role| role.to_string())
                            .collect(),
                    })
                }
                None => None,
            }
        };
        if let Some(identity) = identity {
            c.set_identity(identity);
        }
        c.next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::testing::TestClient;

    const SECRET: &[u8] = b"a test secret that is long enough to sign with";

    fn app(store: Arc<MemoryStore>) -> TestClient {
        let mut app = Engine::new();
        app.use_middleware(sessions(SessionConfig::new(SECRET, store)));
        app.use_middleware(load_identity_from_session());
        app.get("/count", |c: &mut Context| {
            let count: u64 = c
                .session()
                .get("n")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
                + 1;
            c.session().set("n", count.to_string().as_str());
            c.string(200, count.to_string().as_str());
        });
        app.get("/peek", |c: &mut Context| {
            let text = c.session().get("n").unwrap_or("none").to_string();
            c.string(200, text.as_str());
        });
        app.post("/login", |c: &mut Context| {
            login(c, Identity::new("7", "Ada", &["admin", "editor"]));
            c.string(200, "ok");
        });
        app.post("/logout", |c: &mut Context| {
            logout(c);
            c.string(200, "bye");
        });
        app.get("/me", |c: &mut Context| {
            let text = match c.identity() {
                Some(identity) => format!(
                    "{} {} {}",
                    identity.id,
                    identity.name,
                    identity.roles.join("+")
                ),
                None => "anonymous".to_string(),
            };
            c.string(200, text.as_str());
        });
        app.post("/flash", |c: &mut Context| {
            c.session().set_flash("notice", "saved");
            c.redirect(303, "/show");
        });
        app.get("/show", |c: &mut Context| {
            let text = c.session().take_flash("notice").unwrap_or_default();
            c.string(200, text.as_str());
        });
        TestClient::new(app)
    }

    #[test]
    fn keeps_data_between_requests() {
        let store = Arc::new(MemoryStore::new());
        let client = app(store.clone());
        assert_eq!(client.get("/count").body_text(), "1");
        assert_eq!(client.get("/count").body_text(), "2");
        assert_eq!(client.get("/count").body_text(), "3");
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn anonymous_visits_make_no_session() {
        let store = Arc::new(MemoryStore::new());
        let client = app(store.clone());
        let response = client.get("/peek");
        assert_eq!(response.body_text(), "none");
        assert!(response.headers.get("set-cookie").is_none());
        assert!(store.is_empty());
    }

    #[test]
    fn rejects_forged_and_unknown_ids() {
        let store = Arc::new(MemoryStore::new());
        let client = app(store.clone());
        client.get("/count");
        let cookie = client.cookie("rw_session").unwrap();
        let id = cookie.split('.').next().unwrap().to_string();
        // A bare id, a wrong signature and an id signed with another key.
        for forged in [
            id.clone(),
            format!("{}.AAAA", id),
            SessionConfig::new(b"other", store.clone()).sign(id.as_str()),
        ] {
            let response = client
                .request(crate::Method::Get, "/peek")
                .header("Cookie", format!("rw_session={}", forged).as_str())
                .send();
            assert_eq!(response.body_text(), "none", "accepted {}", forged);
        }
        let good = client
            .request(crate::Method::Get, "/peek")
            .header("Cookie", format!("rw_session={}", cookie).as_str())
            .send();
        assert_eq!(good.body_text(), "1");
    }

    #[test]
    fn login_regenerates_and_logout_destroys() {
        let store = Arc::new(MemoryStore::new());
        let client = app(store.clone());
        client.get("/count");
        let before = client.cookie("rw_session").unwrap();
        assert_eq!(client.get("/me").body_text(), "anonymous");
        assert_eq!(client.post_form("/login", &[]).status, 200);
        let after = client.cookie("rw_session").unwrap();
        assert_ne!(before, after, "login must change the session id");
        assert_eq!(store.len(), 1, "the old session is deleted");
        assert_eq!(client.get("/me").body_text(), "7 Ada admin+editor");
        // Data from before the login survives it.
        assert_eq!(client.get("/peek").body_text(), "1");

        let response = client.post_form("/logout", &[]);
        assert!(response
            .headers
            .get("set-cookie")
            .unwrap()
            .contains("Max-Age=0"));
        assert!(store.is_empty());
        assert_eq!(client.get("/me").body_text(), "anonymous");
        // The old cookie no longer works.
        let replay = client
            .request(crate::Method::Get, "/me")
            .header("Cookie", format!("rw_session={}", after).as_str())
            .send();
        assert_eq!(replay.body_text(), "anonymous");
    }

    #[test]
    fn flash_shows_once() {
        let client = app(Arc::new(MemoryStore::new()));
        assert_eq!(client.post_form("/flash", &[]).status, 303);
        assert_eq!(client.get("/show").body_text(), "saved");
        assert_eq!(client.get("/show").body_text(), "");
    }

    #[test]
    fn memory_store_expires() {
        let store = MemoryStore::new();
        let mut data = BTreeMap::new();
        data.insert("k".to_string(), "v".to_string());
        store.save("live", &data, Duration::from_secs(60));
        store.save("dead", &data, Duration::from_secs(0));
        assert!(store.load("live").is_some());
        assert!(store.load("dead").is_none());
        store.destroy("live");
        assert!(store.load("live").is_none());
    }

    #[test]
    fn session_without_middleware_is_transient() {
        let mut app = Engine::new();
        app.get("/", |c: &mut Context| {
            c.session().set("a", "b");
            let text = c.session().get("a").unwrap_or("").to_string();
            c.string(200, text.as_str());
        });
        let client = TestClient::new(app);
        let response = client.get("/");
        assert_eq!(response.body_text(), "b");
        assert!(response.headers.get("set-cookie").is_none());
    }
}
