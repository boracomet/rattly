//! Checking input and reporting every invalid field at once.
//!
//! ```ignore
//! let mut v = Validator::new();
//! v.required("title", post.title.as_str())
//!     .max_len("title", post.title.as_str(), 120)
//!     .email("email", post.email.as_str());
//! v.finish()?; // a 422 with {"error": "invalid fields", "details": {"title": ["is required"]}}
//! ```
//!
//! The rules other than `required` pass an empty value, so an optional field
//! is checked only when it is filled in.

use crate::error::HttpError;
use crate::json::Value;

/// Collects the errors of each field.
#[derive(Clone, Debug, Default)]
pub struct Validator {
    errors: Vec<(String, Vec<String>)>,
}

/// Whether text looks like an email address. It checks the shape only.
pub fn is_email(text: &str) -> bool {
    if text.len() > 254 || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let at = match text.rfind('@') {
        Some(at) => at,
        None => return false,
    };
    let (local, domain) = (&text[..at], &text[at + 1..]);
    if local.is_empty() || local.len() > 64 || local.contains('@') {
        return false;
    }
    if domain.len() < 3
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return false;
    }
    domain
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '.')
}

impl Validator {
    pub fn new() -> Validator {
        Validator { errors: Vec::new() }
    }

    /// Records an error for a field.
    pub fn add(&mut self, field: &str, message: &str) -> &mut Validator {
        match self
            .errors
            .iter_mut()
            .find(|(name, _)| name.as_str() == field)
        {
            Some((_, messages)) => messages.push(message.to_string()),
            None => self
                .errors
                .push((field.to_string(), vec![message.to_string()])),
        }
        self
    }

    /// The value must have something other than whitespace.
    pub fn required(&mut self, field: &str, value: &str) -> &mut Validator {
        if value.trim().is_empty() {
            self.add(field, "is required");
        }
        self
    }

    /// At least `min` characters.
    pub fn min_len(&mut self, field: &str, value: &str, min: usize) -> &mut Validator {
        if !value.is_empty() && value.chars().count() < min {
            self.add(
                field,
                format!("must be at least {} characters", min).as_str(),
            );
        }
        self
    }

    /// At most `max` characters.
    pub fn max_len(&mut self, field: &str, value: &str, max: usize) -> &mut Validator {
        if value.chars().count() > max {
            self.add(
                field,
                format!("must be at most {} characters", max).as_str(),
            );
        }
        self
    }

    pub fn email(&mut self, field: &str, value: &str) -> &mut Validator {
        if !value.is_empty() && !is_email(value) {
            self.add(field, "must be an email address");
        }
        self
    }

    /// The value must be one of `choices`.
    pub fn one_of(&mut self, field: &str, value: &str, choices: &[&str]) -> &mut Validator {
        if !value.is_empty() && !choices.contains(&value) {
            self.add(
                field,
                format!("must be one of: {}", choices.join(", ")).as_str(),
            );
        }
        self
    }

    /// A whole number from `min` to `max`, inclusive.
    pub fn range(&mut self, field: &str, value: i64, min: i64, max: i64) -> &mut Validator {
        if value < min || value > max {
            self.add(field, format!("must be from {} to {}", min, max).as_str());
        }
        self
    }

    /// A number from `min` to `max`, inclusive. NaN is out of range.
    pub fn range_f64(&mut self, field: &str, value: f64, min: f64, max: f64) -> &mut Validator {
        if !(value >= min && value <= max) {
            self.add(field, format!("must be from {} to {}", min, max).as_str());
        }
        self
    }

    /// A check of your own: `predicate` must hold, or `message` is recorded.
    pub fn matches<P: Fn(&str) -> bool>(
        &mut self,
        field: &str,
        value: &str,
        predicate: P,
        message: &str,
    ) -> &mut Validator {
        if !value.is_empty() && !predicate(value) {
            self.add(field, message);
        }
        self
    }

    /// Records `message` unless `condition` holds.
    pub fn check(&mut self, field: &str, condition: bool, message: &str) -> &mut Validator {
        if !condition {
            self.add(field, message);
        }
        self
    }

    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// The errors of each field, in the order they were found.
    pub fn errors(&self) -> &[(String, Vec<String>)] {
        self.errors.as_slice()
    }

    /// The errors as a JSON object of field to messages.
    pub fn to_json(&self) -> Value {
        let mut details = Value::object();
        for (field, messages) in self.errors.iter() {
            details.set(
                field.as_str(),
                Value::Array(messages.iter().map(|m| Value::String(m.clone())).collect()),
            );
        }
        details
    }

    /// `Ok` if every check passed, or a 422 error with the details.
    pub fn finish(&self) -> Result<(), HttpError> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(HttpError::unprocessable("invalid fields").with_details(self.to_json()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_errors() {
        let mut v = Validator::new();
        v.required("title", "  ")
            .min_len("title", "ab", 3)
            .max_len("body", "hello", 3)
            .email("email", "not-an-email")
            .email("other", "")
            .one_of("role", "root", &["admin", "editor"])
            .range("age", 200, 0, 150)
            .range_f64("score", f64::NAN, 0.0, 1.0)
            .matches(
                "slug",
                "Bad Slug",
                |s| s.chars().all(|c| c.is_ascii_lowercase() || c == '-'),
                "must be a slug",
            )
            .check("terms", false, "must be accepted");
        assert!(!v.is_valid());
        let error = v.finish().unwrap_err();
        assert_eq!(error.status, 422);
        assert_eq!(
            error.details.unwrap().to_string(),
            "{\"title\":[\"is required\",\"must be at least 3 characters\"],\"body\":[\"must be at most 3 characters\"],\"email\":[\"must be an email address\"],\"role\":[\"must be one of: admin, editor\"],\"age\":[\"must be from 0 to 150\"],\"score\":[\"must be from 0 to 1\"],\"slug\":[\"must be a slug\"],\"terms\":[\"must be accepted\"]}"
        );
    }

    #[test]
    fn passes_good_input() {
        let mut v = Validator::new();
        v.required("name", "Ada")
            .email("email", "ada@example.com")
            .range("n", 5, 1, 10);
        assert!(v.finish().is_ok());
    }

    #[test]
    fn checks_emails() {
        for good in ["a@b.co", "first.last+tag@sub.example.org"] {
            assert!(is_email(good), "{}", good);
        }
        for bad in [
            "", "a", "a@b", "@b.co", "a@.co", "a@b..co", "a b@c.co", "a@b.co.", "a@@b.co",
        ] {
            assert!(!is_email(bad), "{}", bad);
        }
    }
}
