//! Percent-encoding, query strings and `application/x-www-form-urlencoded`.

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode(text: &str, plus_is_space: bool, keep_slash: bool) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            let decoded = high * 16 + low;
            if keep_slash && decoded == b'/' {
                out.extend_from_slice(&bytes[index..index + 3]);
            } else {
                out.push(decoded);
            }
            index += 3;
        } else if plus_is_space && byte == b'+' {
            out.push(b' ');
            index += 1;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    match String::from_utf8(out) {
        Ok(text) if !text.as_str().contains('\0') => Some(text),
        _ => None,
    }
}

/// Decodes a path. An encoded `/` stays encoded, so that it can't split a
/// segment, and an encoded NUL or invalid UTF-8 is refused.
pub fn decode_path(path: &str) -> Option<String> {
    decode(path, false, true)
}

/// Decodes one key or value of a query or a form, where `+` is a space.
pub fn decode_component(text: &str) -> Option<String> {
    decode(text, true, false)
}

/// Encodes text for a query or a path segment, leaving only unreserved bytes.
pub fn encode_component(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || byte == b'-'
            || byte == b'_'
            || byte == b'.'
            || byte == b'~'
        {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 15) as usize] as char);
        }
    }
    out
}

/// Ordered key and value pairs from a query string or a urlencoded form.
/// A key may appear more than once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    pairs: Vec<(String, String)>,
}

impl Values {
    pub fn new() -> Values {
        Values { pairs: Vec::new() }
    }

    /// Parses `a=1&b=two+words&c`. Pairs that don't decode are skipped.
    pub fn parse(text: &str) -> Values {
        let mut pairs = Vec::new();
        for part in text.split('&') {
            if part.is_empty() {
                continue;
            }
            let (key, value) = match part.find('=') {
                Some(at) => (&part[..at], &part[at + 1..]),
                None => (part, ""),
            };
            if let (Some(key), Some(value)) = (decode_component(key), decode_component(value)) {
                pairs.push((key, value));
            }
        }
        Values { pairs }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        for (name, value) in self.pairs.iter() {
            if name.as_str() == key {
                return Some(value.as_str());
            }
        }
        None
    }

    pub fn get_all(&self, key: &str) -> Vec<&str> {
        let mut found = Vec::new();
        for (name, value) in self.pairs.iter() {
            if name.as_str() == key {
                found.push(value.as_str());
            }
        }
        found
    }

    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn push(&mut self, key: &str, value: &str) {
        self.pairs.push((key.to_string(), value.to_string()));
    }

    pub fn iter(&self) -> std::slice::Iter<'_, (String, String)> {
        self.pairs.iter()
    }

    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// Encodes the pairs back into `a=1&b=two%20words`.
    pub fn encode(&self) -> String {
        let mut out = String::new();
        for (index, (key, value)) in self.pairs.iter().enumerate() {
            if index > 0 {
                out.push('&');
            }
            out.push_str(encode_component(key.as_str()).as_str());
            out.push('=');
            out.push_str(encode_component(value.as_str()).as_str());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_paths() {
        assert_eq!(decode_path("/a%20b/c").as_deref(), Some("/a b/c"));
        assert_eq!(decode_path("/a%2Fb").as_deref(), Some("/a%2Fb"));
        assert_eq!(decode_path("/a+b").as_deref(), Some("/a+b"));
        assert_eq!(decode_path("/%zz"), None);
        assert_eq!(decode_path("/%4"), None);
        assert_eq!(decode_path("/%00"), None);
        assert_eq!(decode_path("/%C3%BC").as_deref(), Some("/ü"));
    }

    #[test]
    fn parses_queries() {
        let values = Values::parse("q=rattle+web&tag=a&tag=b&empty&x=%26");
        assert_eq!(values.get("q"), Some("rattle web"));
        assert_eq!(values.get_all("tag"), vec!["a", "b"]);
        assert_eq!(values.get("empty"), Some(""));
        assert_eq!(values.get("x"), Some("&"));
        assert_eq!(values.get("missing"), None);
    }

    #[test]
    fn round_trips() {
        let mut values = Values::new();
        values.push("name", "Ada Lovelace & co");
        assert_eq!(values.encode(), "name=Ada%20Lovelace%20%26%20co");
        assert_eq!(Values::parse(values.encode().as_str()), values);
    }
}
