//! Serving files from disk, with caching headers.

use crate::context::Context;
use crate::engine::{Engine, Routes};
use crate::error::{HandlerResult, HttpError};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// How a folder is served.
#[derive(Clone, Debug)]
pub struct StaticOptions {
    /// The `Cache-Control` header. Default `public, max-age=3600`.
    pub cache_control: String,
    /// Whether a folder serves its `index.html`. Default true.
    pub index: bool,
}

impl Default for StaticOptions {
    fn default() -> StaticOptions {
        StaticOptions {
            cache_control: "public, max-age=3600".to_string(),
            index: true,
        }
    }
}

/// The media type of a file, by its extension.
pub fn mime_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "txt" | "md" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "xml" => "application/xml",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Turns a request's path into one inside `root`, or `None` if it tries to
/// leave it, names a hidden file or holds odd characters.
fn safe_join(root: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for segment in relative.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".."
            || segment.starts_with('.')
            || segment.contains('\\')
            || segment.contains('\0')
            || segment.contains(':')
        {
            return None;
        }
        path.push(segment);
    }
    Some(path)
}

fn not_found() -> HttpError {
    HttpError::not_found("not found")
}

/// Sends one file, answering `304 Not Modified` when the client's copy is
/// current.
fn send_file(c: &mut Context, path: &Path, cache_control: &str) -> HandlerResult {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return Err(not_found()),
    };
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let etag = format!("\"{:x}-{:x}\"", metadata.len(), modified);
    let last_modified = crate::time::http_date(modified);
    c.set_header("ETag", etag.as_str());
    c.set_header("Last-Modified", last_modified.as_str());
    if !cache_control.is_empty() {
        c.set_header("Cache-Control", cache_control);
    }
    let fresh = match c.header("if-none-match") {
        Some(tags) => tags.split(',').any(|tag| {
            let tag = tag.trim();
            tag == "*" || tag == etag.as_str() || tag.strip_prefix("W/") == Some(etag.as_str())
        }),
        None => c.header("if-modified-since") == Some(last_modified.as_str()),
    };
    if fresh {
        c.status(304);
        c.response.body.clear();
        return Ok(());
    }
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(_) => return Err(not_found()),
    };
    c.data(200, mime_type(path), data);
    Ok(())
}

/// A handler that serves the files of a folder. Route it with a wildcard
/// named `path`:
///
/// ```ignore
/// app.get("/static/*path", serve_dir("public"));
/// ```
pub fn serve_dir(dir: &str) -> impl Fn(&mut Context) -> HandlerResult + Send + Sync + 'static {
    serve_dir_with(dir, StaticOptions::default())
}

/// [`serve_dir`] with options.
pub fn serve_dir_with(
    dir: &str,
    options: StaticOptions,
) -> impl Fn(&mut Context) -> HandlerResult + Send + Sync + 'static {
    let root = PathBuf::from(dir);
    move |c: &mut Context| {
        let relative = c.param("path").to_string();
        let mut path = match safe_join(&root, relative.as_str()) {
            Some(path) => path,
            None => return Err(not_found()),
        };
        if path.is_dir() {
            if !options.index {
                return Err(not_found());
            }
            path.push("index.html");
        }
        // A link inside the folder must not lead out of it.
        let (canonical_root, canonical) =
            match (std::fs::canonicalize(&root), std::fs::canonicalize(&path)) {
                (Ok(root), Ok(path)) => (root, path),
                _ => return Err(not_found()),
            };
        if !canonical.starts_with(&canonical_root) {
            return Err(not_found());
        }
        send_file(c, &canonical, options.cache_control.as_str())
    }
}

/// A handler that always serves one file, as `app.get("/", serve_file("public/index.html"))`.
pub fn serve_file(path: &str) -> impl Fn(&mut Context) -> HandlerResult + Send + Sync + 'static {
    let path = PathBuf::from(path);
    move |c: &mut Context| send_file(c, &path, "no-cache")
}

impl Context {
    /// Sends a file from disk as the response.
    pub fn file(&mut self, path: &str) -> HandlerResult {
        send_file(self, Path::new(path), "no-cache")
    }

    /// Sends a file as a download, under the name `filename`.
    pub fn attachment(&mut self, path: &str, filename: &str) -> HandlerResult {
        send_file(self, Path::new(path), "no-cache")?;
        let safe = crate::form::sanitize_filename(filename);
        let ascii: String = safe
            .chars()
            .map(|c| {
                if c.is_ascii() && c != '"' && c != '\\' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let value = format!(
            "attachment; filename=\"{}\"; filename*=UTF-8''{}",
            ascii,
            crate::url::encode_component(safe.as_str())
        );
        self.set_header("Content-Disposition", value.as_str());
        Ok(())
    }
}

impl Engine {
    /// Serves a folder under a prefix: `app.static_dir("/static", "public")`
    /// serves `public/app.css` at `/static/app.css`.
    pub fn static_dir(&mut self, prefix: &str, dir: &str) {
        let pattern = format!("{}/*path", prefix.trim_end_matches('/'));
        self.get(pattern.as_str(), serve_dir(dir));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Method;
    use crate::testing::TestClient;

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rattle-web-static-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("css")).unwrap();
        std::fs::write(dir.join("css/app.css"), "body{}").unwrap();
        std::fs::write(dir.join("index.html"), "<h1>home</h1>").unwrap();
        std::fs::write(dir.join(".env"), "SECRET=1").unwrap();
        dir
    }

    #[test]
    fn serves_a_folder() {
        let dir = folder();
        let mut app = Engine::new();
        app.static_dir("/static", dir.to_str().unwrap());
        let file = dir.join("css/app.css");
        let file_text = file.to_str().unwrap().to_string();
        app.get("/download", move |c: &mut Context| {
            c.attachment(file_text.as_str(), "rapor ü.css")
        });
        let client = TestClient::new(app);

        let response = client.get("/static/css/app.css");
        assert_eq!(response.status, 200);
        assert_eq!(response.body_text(), "body{}");
        assert_eq!(
            response.headers.get("content-type"),
            Some("text/css; charset=utf-8")
        );
        let etag = response.headers.get("etag").unwrap().to_string();

        let cached = client
            .request(Method::Get, "/static/css/app.css")
            .header("If-None-Match", etag.as_str())
            .send();
        assert_eq!(cached.status, 304);
        assert!(cached.body.is_empty());

        assert_eq!(client.get("/static/").body_text(), "<h1>home</h1>");
        assert_eq!(client.get("/static/.env").status, 404);
        assert_eq!(client.get("/static/../Cargo.toml").status, 404);
        assert_eq!(client.get("/static/css/%2E%2E/%2E%2E/x").status, 404);
        assert_eq!(client.get("/static/missing.js").status, 404);
        assert_eq!(
            client
                .request(Method::Head, "/static/css/app.css")
                .send()
                .status,
            200
        );

        let download = client.get("/download");
        assert_eq!(
            download.headers.get("content-disposition"),
            Some("attachment; filename=\"rapor _.css\"; filename*=UTF-8''rapor%20%C3%BC.css")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn knows_types() {
        assert_eq!(mime_type(Path::new("a/b.PNG")), "image/png");
        assert_eq!(
            mime_type(Path::new("x.unknown")),
            "application/octet-stream"
        );
        assert_eq!(
            safe_join(Path::new("/r"), "a/./b"),
            Some(PathBuf::from("/r/a/b"))
        );
        assert_eq!(safe_join(Path::new("/r"), "a/../b"), None);
    }
}
