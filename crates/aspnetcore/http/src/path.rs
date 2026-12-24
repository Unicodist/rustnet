//! `PathString`, `QueryString` and `HostString`.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

/// `PathString`: the request path, percent-decoded, either empty or starting
/// with `/`. Cheap to clone; dereferences to `str`.
///
/// As in .NET, `%2F` stays encoded, so an encoded slash can't be confused
/// with a separator.
///
/// ```
/// use rustnet_aspnetcore_http::PathString;
///
/// let path = PathString::from("/api/orders/7");
/// let rest = path.starts_with_segments("/API").unwrap();
/// assert_eq!(rest, "/orders/7");
/// assert!(path.starts_with_segments("/ap").is_none());
/// assert_eq!(PathString::from("/a b").to_uri_component(), "/a%20b");
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PathString(Arc<str>);

impl PathString {
    /// `new PathString(value)`. A leading `/` is added when it is missing
    /// (.NET throws).
    pub fn new(value: &str) -> Self {
        if value.is_empty() || value.starts_with('/') { Self(value.into()) } else { Self(format!("/{value}").into()) }
    }

    /// `Value`
    pub fn value(&self) -> &str {
        &self.0
    }

    /// `HasValue`
    pub fn has_value(&self) -> bool {
        !self.0.is_empty()
    }

    /// `StartsWithSegments(other, out remaining)`: whether the path begins
    /// with `other`, ignoring case, up to a segment boundary. Returns what
    /// follows.
    pub fn starts_with_segments(&self, other: &str) -> Option<PathString> {
        let remaining = self.split_segments(other)?.1;
        Some(Self(remaining.into()))
    }

    /// The matched prefix (as written in this path) and the remainder.
    pub(crate) fn split_segments(&self, other: &str) -> Option<(&str, &str)> {
        // Compare char by char: case pairs can differ in UTF-8 length.
        let mut rest = self.0.chars();
        for expected in other.chars() {
            let actual = rest.next()?;
            if actual != expected && !actual.to_uppercase().eq(expected.to_uppercase()) {
                return None;
            }
        }
        let rest = rest.as_str();
        (rest.is_empty() || rest.starts_with('/')).then(|| (&self.0[..self.0.len() - rest.len()], rest))
    }

    /// `Add(other)`: joins two paths without doubling the slash between them.
    pub fn add(&self, other: &str) -> PathString {
        match (self.0.as_ref(), other) {
            ("", other) => Self::new(other),
            (_, "") => self.clone(),
            (left, right) => {
                Self(format!("{}/{}", left.strip_suffix('/').unwrap_or(left), right.trim_start_matches('/')).into())
            }
        }
    }

    /// `ToUriComponent()`: the path percent-encoded for a URI.
    pub fn to_uri_component(&self) -> String {
        let bytes = self.0.as_bytes();
        let mut encoded = String::with_capacity(bytes.len());
        for (i, &b) in bytes.iter().enumerate() {
            let already_encoded = b == b'%'
                && bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit);
            if already_encoded || b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/".contains(&b) {
                encoded.push(b as char);
            } else {
                push_percent(&mut encoded, b);
            }
        }
        encoded
    }
}

fn push_percent(out: &mut String, b: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(HEX[usize::from(b >> 4)] as char);
    out.push(HEX[usize::from(b & 15)] as char);
}

/// `Uri.EscapeDataString`: encodes everything but unreserved characters.
pub(crate) fn escape_data_string(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            encoded.push(b as char);
        } else {
            push_percent(&mut encoded, b);
        }
    }
    encoded
}

pub(crate) fn hex_pair(bytes: &[u8], at: usize) -> Option<u8> {
    let digit = |i: usize| (*bytes.get(i)? as char).to_digit(16);
    Some((digit(at)? * 16 + digit(at + 1)?) as u8)
}

/// Turns a request target's path into the application's: percent-decodes it
/// (leaving `%2F` and anything that isn't UTF-8 encoded), then resolves `.`
/// and `..` segments, so neither can hide behind an encoding. `None` when the
/// path contains a NUL character.
pub(crate) fn decode_path(raw: &str) -> Option<PathString> {
    let bytes = raw.as_bytes();
    if bytes.first() != Some(&b'/') {
        return Some(PathString::default()); // `OPTIONS *` and `CONNECT host:port`
    }
    let decoded = if bytes.contains(&b'%') { unescape_path(raw) } else { raw.to_owned() };
    if decoded.as_bytes().contains(&0) {
        return None;
    }
    if decoded.contains("/.") {
        Some(PathString(remove_dot_segments(&decoded).into()))
    } else {
        Some(PathString(decoded.into()))
    }
}

fn unescape_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            i += 1;
            continue;
        }
        out.push_str(&raw[copied..i]);
        // A run of escapes decodes together: one character may take several.
        let start = i;
        let mut run = Vec::new();
        while bytes.get(i) == Some(&b'%') {
            match hex_pair(bytes, i + 1) {
                Some(b) => run.push(b),
                None => break,
            }
            i += 3;
        }
        if run.is_empty() {
            out.push('%');
            i += 1;
        }
        // `run[k]` came from `raw[start + 3k ..][..3]`.
        let mut at = 0;
        while at < run.len() {
            let valid = match std::str::from_utf8(&run[at..]) {
                Ok(text) => text,
                Err(e) => std::str::from_utf8(&run[at..at + e.valid_up_to()]).unwrap_or_default(),
            };
            for c in valid.chars() {
                if c == '/' {
                    out.push_str(&raw[start + 3 * at..start + 3 * at + 3]);
                } else {
                    out.push(c);
                }
                at += c.len_utf8();
            }
            if at < run.len() {
                out.push_str(&raw[start + 3 * at..start + 3 * at + 3]);
                at += 1;
            }
        }
        copied = i;
    }
    out.push_str(&raw[copied..]);
    out
}

/// RFC 3986 section 5.2.4 for an absolute path.
fn remove_dot_segments(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut segments = path.split('/').skip(1).peekable();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        match segment {
            "." | ".." => {
                if segment == ".." {
                    out.truncate(out.rfind('/').unwrap_or(0));
                }
                if last {
                    out.push('/');
                }
            }
            _ => {
                out.push('/');
                out.push_str(segment);
            }
        }
    }
    out
}

impl Deref for PathString {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl Default for PathString {
    fn default() -> Self {
        Self("".into())
    }
}

impl From<&str> for PathString {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for PathString {
    fn from(value: String) -> Self {
        Self::new(&value)
    }
}

impl PartialEq<str> for PathString {
    fn eq(&self, other: &str) -> bool {
        &*self.0 == other
    }
}

impl PartialEq<&str> for PathString {
    fn eq(&self, other: &&str) -> bool {
        &*self.0 == *other
    }
}

impl fmt::Display for PathString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for PathString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

/// `QueryString`: the raw query of a URI, empty or starting with `?`.
#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub struct QueryString(String);

impl QueryString {
    /// `new QueryString(value)`. A leading `?` is added when it is missing.
    pub fn new(value: &str) -> Self {
        if value.is_empty() || value.starts_with('?') { Self(value.to_owned()) } else { Self(format!("?{value}")) }
    }

    /// `QueryString.Create(parameters)`: encodes names and values.
    pub fn create<K: AsRef<str>, V: AsRef<str>>(parameters: impl IntoIterator<Item = (K, V)>) -> Self {
        let mut query = Self::default();
        for (name, value) in parameters {
            query = query.add(name.as_ref(), value.as_ref());
        }
        query
    }

    /// `Add(name, value)`: appends an encoded parameter.
    pub fn add(mut self, name: &str, value: &str) -> Self {
        match self.0.as_str() {
            "" => self.0.push('?'),
            "?" => {}
            _ => self.0.push('&'),
        }
        self.0.push_str(&escape_data_string(name));
        self.0.push('=');
        self.0.push_str(&escape_data_string(value));
        self
    }

    /// `Value`, with the leading `?`.
    pub fn value(&self) -> &str {
        &self.0
    }

    /// `HasValue`
    pub fn has_value(&self) -> bool {
        !self.0.is_empty()
    }
}

impl fmt::Display for QueryString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for QueryString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// `HostString`: the `Host` header, a host name or address with an optional
/// port.
///
/// ```
/// use rustnet_aspnetcore_http::HostString;
///
/// let host = HostString::new("[::1]:5000");
/// assert_eq!((host.host(), host.port()), ("[::1]", Some(5000)));
/// ```
#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub struct HostString(String);

impl HostString {
    /// `new HostString(value)`
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// `Value`
    pub fn value(&self) -> &str {
        &self.0
    }

    /// `HasValue`
    pub fn has_value(&self) -> bool {
        !self.0.is_empty()
    }

    fn split(&self) -> (&str, Option<&str>) {
        match self.0.rfind(':') {
            // The colons of an unbracketed IPv6 address are not a port.
            Some(i) if !self.0[i..].contains(']') && (self.0.starts_with('[') || self.0.find(':') == Some(i)) => {
                (&self.0[..i], Some(&self.0[i + 1..]))
            }
            _ => (&self.0, None),
        }
    }

    /// `Host`: without the port.
    pub fn host(&self) -> &str {
        self.split().0
    }

    /// `Port`
    pub fn port(&self) -> Option<u16> {
        self.split().1.and_then(|port| port.parse().ok())
    }
}

impl fmt::Display for HostString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for HostString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(raw: &str) -> String {
        decode_path(raw).unwrap().to_string()
    }

    #[test]
    fn paths_are_decoded_once_and_normalized() {
        assert_eq!(decode("/a%20b/%C3%A9"), "/a b/é");
        assert_eq!(decode("/a%2Fb%2fc"), "/a%2Fb%2fc");
        assert_eq!(decode("/%25"), "/%");
        assert_eq!(decode("/%252e%252e/x"), "/%2e%2e/x");
        assert_eq!(decode("/100%"), "/100%");
        assert_eq!(decode("/%zz%41"), "/%zzA");
        assert_eq!(decode("/%FF%41%C3"), "/%FFA%C3");
        assert_eq!(decode("/a/%2e%2e/b"), "/b");
        assert_eq!(decode("/a/./b/../c/"), "/a/c/");
        assert_eq!(decode("/../../etc"), "/etc");
        assert_eq!(decode("/a/.."), "/");
        assert_eq!(decode("/a/."), "/a/");
        assert_eq!(decode("/.hidden/..x"), "/.hidden/..x");
        assert_eq!(decode_path("/a%00"), None);
    }

    #[test]
    fn segments_match_on_boundaries() {
        let path = PathString::from("/Straße/x");
        assert_eq!(path.starts_with_segments("/straße").unwrap(), "/x");
        assert!(path.starts_with_segments("/stra").is_none());
        assert_eq!(path.starts_with_segments("").unwrap(), "/Straße/x");
        assert_eq!(PathString::from("/a").add("/b"), "/a/b");
        assert_eq!(PathString::from("/a/").add("/b"), "/a/b");
        assert_eq!(PathString::default().add("/b"), "/b");
    }

    #[test]
    fn hosts_and_queries() {
        assert_eq!((HostString::new("a:80").host(), HostString::new("a:80").port()), ("a", Some(80)));
        assert_eq!((HostString::new("[::1]").host(), HostString::new("[::1]").port()), ("[::1]", None));
        assert_eq!(HostString::new("::1").host(), "::1");
        assert_eq!(HostString::new("a").port(), None);
        assert_eq!(QueryString::create([("a b", "1&2"), ("c", "")]).value(), "?a%20b=1%262&c=");
        assert_eq!(QueryString::new("?").add("a", "1").value(), "?a=1");
    }
}
