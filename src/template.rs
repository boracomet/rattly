//! Templates: a small, safe engine for HTML pages.
//!
//! ```text
//! {% extends "layout.html" %}
//! {% block content %}
//!   <h1>{{ title | upper }}</h1>
//!   {% for post in posts %}
//!     <article class="{% if loop.first %}first{% endif %}">{{ post.title }}</article>
//!   {% else %}
//!     <p>No posts yet.</p>
//!   {% endfor %}
//!   {% include "footer.html" %}
//! {% endblock %}
//! ```
//!
//! `{{ expr }}` escapes HTML and `{{{ expr }}}` does not. `{% if %}` takes
//! `not`, `and`, `or`, `==` and `!=`. A value is false if it is null, false,
//! 0, `""`, `[]` or `{}`. Filters: `upper`, `lower`, `trim`, `length`,
//! `default("x")`, `json`, `date`, `truncate(n)` and `join(", ")`.
//! `{# .. #}` is a comment. Data is a [`Value`], usually built with `json!`.

use crate::context::Context;
use crate::error::HttpError;
use crate::json::Value;
use std::collections::HashMap;
use std::fmt;

const MAX_DEPTH: usize = 32;

const FILTERS: [&str; 9] = [
    "upper", "lower", "trim", "length", "default", "json", "date", "truncate", "join",
];

/// Escapes text for HTML element content and quoted attributes.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A template that could not be parsed or rendered.
#[derive(Clone, Debug, PartialEq)]
pub struct TemplateError {
    pub template: String,
    /// The line, from 1, or 0 when it isn't known.
    pub line: usize,
    pub message: String,
}

impl TemplateError {
    fn new(template: &str, line: usize, message: &str) -> TemplateError {
        TemplateError {
            template: template.to_string(),
            line,
            message: message.to_string(),
        }
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "{}:{}: {}", self.template, self.line, self.message)
        } else {
            write!(f, "{}: {}", self.template, self.message)
        }
    }
}

#[derive(Clone, Debug)]
enum Expr {
    Lit(Value),
    Path(Vec<String>),
    Filter(Box<Expr>, String, Vec<Value>),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Eq(Box<Expr>, Box<Expr>),
    Ne(Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug)]
enum Node {
    Text(String),
    Output {
        expr: Expr,
        raw: bool,
        line: usize,
    },
    If {
        branches: Vec<(Expr, Vec<Node>, usize)>,
        otherwise: Vec<Node>,
    },
    For {
        key: Option<String>,
        item: String,
        expr: Expr,
        body: Vec<Node>,
        otherwise: Vec<Node>,
        line: usize,
    },
    Include {
        name: String,
        line: usize,
    },
    Block {
        name: String,
        body: Vec<Node>,
    },
}

#[derive(Clone, Debug)]
struct Template {
    nodes: Vec<Node>,
    extends: Option<(String, usize)>,
}

/// A set of named templates. Build it once at startup and give it to the
/// engine with `app.templates(..)`; handlers then call `c.render(..)`.
#[derive(Clone, Debug, Default)]
pub struct Templates {
    map: HashMap<String, Template>,
}

// ---------------------------------------------------------------------------
// Lexing

enum Piece {
    Text(String),
    Output(String, bool, usize),
    Tag(String, usize),
}

fn lex(name: &str, source: &str) -> Result<Vec<Piece>, TemplateError> {
    let bytes = source.as_bytes();
    let mut pieces = Vec::new();
    let mut at = 0;
    let mut text_start = 0;
    let mut line = 1;
    while at + 1 < bytes.len() {
        if bytes[at] != b'{' || !matches!(bytes[at + 1], b'{' | b'%' | b'#') {
            at += 1;
            continue;
        }
        let text = &source[text_start..at];
        if !text.is_empty() {
            pieces.push(Piece::Text(text.to_string()));
        }
        line += text.matches('\n').count();
        let (open, close) =
            if bytes[at + 1] == b'{' && at + 2 < bytes.len() && bytes[at + 2] == b'{' {
                (3, "}}}")
            } else if bytes[at + 1] == b'{' {
                (2, "}}")
            } else if bytes[at + 1] == b'%' {
                (2, "%}")
            } else {
                (2, "#}")
            };
        let inner_start = at + open;
        let end = match source[inner_start..].find(close) {
            Some(offset) => inner_start + offset,
            None => {
                return Err(TemplateError::new(
                    name,
                    line,
                    format!("unclosed tag, expected {}", close).as_str(),
                ))
            }
        };
        let inner = &source[inner_start..end];
        match close {
            "}}}" => pieces.push(Piece::Output(inner.trim().to_string(), true, line)),
            "}}" => pieces.push(Piece::Output(inner.trim().to_string(), false, line)),
            "%}" => pieces.push(Piece::Tag(inner.trim().to_string(), line)),
            _ => {}
        }
        line += inner.matches('\n').count();
        at = end + close.len();
        text_start = at;
    }
    if text_start < source.len() {
        pieces.push(Piece::Text(source[text_start..].to_string()));
    }
    Ok(pieces)
}

// ---------------------------------------------------------------------------
// Expressions

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Num(Value),
    Pipe,
    LParen,
    RParen,
    Comma,
    Eq,
    Ne,
}

fn tokenize(text: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '|' {
            tokens.push(Tok::Pipe);
            i += 1;
        } else if c == '(' {
            tokens.push(Tok::LParen);
            i += 1;
        } else if c == ')' {
            tokens.push(Tok::RParen);
            i += 1;
        } else if c == ',' {
            tokens.push(Tok::Comma);
            i += 1;
        } else if c == '=' && i + 1 < chars.len() && chars[i + 1] == '=' {
            tokens.push(Tok::Eq);
            i += 2;
        } else if c == '!' && i + 1 < chars.len() && chars[i + 1] == '=' {
            tokens.push(Tok::Ne);
            i += 2;
        } else if c == '"' || c == '\'' {
            let mut out = String::new();
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    out.push(chars[i + 1]);
                    i += 2;
                } else if chars[i] == c {
                    closed = true;
                    i += 1;
                    break;
                } else {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            if !closed {
                return Err("an unterminated string".to_string());
            }
            tokens.push(Tok::Str(out));
        } else if c.is_ascii_digit()
            || (c == '-' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit())
        {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            if let Ok(number) = text.as_str().parse::<i64>() {
                tokens.push(Tok::Num(Value::Int(number)));
            } else if let Ok(number) = text.as_str().parse::<f64>() {
                tokens.push(Tok::Num(Value::Float(number)));
            } else {
                return Err(format!("a bad number {}", text));
            }
        } else if c.is_alphanumeric() || c == '_' || c == '.' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                i += 1;
            }
            tokens.push(Tok::Word(chars[start..i].iter().collect()));
        } else {
            return Err(format!("unexpected character {:?}", c));
        }
    }
    Ok(tokens)
}

struct ExprParser {
    tokens: Vec<Tok>,
    at: usize,
}

impl ExprParser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.at)
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(self.peek(), Some(Tok::Word(w)) if w.as_str() == word)
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.is_word("or") {
            self.at += 1;
            let right = self.and()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.not()?;
        while self.is_word("and") {
            self.at += 1;
            let right = self.not()?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn not(&mut self) -> Result<Expr, String> {
        if self.is_word("not") {
            self.at += 1;
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.compare()
    }

    fn compare(&mut self) -> Result<Expr, String> {
        let left = self.filtered()?;
        match self.peek() {
            Some(Tok::Eq) => {
                self.at += 1;
                Ok(Expr::Eq(Box::new(left), Box::new(self.filtered()?)))
            }
            Some(Tok::Ne) => {
                self.at += 1;
                Ok(Expr::Ne(Box::new(left), Box::new(self.filtered()?)))
            }
            _ => Ok(left),
        }
    }

    fn literal(&mut self) -> Result<Value, String> {
        let token = self.peek().cloned();
        self.at += 1;
        match token {
            Some(Tok::Str(text)) => Ok(Value::String(text)),
            Some(Tok::Num(number)) => Ok(number),
            Some(Tok::Word(word)) if word.as_str() == "true" => Ok(Value::Bool(true)),
            Some(Tok::Word(word)) if word.as_str() == "false" => Ok(Value::Bool(false)),
            Some(Tok::Word(word)) if word.as_str() == "null" => Ok(Value::Null),
            _ => Err("expected a literal argument".to_string()),
        }
    }

    fn filtered(&mut self) -> Result<Expr, String> {
        let mut expr = self.atom()?;
        while self.peek() == Some(&Tok::Pipe) {
            self.at += 1;
            let name = match self.peek().cloned() {
                Some(Tok::Word(name)) => name,
                _ => return Err("expected a filter name after |".to_string()),
            };
            self.at += 1;
            if !FILTERS.contains(&name.as_str()) {
                return Err(format!("unknown filter `{}`", name));
            }
            let mut args = Vec::new();
            if self.peek() == Some(&Tok::LParen) {
                self.at += 1;
                if self.peek() != Some(&Tok::RParen) {
                    loop {
                        args.push(self.literal()?);
                        match self.peek() {
                            Some(Tok::Comma) => self.at += 1,
                            _ => break,
                        }
                    }
                }
                if self.peek() != Some(&Tok::RParen) {
                    return Err("expected ) after the filter's arguments".to_string());
                }
                self.at += 1;
            }
            expr = Expr::Filter(Box::new(expr), name, args);
        }
        Ok(expr)
    }

    fn atom(&mut self) -> Result<Expr, String> {
        match self.peek().cloned() {
            Some(Tok::Str(_)) | Some(Tok::Num(_)) => Ok(Expr::Lit(self.literal()?)),
            Some(Tok::Word(word)) => {
                if matches!(word.as_str(), "true" | "false" | "null") {
                    return Ok(Expr::Lit(self.literal()?));
                }
                if matches!(word.as_str(), "and" | "or" | "not") {
                    return Err(format!("unexpected `{}`", word));
                }
                self.at += 1;
                let parts: Vec<String> = word
                    .as_str()
                    .split('.')
                    .map(|part| part.to_string())
                    .collect();
                if parts.iter().any(|part| part.is_empty()) {
                    return Err(format!("a bad name `{}`", word));
                }
                Ok(Expr::Path(parts))
            }
            None => Err("expected an expression".to_string()),
            Some(other) => Err(format!("unexpected {:?}", other)),
        }
    }
}

fn parse_expr(text: &str) -> Result<Expr, String> {
    let tokens = tokenize(text)?;
    if tokens.is_empty() {
        return Err("expected an expression".to_string());
    }
    let mut parser = ExprParser { tokens, at: 0 };
    let expr = parser.or()?;
    if parser.at != parser.tokens.len() {
        return Err("unexpected text after the expression".to_string());
    }
    Ok(expr)
}

// ---------------------------------------------------------------------------
// Parsing tags into nodes

struct NodeParser<'a> {
    name: &'a str,
    pieces: Vec<Piece>,
    at: usize,
    extends: Option<(String, usize)>,
}

fn split_word(text: &str) -> (&str, &str) {
    match text.find(char::is_whitespace) {
        Some(at) => (&text[..at], text[at..].trim()),
        None => (text, ""),
    }
}

fn parse_string_literal(text: &str) -> Option<String> {
    match tokenize(text) {
        Ok(tokens) => match tokens.as_slice() {
            [Tok::Str(value)] => Some(value.clone()),
            _ => None,
        },
        Err(_) => None,
    }
}

fn valid_ident(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !text.chars().next().map_or(false, |c| c.is_ascii_digit())
}

type End = Option<(String, String, usize)>;

impl<'a> NodeParser<'a> {
    fn error(&self, line: usize, message: &str) -> TemplateError {
        TemplateError::new(self.name, line, message)
    }

    fn expr(&self, text: &str, line: usize) -> Result<Expr, TemplateError> {
        parse_expr(text).map_err(|message| self.error(line, message.as_str()))
    }

    fn until(&mut self, ends: &[&str], opened: usize) -> Result<(Vec<Node>, End), TemplateError> {
        let mut nodes = Vec::new();
        while self.at < self.pieces.len() {
            let index = self.at;
            self.at += 1;
            let (tag, line) = match &self.pieces[index] {
                Piece::Text(text) => {
                    nodes.push(Node::Text(text.clone()));
                    continue;
                }
                Piece::Output(text, raw, line) => {
                    let (text, raw, line) = (text.clone(), *raw, *line);
                    let expr = self.expr(text.as_str(), line)?;
                    nodes.push(Node::Output { expr, raw, line });
                    continue;
                }
                Piece::Tag(tag, line) => (tag.clone(), *line),
            };
            let (word, rest) = split_word(tag.as_str());
            if ends.contains(&word) {
                return Ok((nodes, Some((word.to_string(), rest.to_string(), line))));
            }
            match word {
                "if" => {
                    let mut branches = Vec::new();
                    let mut condition = self.expr(rest, line)?;
                    let mut condition_line = line;
                    let otherwise;
                    loop {
                        let (body, end) = self.until(&["elif", "else", "endif"], line)?;
                        branches.push((condition, body, condition_line));
                        match end {
                            Some((end, rest, end_line)) if end.as_str() == "elif" => {
                                condition = self.expr(rest.as_str(), end_line)?;
                                condition_line = end_line;
                            }
                            Some((end, _, _)) if end.as_str() == "else" => {
                                let (body, _) = self.until(&["endif"], line)?;
                                otherwise = body;
                                break;
                            }
                            _ => {
                                otherwise = Vec::new();
                                break;
                            }
                        }
                    }
                    nodes.push(Node::If {
                        branches,
                        otherwise,
                    });
                }
                "for" => {
                    let in_at = match rest.find(" in ") {
                        Some(at) => at,
                        None => return Err(self.error(line, "expected {% for item in list %}")),
                    };
                    let names: Vec<&str> = rest[..in_at].split(',').map(|n| n.trim()).collect();
                    if names.is_empty() || names.len() > 2 || !names.iter().all(|n| valid_ident(n))
                    {
                        return Err(self.error(line, "expected one or two names before `in`"));
                    }
                    let (key, item) = if names.len() == 2 {
                        (Some(names[0].to_string()), names[1].to_string())
                    } else {
                        (None, names[0].to_string())
                    };
                    let expr = self.expr(&rest[in_at + 4..], line)?;
                    let (body, end) = self.until(&["else", "endfor"], line)?;
                    let otherwise = match end {
                        Some((end, _, _)) if end.as_str() == "else" => {
                            self.until(&["endfor"], line)?.0
                        }
                        _ => Vec::new(),
                    };
                    nodes.push(Node::For {
                        key,
                        item,
                        expr,
                        body,
                        otherwise,
                        line,
                    });
                }
                "include" => match parse_string_literal(rest) {
                    Some(name) => nodes.push(Node::Include { name, line }),
                    None => return Err(self.error(line, "expected {% include \"name\" %}")),
                },
                "extends" => {
                    if self.extends.is_some() {
                        return Err(self.error(line, "a template can extend only one other"));
                    }
                    match parse_string_literal(rest) {
                        Some(name) => self.extends = Some((name, line)),
                        None => return Err(self.error(line, "expected {% extends \"name\" %}")),
                    }
                }
                "block" => {
                    if !valid_ident(rest) {
                        return Err(self.error(line, "expected {% block name %}"));
                    }
                    let name = rest.to_string();
                    let (body, _) = self.until(&["endblock"], line)?;
                    nodes.push(Node::Block { name, body });
                }
                "elif" | "else" | "endif" | "endfor" | "endblock" => {
                    return Err(self.error(line, format!("unexpected {{% {} %}}", word).as_str()));
                }
                _ => return Err(self.error(line, format!("unknown tag `{}`", word).as_str())),
            }
        }
        if let Some(first) = ends.first() {
            let wanted = if ends.contains(&"endif") {
                "endif"
            } else if ends.contains(&"endfor") {
                "endfor"
            } else {
                first
            };
            return Err(self.error(opened, format!("missing {{% {} %}}", wanted).as_str()));
        }
        Ok((nodes, None))
    }
}

fn compile(name: &str, source: &str) -> Result<Template, TemplateError> {
    let pieces = lex(name, source)?;
    let mut parser = NodeParser {
        name,
        pieces,
        at: 0,
        extends: None,
    };
    let (nodes, _) = parser.until(&[], 0)?;
    Ok(Template {
        nodes,
        extends: parser.extends,
    })
}

// ---------------------------------------------------------------------------
// Evaluating

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Int(number) => *number != 0,
        Value::Float(number) => *number != 0.0,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(entries) => !entries.is_empty(),
    }
}

fn to_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Int(number) => number.to_string(),
        Value::Float(number) => format!("{}", number),
        other => other.to_string(),
    }
}

fn equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Int(_), Value::Float(_)) | (Value::Float(_), Value::Int(_)) => {
            left.as_f64() == right.as_f64()
        }
        _ => left == right,
    }
}

struct Scope<'a> {
    root: &'a Value,
    locals: Vec<(String, Value)>,
}

impl<'a> Scope<'a> {
    fn lookup(&self, path: &[String]) -> Value {
        let first = path[0].as_str();
        let mut current = match self
            .locals
            .iter()
            .rev()
            .find(|(name, _)| name.as_str() == first)
        {
            Some((_, value)) => value.clone(),
            None => self.root.get(first).cloned().unwrap_or(Value::Null),
        };
        for part in &path[1..] {
            current = match &current {
                Value::Object(_) => current.get(part.as_str()).cloned().unwrap_or(Value::Null),
                Value::Array(items) => match part.as_str().parse::<usize>() {
                    Ok(index) => items.get(index).cloned().unwrap_or(Value::Null),
                    Err(_) => Value::Null,
                },
                _ => Value::Null,
            };
        }
        current
    }
}

fn apply_filter(value: Value, name: &str, args: &[Value]) -> Result<Value, String> {
    Ok(match name {
        "upper" => Value::String(to_text(&value).to_uppercase()),
        "lower" => Value::String(to_text(&value).to_lowercase()),
        "trim" => Value::String(to_text(&value).trim().to_string()),
        "length" => {
            let length = match &value {
                Value::String(text) => text.chars().count(),
                Value::Array(items) => items.len(),
                Value::Object(entries) => entries.len(),
                Value::Null => 0,
                _ => return Err("length needs text, a list or an object".to_string()),
            };
            Value::Int(length as i64)
        }
        "default" => {
            if truthy(&value) {
                value
            } else {
                args.first().cloned().unwrap_or(Value::Null)
            }
        }
        "json" => Value::String(value.to_string()),
        "date" => match value.as_i64() {
            Some(seconds) if seconds >= 0 => Value::String(crate::time::iso_date(seconds as u64)),
            _ => value,
        },
        "truncate" => {
            let limit = match args.first().and_then(|arg| arg.as_i64()) {
                Some(limit) if limit >= 0 => limit as usize,
                Some(_) => return Err("truncate needs a length of 0 or more".to_string()),
                None => 80,
            };
            let text = to_text(&value);
            if text.chars().count() > limit {
                let mut cut: String = text.chars().take(limit).collect();
                cut.push('…');
                Value::String(cut)
            } else {
                Value::String(text)
            }
        }
        "join" => {
            let separator = args
                .first()
                .map(to_text)
                .unwrap_or_else(|| ", ".to_string());
            match &value {
                Value::Array(items) => {
                    let parts: Vec<String> = items.iter().map(to_text).collect();
                    Value::String(parts.join(separator.as_str()))
                }
                other => Value::String(to_text(other)),
            }
        }
        other => return Err(format!("unknown filter `{}`", other)),
    })
}

fn eval(expr: &Expr, scope: &Scope<'_>) -> Result<Value, String> {
    Ok(match expr {
        Expr::Lit(value) => value.clone(),
        Expr::Path(path) => scope.lookup(path.as_slice()),
        Expr::Filter(inner, name, args) => {
            apply_filter(eval(inner, scope)?, name.as_str(), args.as_slice())?
        }
        Expr::Not(inner) => Value::Bool(!truthy(&eval(inner, scope)?)),
        Expr::And(left, right) => {
            Value::Bool(truthy(&eval(left, scope)?) && truthy(&eval(right, scope)?))
        }
        Expr::Or(left, right) => {
            Value::Bool(truthy(&eval(left, scope)?) || truthy(&eval(right, scope)?))
        }
        Expr::Eq(left, right) => Value::Bool(equal(&eval(left, scope)?, &eval(right, scope)?)),
        Expr::Ne(left, right) => Value::Bool(!equal(&eval(left, scope)?, &eval(right, scope)?)),
    })
}

fn collect_blocks<'t>(
    template: &'t str,
    nodes: &'t [Node],
    into: &mut HashMap<String, (&'t str, &'t [Node])>,
) {
    for node in nodes {
        match node {
            Node::Block { name, body } => {
                into.entry(name.clone())
                    .or_insert((template, body.as_slice()));
                collect_blocks(template, body.as_slice(), into);
            }
            Node::If {
                branches,
                otherwise,
            } => {
                for (_, body, _) in branches {
                    collect_blocks(template, body.as_slice(), into);
                }
                collect_blocks(template, otherwise.as_slice(), into);
            }
            Node::For {
                body, otherwise, ..
            } => {
                collect_blocks(template, body.as_slice(), into);
                collect_blocks(template, otherwise.as_slice(), into);
            }
            _ => {}
        }
    }
}

type Overrides<'t> = HashMap<String, (&'t str, &'t [Node])>;

impl Templates {
    pub fn new() -> Templates {
        Templates {
            map: HashMap::new(),
        }
    }

    /// Compiles a template and stores it under a name.
    pub fn add(&mut self, name: &str, source: &str) -> Result<(), TemplateError> {
        let template = compile(name, source)?;
        self.map.insert(name.to_string(), template);
        Ok(())
    }

    /// Loads every file under a folder, named by its path inside it, such as
    /// `posts/show.html`. Hidden files are skipped.
    pub fn load_dir(dir: &str) -> Result<Templates, TemplateError> {
        let mut templates = Templates::new();
        let root = std::path::PathBuf::from(dir);
        templates.load_from(&root, "")?;
        Ok(templates)
    }

    fn load_from(&mut self, folder: &std::path::Path, prefix: &str) -> Result<(), TemplateError> {
        let shown = folder.display().to_string();
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) => {
                return Err(TemplateError::new(
                    shown.as_str(),
                    0,
                    error.to_string().as_str(),
                ))
            }
        };
        let mut paths = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => paths.push(entry.path()),
                Err(error) => {
                    return Err(TemplateError::new(
                        shown.as_str(),
                        0,
                        error.to_string().as_str(),
                    ))
                }
            }
        }
        paths.sort();
        for path in paths {
            let file_name = match path.file_name().and_then(|name| name.to_str()) {
                Some(name) => name.to_string(),
                None => continue,
            };
            if file_name.as_str().starts_with('.') {
                continue;
            }
            let name = if prefix.is_empty() {
                file_name.clone()
            } else {
                format!("{}/{}", prefix, file_name)
            };
            if path.is_dir() {
                self.load_from(&path, name.as_str())?;
            } else {
                let source = match std::fs::read_to_string(&path) {
                    Ok(source) => source,
                    Err(error) => {
                        return Err(TemplateError::new(
                            name.as_str(),
                            0,
                            error.to_string().as_str(),
                        ))
                    }
                };
                self.add(name.as_str(), source.as_str())?;
            }
        }
        Ok(())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.map.contains_key(name)
    }

    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.map.keys().cloned().collect();
        names.sort();
        names
    }

    /// Renders a template with data.
    pub fn render(&self, name: &str, data: &Value) -> Result<String, TemplateError> {
        let mut out = String::new();
        let mut scope = Scope {
            root: data,
            locals: Vec::new(),
        };
        self.render_template(name, &mut scope, &HashMap::new(), &mut out, 0, None)?;
        Ok(out)
    }

    fn render_template<'t>(
        &'t self,
        name: &str,
        scope: &mut Scope<'_>,
        overrides: &Overrides<'t>,
        out: &mut String,
        depth: usize,
        from: Option<(&str, usize)>,
    ) -> Result<(), TemplateError> {
        let (key, template) = match self.map.get_key_value(name) {
            Some(found) => found,
            None => {
                let (origin, line) = from.unwrap_or((name, 0));
                return Err(TemplateError::new(
                    origin,
                    line,
                    format!("template `{}` not found", name).as_str(),
                ));
            }
        };
        if depth > MAX_DEPTH {
            return Err(TemplateError::new(
                name,
                0,
                "includes or extends nest too deeply",
            ));
        }
        match &template.extends {
            Some((parent, line)) => {
                let mut merged = overrides.clone();
                collect_blocks(key.as_str(), template.nodes.as_slice(), &mut merged);
                self.render_template(
                    parent.as_str(),
                    scope,
                    &merged,
                    out,
                    depth + 1,
                    Some((key.as_str(), *line)),
                )
            }
            None => self.render_nodes(
                key.as_str(),
                template.nodes.as_slice(),
                scope,
                overrides,
                out,
                depth,
            ),
        }
    }

    fn render_nodes<'t>(
        &'t self,
        name: &str,
        nodes: &[Node],
        scope: &mut Scope<'_>,
        overrides: &Overrides<'t>,
        out: &mut String,
        depth: usize,
    ) -> Result<(), TemplateError> {
        for node in nodes {
            match node {
                Node::Text(text) => out.push_str(text.as_str()),
                Node::Output { expr, raw, line } => {
                    let value = eval(expr, scope)
                        .map_err(|message| TemplateError::new(name, *line, message.as_str()))?;
                    let text = to_text(&value);
                    if *raw {
                        out.push_str(text.as_str());
                    } else {
                        out.push_str(escape_html(text.as_str()).as_str());
                    }
                }
                Node::If {
                    branches,
                    otherwise,
                } => {
                    let mut chosen: Option<&[Node]> = None;
                    for (condition, body, line) in branches {
                        let value = eval(condition, scope)
                            .map_err(|message| TemplateError::new(name, *line, message.as_str()))?;
                        if truthy(&value) {
                            chosen = Some(body.as_slice());
                            break;
                        }
                    }
                    let body = chosen.unwrap_or(otherwise.as_slice());
                    self.render_nodes(name, body, scope, overrides, out, depth)?;
                }
                Node::For {
                    key,
                    item,
                    expr,
                    body,
                    otherwise,
                    line,
                } => {
                    let value = eval(expr, scope)
                        .map_err(|message| TemplateError::new(name, *line, message.as_str()))?;
                    let pairs: Vec<(Value, Value)> = match value {
                        Value::Null => Vec::new(),
                        Value::Array(items) => items
                            .into_iter()
                            .enumerate()
                            .map(|(index, item)| (Value::Int(index as i64), item))
                            .collect(),
                        Value::Object(entries) => entries
                            .into_iter()
                            .map(|(key, value)| (Value::String(key), value))
                            .collect(),
                        _ => {
                            return Err(TemplateError::new(
                                name,
                                *line,
                                "can only loop over a list or an object",
                            ))
                        }
                    };
                    if pairs.is_empty() {
                        self.render_nodes(
                            name,
                            otherwise.as_slice(),
                            scope,
                            overrides,
                            out,
                            depth,
                        )?;
                        continue;
                    }
                    let count = pairs.len();
                    for (index, (pair_key, pair_value)) in pairs.into_iter().enumerate() {
                        let mark = scope.locals.len();
                        let info = Value::Object(vec![
                            ("index".to_string(), Value::Int(index as i64 + 1)),
                            ("index0".to_string(), Value::Int(index as i64)),
                            ("first".to_string(), Value::Bool(index == 0)),
                            ("last".to_string(), Value::Bool(index + 1 == count)),
                            ("length".to_string(), Value::Int(count as i64)),
                        ]);
                        scope.locals.push(("loop".to_string(), info));
                        if let Some(key_name) = key {
                            scope.locals.push((key_name.clone(), pair_key));
                        }
                        scope.locals.push((item.clone(), pair_value));
                        let result =
                            self.render_nodes(name, body.as_slice(), scope, overrides, out, depth);
                        scope.locals.truncate(mark);
                        result?;
                    }
                }
                Node::Include {
                    name: included,
                    line,
                } => {
                    self.render_template(
                        included.as_str(),
                        scope,
                        &HashMap::new(),
                        out,
                        depth + 1,
                        Some((name, *line)),
                    )?;
                }
                Node::Block { name: block, body } => match overrides.get(block.as_str()) {
                    Some((owner, nodes)) => {
                        let owner = owner.to_string();
                        self.render_nodes(owner.as_str(), nodes, scope, overrides, out, depth)?
                    }
                    None => {
                        self.render_nodes(name, body.as_slice(), scope, overrides, out, depth)?
                    }
                },
            }
        }
        Ok(())
    }
}

impl Context {
    /// Renders a template from the engine's templates as the HTML response.
    /// A template error is logged and answered with a 500.
    pub fn render(&mut self, status: u16, name: &str, data: Value) -> Result<(), HttpError> {
        let result = match &self.shared().templates {
            Some(templates) => templates.render(name, &data),
            None => {
                eprintln!(
                    "[rattle-web] render({}) but no templates are loaded; call app.templates(..)",
                    name
                );
                return Err(HttpError::internal("template error"));
            }
        };
        match result {
            Ok(html) => {
                self.html(status, html.as_str());
                Ok(())
            }
            Err(error) => {
                eprintln!("[rattle-web] template error: {}", error);
                Err(HttpError::internal("template error"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Routes};
    use crate::testing::TestClient;

    fn render(source: &str, data: Value) -> String {
        let mut templates = Templates::new();
        templates.add("t", source).unwrap();
        templates.render("t", &data).unwrap()
    }

    #[test]
    fn outputs_and_escapes() {
        let data = crate::json!({"name": "<Ada & co>", "n": 3, "user": {"tags": ["x", "y"]}});
        assert_eq!(
            render("Hi {{ name }}!", data.clone()),
            "Hi &lt;Ada &amp; co&gt;!"
        );
        assert_eq!(render("{{{ name }}}", data.clone()), "<Ada & co>");
        assert_eq!(
            render("{{ n }} {{ user.tags.1 }} {{ missing }}.", data.clone()),
            "3 y ."
        );
        assert_eq!(render("a{# a comment #}b", data), "ab");
    }

    #[test]
    fn conditions() {
        let data = crate::json!({"role": "admin", "items": [], "count": 0, "ok": true});
        assert_eq!(
            render(
                "{% if role == \"admin\" %}A{% else %}B{% endif %}",
                data.clone()
            ),
            "A"
        );
        assert_eq!(
            render(
                "{% if items %}A{% elif count %}B{% elif ok %}C{% endif %}",
                data.clone()
            ),
            "C"
        );
        assert_eq!(
            render("{% if not items and ok %}Y{% endif %}", data.clone()),
            "Y"
        );
        assert_eq!(
            render(
                "{% if count != 0 or role != 'admin' %}Y{% else %}N{% endif %}",
                data
            ),
            "N"
        );
    }

    #[test]
    fn loops() {
        let data = crate::json!({"posts": [{"t": "a"}, {"t": "b"}, {"t": "c"}], "map": {"x": 1}});
        assert_eq!(
            render("{% for p in posts %}{{ loop.index }}{{ p.t }}{% if not loop.last %},{% endif %}{% endfor %}", data.clone()),
            "1a,2b,3c"
        );
        assert_eq!(
            render(
                "{% for k, v in map %}{{ k }}={{ v }}{% endfor %}",
                data.clone()
            ),
            "x=1"
        );
        assert_eq!(
            render("{% for p in nothing %}x{% else %}empty{% endfor %}", data),
            "empty"
        );
    }

    #[test]
    fn filters() {
        let data = crate::json!({"s": "  Hello  ", "list": ["a", "b"], "t": 0, "html": "<b>"});
        assert_eq!(render("{{ s | trim | upper }}", data.clone()), "HELLO");
        assert_eq!(
            render("{{ list | length }} {{ list | join(\"-\") }}", data.clone()),
            "2 a-b"
        );
        assert_eq!(render("{{ none | default(\"x\") }}", data.clone()), "x");
        assert_eq!(
            render("{{ t | date }}", data.clone()),
            "1970-01-01T00:00:00Z"
        );
        assert_eq!(render("{{ s | trim | truncate(3) }}", data.clone()), "Hel…");
        assert_eq!(render("{{{ list | json }}}", data.clone()), "[\"a\",\"b\"]");
        assert_eq!(
            render("{{ html | json }}", data),
            "&quot;\\u003cb\\u003e&quot;"
        );
    }

    #[test]
    fn layouts_and_includes() {
        let mut templates = Templates::new();
        templates.add("base.html", "<title>{% block title %}Site{% endblock %}</title><main>{% block body %}{% endblock %}</main>").unwrap();
        templates.add("page.html", "{% extends \"base.html\" %}{% block body %}[{% block inner %}page{% endblock %}]{% endblock %}").unwrap();
        templates.add("post.html", "{% extends \"page.html\" %}{% block title %}{{ title }}{% endblock %}{% block inner %}{% include \"foot.html\" %}{% endblock %}").unwrap();
        templates.add("foot.html", "by {{ author }}").unwrap();
        let html = templates
            .render("post.html", &crate::json!({"title": "Hi", "author": "Ada"}))
            .unwrap();
        assert_eq!(html, "<title>Hi</title><main>[by Ada]</main>");
        let html = templates.render("page.html", &crate::json!({})).unwrap();
        assert_eq!(html, "<title>Site</title><main>[page]</main>");
    }

    #[test]
    fn errors_have_lines() {
        let mut templates = Templates::new();
        let error = templates
            .add("bad", "line1\n{% if x %}\nno end")
            .unwrap_err();
        assert_eq!(error.to_string(), "bad:2: missing {% endif %}");
        let error = templates.add("bad", "a\n\n{{ x | nope }}").unwrap_err();
        assert_eq!(error.line, 3);
        assert!(templates.add("bad", "{% while %}").is_err());
        assert!(templates.add("bad", "{{ unclosed").is_err());
        templates.add("loop", "{% include \"loop\" %}").unwrap();
        assert!(templates.render("loop", &Value::Null).is_err());
        templates
            .add("missing", "x\n{% include \"nope\" %}")
            .unwrap();
        assert_eq!(
            templates
                .render("missing", &Value::Null)
                .unwrap_err()
                .to_string(),
            "missing:2: template `nope` not found"
        );
    }

    #[test]
    fn loads_a_folder() {
        let dir = std::env::temp_dir().join(format!("rattle-web-templates-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("posts")).unwrap();
        std::fs::write(dir.join("layout.html"), "<{% block b %}{% endblock %}>").unwrap();
        std::fs::write(
            dir.join("posts/show.html"),
            "{% extends \"layout.html\" %}{% block b %}{{ x }}{% endblock %}",
        )
        .unwrap();
        std::fs::write(dir.join(".hidden"), "{% broken").unwrap();
        let templates = Templates::load_dir(dir.to_str().unwrap()).unwrap();
        assert_eq!(
            templates.names(),
            vec!["layout.html".to_string(), "posts/show.html".to_string()]
        );
        assert_eq!(
            templates
                .render("posts/show.html", &crate::json!({"x": 1}))
                .unwrap(),
            "<1>"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renders_from_a_handler() {
        let mut templates = Templates::new();
        templates.add("hello.html", "<p>{{ name }}</p>").unwrap();
        let mut app = Engine::new();
        app.templates(templates);
        app.get("/", |c: &mut Context| {
            c.render(200, "hello.html", crate::json!({"name": "Ada"}))
        });
        app.get("/broken", |c: &mut Context| {
            c.render(200, "nope.html", Value::Null)
        });
        let client = TestClient::new(app);
        let response = client.get("/");
        assert_eq!(response.status, 200);
        assert_eq!(response.body_text(), "<p>Ada</p>");
        assert_eq!(
            response.headers.get("content-type"),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(client.get("/broken").status, 500);
    }
}
