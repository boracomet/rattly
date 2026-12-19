//! Errors that a handler returns, and how they are shown.

use crate::json::{JsonError, Value};
use std::fmt;

/// An error with an HTTP status. A handler that returns
/// `Result<(), HttpError>` can use `?`, and an `Err` becomes the response.
#[derive(Clone, Debug, PartialEq)]
pub struct HttpError {
    pub status: u16,
    pub message: String,
    /// More about the error, such as each invalid field.
    pub details: Option<Value>,
}

impl HttpError {
    pub fn new(status: u16, message: &str) -> HttpError {
        HttpError {
            status,
            message: message.to_string(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> HttpError {
        self.details = Some(details);
        self
    }

    pub fn bad_request(message: &str) -> HttpError {
        HttpError::new(400, message)
    }

    pub fn unauthorized(message: &str) -> HttpError {
        HttpError::new(401, message)
    }

    pub fn forbidden(message: &str) -> HttpError {
        HttpError::new(403, message)
    }

    pub fn not_found(message: &str) -> HttpError {
        HttpError::new(404, message)
    }

    pub fn conflict(message: &str) -> HttpError {
        HttpError::new(409, message)
    }

    pub fn unprocessable(message: &str) -> HttpError {
        HttpError::new(422, message)
    }

    pub fn internal(message: &str) -> HttpError {
        HttpError::new(500, message)
    }

    /// The JSON body: `{"error": message}`, with `"details"` if there are any.
    pub fn to_json(&self) -> Value {
        let mut body = Value::object();
        body.set("error", Value::String(self.message.clone()));
        if let Some(details) = &self.details {
            body.set("details", details.clone());
        }
        body
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.status, self.message)
    }
}

impl From<JsonError> for HttpError {
    fn from(error: JsonError) -> HttpError {
        let mut details = Value::object();
        if !error.path.is_empty() {
            details.set(error.path.as_str(), Value::String(error.message.clone()));
            HttpError::new(422, "invalid fields").with_details(details)
        } else {
            HttpError::new(400, format!("invalid JSON: {}", error.message).as_str())
        }
    }
}

impl From<std::io::Error> for HttpError {
    fn from(error: std::io::Error) -> HttpError {
        HttpError::new(500, format!("I/O error: {}", error).as_str())
    }
}

/// What a handler may return: nothing, or a `Result` whose error is shown.
pub trait Outcome {
    fn apply(self, context: &mut crate::Context);
}

impl Outcome for () {
    fn apply(self, _context: &mut crate::Context) {}
}

impl<E: Into<HttpError>> Outcome for Result<(), E> {
    fn apply(self, context: &mut crate::Context) {
        if let Err(error) = self {
            context.fail(error.into());
        }
    }
}

/// Shorthand for a handler that can use `?`.
pub type HandlerResult = Result<(), HttpError>;
