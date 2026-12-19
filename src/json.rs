//! JSON values, a parser, a writer and conversions.
//!
//! Rattle has no procedural macros, so there is no `serde`. Instead a type
//! implements [`ToJson`] and [`FromJson`], or is declared with
//! [`json_struct!`](crate::json_struct), which writes both:
//!
//! ```ignore
//! rattle_web::json_struct! {
//!     pub struct NewPost {
//!         pub title: String,
//!         pub tags: Vec<String>,
//!         pub draft: Option<bool>,
//!     }
//! }
//! ```
//!
//! [`json!`](crate::json) builds a [`Value`] inline, as `json!({"ok": true, "id": id})`.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fmt;

/// A JSON value. Objects keep their keys in insertion order.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// A number that is a whole number within `i64`.
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

/// Why JSON could not be parsed or converted.
#[derive(Clone, Debug, PartialEq)]
pub struct JsonError {
    pub message: String,
    /// The field that failed, as `tags[2]` or `author.name`, if any.
    pub path: String,
}

impl JsonError {
    pub fn new(message: &str) -> JsonError {
        JsonError {
            message: message.to_string(),
            path: String::new(),
        }
    }

    /// Prefixes the path with an object key.
    pub fn in_field(mut self, key: &str) -> JsonError {
        self.path = if self.path.is_empty() {
            key.to_string()
        } else if self.path.as_str().starts_with('[') {
            format!("{}{}", key, self.path)
        } else {
            format!("{}.{}", key, self.path)
        };
        self
    }

    fn in_index(mut self, index: usize) -> JsonError {
        self.path = if self.path.is_empty() || self.path.as_str().starts_with('[') {
            format!("[{}]{}", index, self.path)
        } else {
            format!("[{}].{}", index, self.path)
        };
        self
    }
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            f.write_str(self.message.as_str())
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

impl Value {
    pub fn object() -> Value {
        Value::Object(Vec::new())
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// A key of an object, or `None` for a missing key or a non-object.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(entries) => {
                for (name, value) in entries.iter() {
                    if name.as_str() == key {
                        return Some(value);
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// An element of an array.
    pub fn at(&self, index: usize) -> Option<&Value> {
        match self {
            Value::Array(items) => items.get(index),
            _ => None,
        }
    }

    /// Sets a key of an object, replacing any value it had. Does nothing to a
    /// value that isn't an object.
    pub fn set(&mut self, key: &str, value: Value) {
        if let Value::Object(entries) = self {
            for entry in entries.iter_mut() {
                if entry.0.as_str() == key {
                    entry.1 = value;
                    return;
                }
            }
            entries.push((key.to_string(), value));
        }
    }

    /// Removes a key of an object and returns its value.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        if let Value::Object(entries) = self {
            if let Some(at) = entries.iter().position(|entry| entry.0.as_str() == key) {
                return Some(entries.remove(at).1);
            }
        }
        None
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(text) => Some(text.as_str()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(number) => Some(*number),
            Value::Float(number) => {
                if number.fract() == 0.0 && *number >= -9.0e15 && *number <= 9.0e15 {
                    Some(*number as i64)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(number) => Some(*number as f64),
            Value::Float(number) => Some(*number),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&Vec<Value>> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&Vec<(String, Value)>> {
        match self {
            Value::Object(entries) => Some(entries),
            _ => None,
        }
    }

    /// Converts a key of an object. A missing key reads as `null`, so an
    /// `Option` field may be left out and any other is required.
    pub fn field<T: FromJson>(&self, key: &str) -> Result<T, JsonError> {
        if !matches!(self, Value::Object(_)) {
            return Err(JsonError::new("expected an object"));
        }
        match self.get(key) {
            Some(value) => T::from_json(value).map_err(|error| error.in_field(key)),
            None => match T::from_json(&Value::Null) {
                Ok(value) => Ok(value),
                Err(_) => Err(JsonError::new("is required").in_field(key)),
            },
        }
    }

    /// Converts a key of an object, or gives `default` if it is missing or null.
    pub fn field_or<T: FromJson>(&self, key: &str, default: T) -> Result<T, JsonError> {
        match self.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(value) => T::from_json(value).map_err(|error| error.in_field(key)),
        }
    }

    /// Writes compact JSON.
    pub fn to_string(&self) -> String {
        let mut out = String::new();
        write_value(&mut out, self, None, 0);
        out
    }

    /// Writes JSON indented by two spaces.
    pub fn to_string_pretty(&self) -> String {
        let mut out = String::new();
        write_value(&mut out, self, Some(2), 0);
        out
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.to_string().as_str())
    }
}

// ---------------------------------------------------------------------------
// Writing

/// Appends `text` as a JSON string literal, quotes included.
pub fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            // `<`, `>` and `&` are escaped so JSON can sit inside a <script>.
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => {
                out.push_str(format!("\\u{:04x}", c as u32).as_str());
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_float(out: &mut String, number: f64) {
    if !number.is_finite() {
        out.push_str("null");
        return;
    }
    let text = format!("{}", number);
    out.push_str(text.as_str());
}

fn newline(out: &mut String, indent: Option<usize>, depth: usize) {
    if let Some(width) = indent {
        out.push('\n');
        for _ in 0..width * depth {
            out.push(' ');
        }
    }
}

fn write_value(out: &mut String, value: &Value, indent: Option<usize>, depth: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(number) => out.push_str(number.to_string().as_str()),
        Value::Float(number) => write_float(out, *number),
        Value::String(text) => write_string(out, text.as_str()),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, indent, depth + 1);
                write_value(out, item, indent, depth + 1);
            }
            newline(out, indent, depth);
            out.push(']');
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (index, (key, item)) in entries.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, indent, depth + 1);
                write_string(out, key.as_str());
                out.push(':');
                if indent.is_some() {
                    out.push(' ');
                }
                write_value(out, item, indent, depth + 1);
            }
            newline(out, indent, depth);
            out.push('}');
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing

const MAX_DEPTH: usize = 128;

/// Parses JSON text. Trailing text other than whitespace is an error, and so
/// is nesting deeper than 128 levels.
pub fn parse(text: &str) -> Result<Value, JsonError> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        at: 0,
    };
    parser.skip_space();
    let value = parser.value(0)?;
    parser.skip_space();
    if parser.at != parser.bytes.len() {
        return Err(parser.error("unexpected text after the value"));
    }
    Ok(value)
}

/// Parses bytes as UTF-8 JSON.
pub fn parse_bytes(bytes: &[u8]) -> Result<Value, JsonError> {
    match std::str::from_utf8(bytes) {
        Ok(text) => parse(text),
        Err(_) => Err(JsonError::new("the body is not UTF-8")),
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &str) -> JsonError {
        JsonError::new(format!("{} at byte {}", message, self.at).as_str())
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while let Some(byte) = self.peek() {
            if byte == b' ' || byte == b'\n' || byte == b'\r' || byte == b'\t' {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn expect_word(&mut self, word: &str, value: Value) -> Result<Value, JsonError> {
        let end = self.at + word.len();
        if end <= self.bytes.len() && &self.bytes[self.at..end] == word.as_bytes() {
            self.at = end;
            Ok(value)
        } else {
            Err(self.error("unexpected character"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, JsonError> {
        if depth > MAX_DEPTH {
            return Err(self.error("nesting is too deep"));
        }
        match self.peek() {
            None => Err(self.error("unexpected end of input")),
            Some(b'n') => self.expect_word("null", Value::Null),
            Some(b't') => self.expect_word("true", Value::Bool(true)),
            Some(b'f') => self.expect_word("false", Value::Bool(false)),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                self.skip_space();
                if self.peek() == Some(b']') {
                    self.at += 1;
                    return Ok(Value::Array(items));
                }
                loop {
                    self.skip_space();
                    items.push(self.value(depth + 1)?);
                    self.skip_space();
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(Value::Array(items));
                        }
                        _ => return Err(self.error("expected , or ]")),
                    }
                }
            }
            Some(b'{') => {
                self.at += 1;
                let mut entries: Vec<(String, Value)> = Vec::new();
                self.skip_space();
                if self.peek() == Some(b'}') {
                    self.at += 1;
                    return Ok(Value::Object(entries));
                }
                loop {
                    self.skip_space();
                    if self.peek() != Some(b'"') {
                        return Err(self.error("expected a key"));
                    }
                    let key = self.string()?;
                    self.skip_space();
                    if self.peek() != Some(b':') {
                        return Err(self.error("expected :"));
                    }
                    self.at += 1;
                    self.skip_space();
                    let value = self.value(depth + 1)?;
                    // A repeated key keeps its last value, as most parsers do.
                    if let Some(entry) = entries.iter_mut().find(|entry| entry.0 == key) {
                        entry.1 = value;
                    } else {
                        entries.push((key, value));
                    }
                    self.skip_space();
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            return Ok(Value::Object(entries));
                        }
                        _ => return Err(self.error("expected , or }")),
                    }
                }
            }
            Some(byte) if byte == b'-' || byte.is_ascii_digit() => self.number(),
            Some(_) => Err(self.error("unexpected character")),
        }
    }

    fn number(&mut self) -> Result<Value, JsonError> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        match self.peek() {
            Some(b'0') => self.at += 1,
            Some(byte) if byte.is_ascii_digit() => {
                while matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
                    self.at += 1;
                }
            }
            _ => return Err(self.error("expected a digit")),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.at += 1;
            if !matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
                return Err(self.error("expected a digit after ."));
            }
            while matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
                self.at += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            is_float = true;
            self.at += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.at += 1;
            }
            if !matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
                return Err(self.error("expected a digit in the exponent"));
            }
            while matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
                self.at += 1;
            }
        }
        let text = match std::str::from_utf8(&self.bytes[start..self.at]) {
            Ok(text) => text,
            Err(_) => return Err(self.error("a bad number")),
        };
        if !is_float {
            if let Ok(number) = text.parse::<i64>() {
                return Ok(Value::Int(number));
            }
        }
        match text.parse::<f64>() {
            Ok(number) => Ok(Value::Float(number)),
            Err(_) => Err(self.error("a bad number")),
        }
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        if self.at + 4 > self.bytes.len() {
            return Err(self.error("a short \\u escape"));
        }
        let mut code = 0u32;
        for _ in 0..4 {
            let byte = self.bytes[self.at];
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(self.error("a bad \\u escape")),
            };
            code = code * 16 + digit as u32;
            self.at += 1;
        }
        Ok(code)
    }

    fn string(&mut self) -> Result<String, JsonError> {
        // The opening quote.
        self.at += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let byte = match self.peek() {
                Some(byte) => byte,
                None => return Err(self.error("an unterminated string")),
            };
            self.at += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let escape = match self.peek() {
                        Some(escape) => escape,
                        None => return Err(self.error("an unterminated escape")),
                    };
                    self.at += 1;
                    match escape {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let mut code = self.hex4()?;
                            if (0xD800..0xDC00).contains(&code) {
                                if self.peek() == Some(b'\\')
                                    && self.bytes.get(self.at + 1) == Some(&b'u')
                                {
                                    self.at += 2;
                                    let low = self.hex4()?;
                                    if !(0xDC00..0xE000).contains(&low) {
                                        return Err(self.error("a bad surrogate pair"));
                                    }
                                    code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                } else {
                                    return Err(self.error("a lone surrogate"));
                                }
                            } else if (0xDC00..0xE000).contains(&code) {
                                return Err(self.error("a lone surrogate"));
                            }
                            let c = match char::from_u32(code) {
                                Some(c) => c,
                                None => return Err(self.error("a bad \\u escape")),
                            };
                            let mut buffer = [0u8; 4];
                            out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return Err(self.error("a bad escape")),
                    }
                }
                byte if byte < 0x20 => return Err(self.error("a control character in a string")),
                byte => out.push(byte),
            }
        }
        match String::from_utf8(out) {
            Ok(text) => Ok(text),
            Err(_) => Err(self.error("a string that is not UTF-8")),
        }
    }
}

// ---------------------------------------------------------------------------
// Conversions

/// A type that can be written as JSON.
pub trait ToJson {
    fn to_json(&self) -> Value;
}

/// A type that can be read from JSON.
pub trait FromJson: Sized {
    fn from_json(value: &Value) -> Result<Self, JsonError>;
}

impl ToJson for Value {
    fn to_json(&self) -> Value {
        self.clone()
    }
}

impl FromJson for Value {
    fn from_json(value: &Value) -> Result<Value, JsonError> {
        Ok(value.clone())
    }
}

impl ToJson for bool {
    fn to_json(&self) -> Value {
        Value::Bool(*self)
    }
}

impl FromJson for bool {
    fn from_json(value: &Value) -> Result<bool, JsonError> {
        value
            .as_bool()
            .ok_or_else(|| JsonError::new("expected true or false"))
    }
}

impl ToJson for String {
    fn to_json(&self) -> Value {
        Value::String(self.clone())
    }
}

impl ToJson for &str {
    fn to_json(&self) -> Value {
        Value::String(self.to_string())
    }
}

impl FromJson for String {
    fn from_json(value: &Value) -> Result<String, JsonError> {
        match value.as_str() {
            Some(text) => Ok(text.to_string()),
            None => Err(JsonError::new("expected a string")),
        }
    }
}

macro_rules! json_integers {
    ($($ty:ty),*) => {
        $(
            impl ToJson for $ty {
                fn to_json(&self) -> Value {
                    let wide = *self as i128;
                    if wide >= i64::MIN as i128 && wide <= i64::MAX as i128 {
                        Value::Int(wide as i64)
                    } else {
                        Value::Float(*self as f64)
                    }
                }
            }

            impl FromJson for $ty {
                fn from_json(value: &Value) -> Result<$ty, JsonError> {
                    let number = match value.as_i64() {
                        Some(number) => number,
                        None => return Err(JsonError::new("expected a whole number")),
                    };
                    let wide = number as i128;
                    if wide < <$ty>::MIN as i128 || wide > <$ty>::MAX as i128 {
                        return Err(JsonError::new("the number is out of range"));
                    }
                    Ok(number as $ty)
                }
            }
        )*
    };
}

json_integers!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize);

impl ToJson for f64 {
    fn to_json(&self) -> Value {
        Value::Float(*self)
    }
}

impl FromJson for f64 {
    fn from_json(value: &Value) -> Result<f64, JsonError> {
        value
            .as_f64()
            .ok_or_else(|| JsonError::new("expected a number"))
    }
}

impl ToJson for f32 {
    fn to_json(&self) -> Value {
        Value::Float(*self as f64)
    }
}

impl FromJson for f32 {
    fn from_json(value: &Value) -> Result<f32, JsonError> {
        value
            .as_f64()
            .map(|number| number as f32)
            .ok_or_else(|| JsonError::new("expected a number"))
    }
}

impl<T: ToJson> ToJson for Option<T> {
    fn to_json(&self) -> Value {
        match self {
            Some(value) => value.to_json(),
            None => Value::Null,
        }
    }
}

impl<T: FromJson> FromJson for Option<T> {
    fn from_json(value: &Value) -> Result<Option<T>, JsonError> {
        match value {
            Value::Null => Ok(None),
            other => T::from_json(other).map(Some),
        }
    }
}

impl<T: ToJson> ToJson for Vec<T> {
    fn to_json(&self) -> Value {
        Value::Array(self.iter().map(|item| item.to_json()).collect())
    }
}

impl<T: FromJson> FromJson for Vec<T> {
    fn from_json(value: &Value) -> Result<Vec<T>, JsonError> {
        match value {
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    out.push(T::from_json(item).map_err(|error| error.in_index(index))?);
                }
                Ok(out)
            }
            _ => Err(JsonError::new("expected an array")),
        }
    }
}

impl<T: ToJson> ToJson for [T] {
    fn to_json(&self) -> Value {
        Value::Array(self.iter().map(|item| item.to_json()).collect())
    }
}

impl<T: ToJson> ToJson for BTreeMap<String, T> {
    fn to_json(&self) -> Value {
        Value::Object(
            self.iter()
                .map(|(key, value)| (key.clone(), value.to_json()))
                .collect(),
        )
    }
}

impl<T: ToJson> ToJson for HashMap<String, T> {
    fn to_json(&self) -> Value {
        // Sorted, so the output doesn't depend on the hasher.
        let mut keys: Vec<&String> = self.keys().collect();
        keys.sort();
        let mut entries = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(value) = self.get(key) {
                entries.push((key.clone(), value.to_json()));
            }
        }
        Value::Object(entries)
    }
}

impl<T: FromJson> FromJson for BTreeMap<String, T> {
    fn from_json(value: &Value) -> Result<BTreeMap<String, T>, JsonError> {
        match value {
            Value::Object(entries) => {
                let mut out = BTreeMap::new();
                for (key, item) in entries.iter() {
                    out.insert(
                        key.clone(),
                        T::from_json(item).map_err(|error| error.in_field(key.as_str()))?,
                    );
                }
                Ok(out)
            }
            _ => Err(JsonError::new("expected an object")),
        }
    }
}

/// Builds a [`Value`] inline.
///
/// Keys must be string literals. A value may be `null`, `true`, `false`, a
/// nested `{..}` or `[..]`, or any expression whose type is [`ToJson`].
///
/// ```ignore
/// let body = json!({"id": post.id, "tags": ["a", "b"], "author": {"name": user.name}});
/// ```
#[macro_export]
macro_rules! json {
    (null) => { $crate::json::Value::Null };
    (true) => { $crate::json::Value::Bool(true) };
    (false) => { $crate::json::Value::Bool(false) };
    ([]) => { $crate::json::Value::Array(::std::vec::Vec::new()) };
    ([ $($tt:tt)+ ]) => {{
        let mut array: ::std::vec::Vec<$crate::json::Value> = ::std::vec::Vec::new();
        $crate::json!(@array array [] $($tt)+);
        $crate::json::Value::Array(array)
    }};
    ({}) => { $crate::json::Value::Object(::std::vec::Vec::new()) };
    ({ $($tt:tt)+ }) => {{
        let mut object: ::std::vec::Vec<(::std::string::String, $crate::json::Value)> = ::std::vec::Vec::new();
        $crate::json!(@object object $($tt)+);
        $crate::json::Value::Object(object)
    }};

    (@array $array:ident [$($value:tt)+] , $($rest:tt)*) => {
        $array.push($crate::json!($($value)+));
        $crate::json!(@array $array [] $($rest)*);
    };
    (@array $array:ident [$($value:tt)*] $next:tt $($rest:tt)*) => {
        $crate::json!(@array $array [$($value)* $next] $($rest)*);
    };
    (@array $array:ident [$($value:tt)+]) => {
        $array.push($crate::json!($($value)+));
    };
    (@array $array:ident []) => {};

    (@object $object:ident $key:literal : $($rest:tt)+) => {
        $crate::json!(@entry $object $key [] $($rest)+);
    };
    (@object $object:ident) => {};
    (@entry $object:ident $key:literal [$($value:tt)+] , $($rest:tt)*) => {
        $object.push((::std::string::String::from($key), $crate::json!($($value)+)));
        $crate::json!(@object $object $($rest)*);
    };
    (@entry $object:ident $key:literal [$($value:tt)*] $next:tt $($rest:tt)*) => {
        $crate::json!(@entry $object $key [$($value)* $next] $($rest)*);
    };
    (@entry $object:ident $key:literal [$($value:tt)+]) => {
        $object.push((::std::string::String::from($key), $crate::json!($($value)+)));
    };

    ($other:expr) => { $crate::json::ToJson::to_json(&$other) };
}

/// Declares a struct together with its [`ToJson`] and [`FromJson`] impls.
///
/// Each field is read from the key of its own name. An `Option` field may be
/// missing, and any other is required.
///
/// ```ignore
/// rattle_web::json_struct! {
///     #[derive(Clone, Debug)]
///     pub struct Post {
///         pub title: String,
///         pub body: String,
///         pub published: bool,
///     }
/// }
/// ```
#[macro_export]
macro_rules! json_struct {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $( $(#[$field_meta:meta])* $field_vis:vis $field:ident : $ty:ty ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        $vis struct $name {
            $( $(#[$field_meta])* $field_vis $field: $ty ),*
        }

        impl $crate::json::ToJson for $name {
            fn to_json(&self) -> $crate::json::Value {
                $crate::json::Value::Object(::std::vec![
                    $( (::std::string::String::from(stringify!($field)), $crate::json::ToJson::to_json(&self.$field)) ),*
                ])
            }
        }

        impl $crate::json::FromJson for $name {
            fn from_json(value: &$crate::json::Value) -> ::std::result::Result<$name, $crate::json::JsonError> {
                ::std::result::Result::Ok($name {
                    $( $field: value.field(stringify!($field))? ),*
                })
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_writes() {
        let text =
            r#"{"a":1,"b":[true,false,null],"c":"x\"y\u00e9\ud83d\ude00","d":-2.5e3,"e":{}}"#;
        let value = parse(text).unwrap();
        assert_eq!(value.get("a"), Some(&Value::Int(1)));
        assert_eq!(value.get("c").and_then(|v| v.as_str()), Some("x\"yé😀"));
        assert_eq!(value.get("d").and_then(|v| v.as_f64()), Some(-2500.0));
        assert_eq!(
            value.to_string(),
            r#"{"a":1,"b":[true,false,null],"c":"x\"yé😀","d":-2500,"e":{}}"#
        );
    }

    #[test]
    fn rejects_bad_json() {
        for text in [
            "",
            "{",
            "[1,]",
            "{\"a\" 1}",
            "01",
            "1.",
            "\"\\x\"",
            "tru",
            "[1] 2",
            "\"\u{1}\"",
            "\"\\ud800\"",
        ] {
            assert!(parse(text).is_err(), "accepted {:?}", text);
        }
        let deep = "[".repeat(200) + &"]".repeat(200);
        assert!(parse(deep.as_str()).is_err());
    }

    #[test]
    fn escapes_html_sensitive_characters() {
        assert_eq!(
            Value::String("</script>&".to_string()).to_string(),
            "\"\\u003c/script\\u003e\\u0026\""
        );
    }

    #[test]
    fn json_macro() {
        let name = "Ada".to_string();
        let id = 7u64;
        let value = crate::json!({
            "id": id,
            "name": name,
            "admin": true,
            "tags": ["a", "b",],
            "nested": {"deep": [1, {"x": null}]},
            "sum": id + 1,
        });
        assert_eq!(
            value.to_string(),
            r#"{"id":7,"name":"Ada","admin":true,"tags":["a","b"],"nested":{"deep":[1,{"x":null}]},"sum":8}"#
        );
        assert_eq!(crate::json!([]).to_string(), "[]");
        assert_eq!(crate::json!({}).to_string(), "{}");
    }

    crate::json_struct! {
        #[derive(Debug, PartialEq)]
        struct Post {
            title: String,
            views: u32,
            tags: Vec<String>,
            draft: Option<bool>,
        }
    }

    #[test]
    fn json_struct_round_trip() {
        let value = parse(r#"{"title":"Hi","views":3,"tags":["x"]}"#).unwrap();
        let post = Post::from_json(&value).unwrap();
        assert_eq!(
            post,
            Post {
                title: "Hi".to_string(),
                views: 3,
                tags: vec!["x".to_string()],
                draft: None
            }
        );
        assert_eq!(
            post.to_json().to_string(),
            r#"{"title":"Hi","views":3,"tags":["x"],"draft":null}"#
        );

        let missing = Post::from_json(&parse(r#"{"views":3,"tags":[]}"#).unwrap()).unwrap_err();
        assert_eq!(missing.to_string(), "title: is required");
        let wrong =
            Post::from_json(&parse(r#"{"title":"a","views":-1,"tags":[1]}"#).unwrap()).unwrap_err();
        assert_eq!(wrong.to_string(), "views: the number is out of range");
        let nested = Post::from_json(&parse(r#"{"title":"a","views":1,"tags":["ok",2]}"#).unwrap())
            .unwrap_err();
        assert_eq!(nested.to_string(), "tags[1]: expected a string");
    }
}
