//! HTML forms: urlencoded bodies, multipart bodies and file uploads.

use crate::context::Context;
use crate::error::HttpError;
use crate::json::{FromJson, Value};
use crate::url::Values;
use std::path::{Path, PathBuf};

/// The most parts that one multipart body may have.
pub const MAX_PARTS: usize = 256;

/// A file from a multipart form.
#[derive(Clone, Debug, PartialEq)]
pub struct UploadedFile {
    /// The form field that held it.
    pub field: String,
    /// The browser's name for it, stripped of any folders and odd characters.
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

impl UploadedFile {
    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// The file's extension, lowercased, as `png`, if it has one.
    pub fn extension(&self) -> Option<String> {
        let at = self.filename.rfind('.')?;
        let extension = &self.filename.as_str()[at + 1..];
        if extension.is_empty() {
            None
        } else {
            Some(extension.to_ascii_lowercase())
        }
    }

    /// Saves the file in a folder under its own name, adding `-1`, `-2` and
    /// so on if that is taken. It never writes outside the folder.
    pub fn save_to(&self, dir: &str) -> std::io::Result<PathBuf> {
        self.save_as(dir, self.filename.as_str())
    }

    /// Saves the file in a folder under another name, which is sanitized too.
    pub fn save_as(&self, dir: &str, name: &str) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let name = sanitize_filename(name);
        let (stem, extension) = match name.as_str().rfind('.') {
            Some(at) if at > 0 => (
                name.as_str()[..at].to_string(),
                name.as_str()[at..].to_string(),
            ),
            _ => (name.clone(), String::new()),
        };
        for attempt in 0..1000u32 {
            let candidate = if attempt == 0 {
                name.clone()
            } else {
                format!("{}-{}{}", stem, attempt, extension)
            };
            let path = Path::new(dir).join(candidate.as_str());
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path);
            match file {
                Ok(mut file) => {
                    use std::io::Write;
                    file.write_all(self.data.as_slice())?;
                    return Ok(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "too many files of that name",
        ))
    }
}

/// A parsed `multipart/form-data` body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Multipart {
    /// The parts that weren't files.
    pub fields: Values,
    pub files: Vec<UploadedFile>,
}

impl Multipart {
    /// The first file of a field.
    pub fn file(&self, field: &str) -> Option<&UploadedFile> {
        self.files.iter().find(|file| file.field.as_str() == field)
    }
}

/// Keeps only the last path component of a name, without control characters,
/// leading dots or characters that file systems refuse. It is never empty.
pub fn sanitize_filename(name: &str) -> String {
    let last = name.rsplit(|c| c == '/' || c == '\\').next().unwrap_or("");
    let mut out = String::new();
    for c in last.chars() {
        if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            continue;
        }
        out.push(c);
    }
    let trimmed = out.as_str().trim().trim_start_matches('.').to_string();
    let mut result = String::new();
    for c in trimmed.chars() {
        if result.len() + c.len_utf8() > 200 {
            break;
        }
        result.push(c);
    }
    if result.is_empty() {
        "upload".to_string()
    } else {
        result
    }
}

/// A parameter of a header value, as `boundary` in a content type.
fn header_param(value: &str, name: &str) -> Option<String> {
    let mut rest = match value.find(';') {
        Some(at) => &value[at + 1..],
        None => return None,
    };
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        rest = &rest[eq + 1..];
        let parsed;
        if let Some(quoted) = rest.strip_prefix('"') {
            let mut text = String::new();
            let mut chars = quoted.char_indices();
            let mut end = None;
            while let Some((index, c)) = chars.next() {
                if c == '\\' {
                    if let Some((_, escaped)) = chars.next() {
                        text.push(escaped);
                    }
                } else if c == '"' {
                    end = Some(index);
                    break;
                } else {
                    text.push(c);
                }
            }
            let end = end?;
            parsed = text;
            rest = &quoted[end + 1..];
            rest = match rest.find(';') {
                Some(at) => &rest[at + 1..],
                None => "",
            };
        } else {
            let end = rest.find(';').unwrap_or(rest.len());
            parsed = rest[..end].trim().to_string();
            rest = if end < rest.len() {
                &rest[end + 1..]
            } else {
                ""
            };
        }
        if key.eq_ignore_ascii_case(name) {
            return Some(parsed);
        }
    }
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from > haystack.len() || haystack.len() - from < needle.len() {
        return None;
    }
    let last = haystack.len() - needle.len();
    let mut index = from;
    while index <= last {
        if &haystack[index..index + needle.len()] == needle {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// Parses a multipart body with its boundary.
pub fn parse_multipart(body: &[u8], boundary: &str) -> Result<Multipart, HttpError> {
    let bad =
        |reason: &str| HttpError::bad_request(format!("bad multipart body: {}", reason).as_str());
    if boundary.is_empty() || boundary.len() > 70 {
        return Err(bad("a bad boundary"));
    }
    let delimiter = format!("--{}", boundary).into_bytes();
    let mut separator = b"\r\n".to_vec();
    separator.extend_from_slice(delimiter.as_slice());

    let mut at = match find(body, delimiter.as_slice(), 0) {
        Some(at) => at + delimiter.len(),
        None => return Err(bad("no boundary")),
    };
    let mut result = Multipart::default();
    let mut parts = 0usize;
    loop {
        if body.len() >= at + 2 && &body[at..at + 2] == b"--" {
            return Ok(result);
        }
        if body.len() < at + 2 || &body[at..at + 2] != b"\r\n" {
            return Err(bad("expected a line break after the boundary"));
        }
        at += 2;
        parts += 1;
        if parts > MAX_PARTS {
            return Err(HttpError::new(413, "too many parts in the form"));
        }
        let head_end = match find(body, b"\r\n\r\n", at) {
            Some(end) => end,
            None => return Err(bad("a part with no blank line after its headers")),
        };
        let head = match std::str::from_utf8(&body[at..head_end]) {
            Ok(head) => head,
            Err(_) => return Err(bad("headers that are not UTF-8")),
        };
        let data_start = head_end + 4;
        let data_end = match find(body, separator.as_slice(), data_start) {
            Some(end) => end,
            None => return Err(bad("a part with no closing boundary")),
        };
        let data = &body[data_start..data_end];
        at = data_end + separator.len();

        let mut disposition = None;
        let mut content_type = "text/plain".to_string();
        for line in head.split("\r\n") {
            let colon = match line.find(':') {
                Some(colon) => colon,
                None => continue,
            };
            let name = line[..colon].trim();
            let value = line[colon + 1..].trim();
            if name.eq_ignore_ascii_case("content-disposition") {
                disposition = Some(value.to_string());
            } else if name.eq_ignore_ascii_case("content-type") {
                content_type = value.to_string();
            }
        }
        let disposition = match disposition {
            Some(disposition) => disposition,
            None => return Err(bad("a part with no Content-Disposition")),
        };
        if !disposition
            .as_str()
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("form-data")
        {
            return Err(bad("a part that isn't form-data"));
        }
        let field = match header_param(disposition.as_str(), "name") {
            Some(field) => field,
            None => return Err(bad("a part with no name")),
        };
        match header_param(disposition.as_str(), "filename") {
            Some(filename) => result.files.push(UploadedFile {
                field,
                filename: sanitize_filename(filename.as_str()),
                content_type,
                data: data.to_vec(),
            }),
            None => match std::str::from_utf8(data) {
                Ok(text) => result.fields.push(field.as_str(), text),
                Err(_) => return Err(bad("a text field that is not UTF-8")),
            },
        }
    }
}

impl Context {
    /// The fields of a urlencoded or multipart form body. An empty body has
    /// no fields, and any other type of body is a 415 error.
    pub fn form(&mut self) -> Result<Values, HttpError> {
        if let Some(values) = &self.form_cache {
            return Ok(values.clone());
        }
        let kind = self.request.content_type();
        let values = if kind.as_str() == "application/x-www-form-urlencoded" {
            match std::str::from_utf8(self.request.body.as_slice()) {
                Ok(text) => Values::parse(text),
                Err(_) => return Err(HttpError::bad_request("the form is not UTF-8")),
            }
        } else if kind.as_str() == "multipart/form-data" {
            self.multipart()?.fields
        } else if self.request.body.is_empty() {
            Values::new()
        } else {
            return Err(HttpError::new(415, "expected a form body"));
        };
        self.form_cache = Some(values.clone());
        Ok(values)
    }

    /// One field of the form, if the body is a form that has it.
    pub fn form_value(&mut self, name: &str) -> Option<String> {
        match self.form() {
            Ok(values) => values.get(name).map(|value| value.to_string()),
            Err(_) => None,
        }
    }

    /// The fields and files of a `multipart/form-data` body.
    pub fn multipart(&self) -> Result<Multipart, HttpError> {
        let header = self.request.headers.get("content-type").unwrap_or("");
        if self.request.content_type().as_str() != "multipart/form-data" {
            return Err(HttpError::new(415, "expected multipart/form-data"));
        }
        let boundary = match header_param(header, "boundary") {
            Some(boundary) => boundary,
            None => return Err(HttpError::bad_request("the multipart body has no boundary")),
        };
        parse_multipart(self.request.body.as_slice(), boundary.as_str())
    }

    /// The form as a JSON object, converted to `T`. Each field is a string,
    /// or a list of strings if it repeats, so `T`'s fields are `String`,
    /// `Option<String>` or `Vec<String>`. Parse numbers from them yourself.
    pub fn bind_form<T: FromJson>(&mut self) -> Result<T, HttpError> {
        let values = self.form()?;
        let mut object = Value::object();
        for (key, value) in values.iter() {
            let existing = object.remove(key.as_str());
            let next = match existing {
                None => Value::String(value.clone()),
                Some(Value::Array(mut items)) => {
                    items.push(Value::String(value.clone()));
                    Value::Array(items)
                }
                Some(other) => Value::Array(vec![other, Value::String(value.clone())]),
            };
            object.set(key.as_str(), next);
        }
        T::from_json(&object).map_err(HttpError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::http::Method;
    use crate::testing::TestClient;

    const BODY: &[u8] = b"preamble\r\n--XyZ\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nHello, world\r\n--XyZ\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"../../etc/pa\\\"ss.png\"\r\nContent-Type: image/png\r\n\r\n\x89PNG\r\n\x00\x01\r\n--XyZ\r\nContent-Disposition: form-data; name=\"tag\"\r\n\r\na\r\n--XyZ--\r\n";

    #[test]
    fn parses_multipart() {
        let form = parse_multipart(BODY, "XyZ").unwrap();
        assert_eq!(form.fields.get("title"), Some("Hello, world"));
        assert_eq!(form.fields.get("tag"), Some("a"));
        let file = form.file("photo").unwrap();
        assert_eq!(file.filename, "pass.png");
        assert_eq!(file.content_type, "image/png");
        assert_eq!(file.data, b"\x89PNG\r\n\x00\x01".to_vec());
        assert_eq!(file.extension().as_deref(), Some("png"));
    }

    #[test]
    fn rejects_bad_multipart() {
        assert!(parse_multipart(
            b"--a\r\nContent-Disposition: form-data; name=\"x\"\r\n\r\nno end",
            "a"
        )
        .is_err());
        assert!(parse_multipart(b"nothing here", "a").is_err());
        assert!(parse_multipart(b"--a\r\nX: y\r\n\r\nv\r\n--a--", "a").is_err());
        let mut many = Vec::new();
        for _ in 0..300 {
            many.extend_from_slice(
                b"--a\r\nContent-Disposition: form-data; name=\"x\"\r\n\r\nv\r\n",
            );
        }
        many.extend_from_slice(b"--a--");
        assert_eq!(
            parse_multipart(many.as_slice(), "a").unwrap_err().status,
            413
        );
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_filename("C:\\Users\\me\\cv.pdf"), "cv.pdf");
        assert_eq!(sanitize_filename("../.."), "upload");
        assert_eq!(sanitize_filename(".htaccess"), "htaccess");
        assert_eq!(sanitize_filename("a\u{0}b<c>.txt"), "abc.txt");
        assert_eq!(sanitize_filename(""), "upload");
    }

    #[test]
    fn saves_without_escaping() {
        let dir = std::env::temp_dir().join(format!("rattle-web-uploads-{}", std::process::id()));
        let dir_text = dir.to_str().unwrap().to_string();
        let file = UploadedFile {
            field: "f".to_string(),
            filename: "note.txt".to_string(),
            content_type: "text/plain".to_string(),
            data: b"hi".to_vec(),
        };
        let first = file.save_to(dir_text.as_str()).unwrap();
        let second = file.save_to(dir_text.as_str()).unwrap();
        assert_eq!(first, dir.join("note.txt"));
        assert_eq!(second, dir.join("note-1.txt"));
        let sneaky = file.save_as(dir_text.as_str(), "../../escape.txt").unwrap();
        assert_eq!(sneaky, dir.join("escape.txt"));
        assert_eq!(std::fs::read(&second).unwrap(), b"hi".to_vec());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    crate::json_struct! {
        struct Signup {
            name: String,
            email: Option<String>,
            tags: Vec<String>,
        }
    }

    #[test]
    fn forms_in_handlers() {
        let mut app = Engine::new();
        app.post("/form", |c: &mut Context| -> crate::error::HandlerResult {
            let form = c.form()?;
            let again = c.form_value("name").unwrap_or_default();
            c.string(
                200,
                format!(
                    "{}|{}|{}",
                    form.get("name").unwrap_or(""),
                    again,
                    form.get_all("x").len()
                )
                .as_str(),
            );
            Ok(())
        });
        app.post("/bind", |c: &mut Context| -> crate::error::HandlerResult {
            let signup: Signup = c.bind_form()?;
            c.string(
                200,
                format!("{} {:?} {:?}", signup.name, signup.email, signup.tags).as_str(),
            );
            Ok(())
        });
        app.post(
            "/upload",
            |c: &mut Context| -> crate::error::HandlerResult {
                let form = c.multipart()?;
                let file = form
                    .file("photo")
                    .ok_or_else(|| HttpError::bad_request("no photo"))?;
                c.string(
                    200,
                    format!(
                        "{} {} {}",
                        form.fields.get("title").unwrap_or(""),
                        file.filename,
                        file.len()
                    )
                    .as_str(),
                );
                Ok(())
            },
        );
        let client = TestClient::new(app);

        let response =
            client.post_form("/form", &[("name", "Ada Lovelace"), ("x", "1"), ("x", "2")]);
        assert_eq!(response.body_text(), "Ada Lovelace|Ada Lovelace|2");
        let response = client.post_form("/bind", &[("name", "Ada"), ("tags", "a"), ("tags", "b")]);
        assert_eq!(response.body_text(), "Ada None [\"a\", \"b\"]");
        assert_eq!(client.post_form("/bind", &[("email", "x")]).status, 422);
        let response = client
            .request(Method::Post, "/form")
            .body("text/plain", b"hi")
            .send();
        assert_eq!(response.status, 415);

        let response = client
            .request(Method::Post, "/upload")
            .body("multipart/form-data; boundary=\"XyZ\"", BODY)
            .send();
        assert_eq!(response.status, 200);
        assert_eq!(response.body_text(), "Hello, world pass.png 8");
        let response = client
            .request(Method::Post, "/form")
            .body("multipart/form-data; boundary=XyZ", BODY)
            .send();
        assert_eq!(response.body_text(), "||0");
    }
}
