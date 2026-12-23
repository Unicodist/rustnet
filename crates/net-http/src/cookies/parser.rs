//! `CookieParser`: reads the cookies of a `Set-Cookie` header.

use rustnet_system::{DateTime, DateTimeKind};
use rustnet_uri::{Uri, UriKind};

use super::check_quoted;
use super::cookie::Cookie;
use super::date::parse_cookie_date;

/// What ended a token.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// The end of the header.
    Header,
    /// An unquoted `,`: another cookie follows.
    Cookie,
    /// `;`
    Token,
    /// `=`
    Equals,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attribute {
    Comment,
    CommentUrl,
    Discard,
    Domain,
    Expires,
    HttpOnly,
    MaxAge,
    Path,
    Port,
    Secure,
    Version,
}

const ATTRIBUTES: [(&str, Attribute); 11] = [
    ("Path", Attribute::Path),
    ("Max-Age", Attribute::MaxAge),
    ("Expires", Attribute::Expires),
    ("Version", Attribute::Version),
    ("Domain", Attribute::Domain),
    ("Secure", Attribute::Secure),
    ("Discard", Attribute::Discard),
    ("Port", Attribute::Port),
    ("Comment", Attribute::Comment),
    ("CommentURL", Attribute::CommentUrl),
    ("HttpOnly", Attribute::HttpOnly),
];

/// A `name=value` pair or a lone name.
struct Token<'a> {
    name: &'a str,
    value: Option<&'a str>,
    quoted: bool,
    ends_cookie: bool,
}

pub(super) struct CookieParser<'a> {
    text: &'a str,
    index: usize,
    /// Whether an unquoted `,` starts another cookie.
    list: bool,
}

impl<'a> CookieParser<'a> {
    /// For several cookies separated by commas, as `SetCookies` takes.
    pub(super) fn list(text: &'a str) -> Self {
        CookieParser { text, index: 0, list: true }
    }

    /// For the one cookie of a `Set-Cookie` line. .NET splits these at
    /// commas as well, which cuts a value that has one short and drops the
    /// attributes after it, `Secure` included.
    pub(super) fn single(text: &'a str) -> Self {
        CookieParser { text, index: 0, list: false }
    }

    pub(super) fn at_end(&self) -> bool {
        self.index >= self.text.len()
    }

    /// Reads up to the next unquoted delimiter. `ignore_comma` skips the
    /// first comma and what precedes it: the weekday of an `Expires` date.
    fn find_next(&mut self, mut ignore_comma: bool, ignore_equals: bool, quoted: &mut bool) -> (&'a str, End) {
        let bytes = self.text.as_bytes();
        self.index = self.text.len() - self.text[self.index..].trim_start().len();
        let mut start = self.index;
        let mut quoted_end = None;
        if bytes.get(self.index) == Some(&b'"') {
            *quoted = true;
            self.index += 1;
            while let Some(&b) = bytes.get(self.index) {
                self.index += if b == b'\\' { 2 } else { 1 };
                if b == b'"' {
                    break;
                }
            }
            // An escape as the last byte.
            self.index = self.index.min(bytes.len());
            while !self.text.is_char_boundary(self.index) {
                self.index += 1;
            }
            // Whatever is between the closing quote and the delimiter is dropped.
            quoted_end = Some(self.index);
            ignore_comma = false;
        }
        let mut end = End::Header;
        while let Some(&b) = bytes.get(self.index) {
            end = match b {
                b';' => End::Token,
                b'=' if !ignore_equals => End::Equals,
                b',' if ignore_comma => {
                    start = self.index + 1;
                    ignore_comma = false;
                    End::Header
                }
                b',' if self.list => End::Cookie,
                _ => End::Header,
            };
            if end != End::Header {
                break;
            }
            self.index += 1;
        }
        let token = &self.text[start..quoted_end.unwrap_or(self.index)];
        if end != End::Header {
            self.index += 1;
        }
        // Quoted text is kept as it is.
        (if *quoted { token } else { token.trim() }, end)
    }

    fn next_token(&mut self, first: bool) -> Option<Token<'a>> {
        let mut quoted = false;
        let (name, end) = self.find_next(false, false, &mut quoted);
        if end != End::Equals {
            let ends_cookie = end == End::Cookie;
            // `;;` has an empty name, which is skipped later on. Nothing at
            // all, as after a trailing `,`, is not a token.
            if name.is_empty() && end != End::Token {
                return ends_cookie.then_some(Token { name: "", value: None, quoted, ends_cookie });
            }
            return Some(Token { name, value: None, quoted, ends_cookie });
        }
        let is_expires = self.list && !first && name.eq_ignore_ascii_case("Expires");
        let (value, end) = self.find_next(is_expires, true, &mut quoted);
        Some(Token { name, value: Some(value), quoted, ends_cookie: end == End::Cookie })
    }

    /// The next cookie, or `None` if there is only white space left. One that
    /// can't be parsed comes back without a name.
    pub(super) fn next_cookie(&mut self) -> Option<Cookie> {
        let first = loop {
            if self.at_end() {
                return None;
            }
            match self.next_token(true) {
                None => return None,
                // An empty element between commas.
                Some(t) if t.ends_cookie && t.name.is_empty() && t.value.is_none() => {}
                Some(t) => break t,
            }
        };
        let mut cookie = Cookie::unnamed();
        cookie.try_set_name(first.name);
        cookie.set_value(first.value.unwrap_or_default());
        let mut done = first.ends_cookie;
        // Only the first occurrence of an attribute counts, and Expires and
        // Max-Age are the same one.
        let mut seen: Vec<Attribute> = Vec::new();
        while !done && !self.at_end() {
            let Some(token) = self.next_token(false) else { break };
            done = token.ends_cookie;
            let Some(&(_, attribute)) = ATTRIBUTES.iter().find(|(n, _)| n.eq_ignore_ascii_case(token.name)) else {
                continue;
            };
            let slot = if attribute == Attribute::MaxAge { Attribute::Expires } else { attribute };
            if seen.contains(&slot) || !apply(&mut cookie, attribute, &token) {
                continue;
            }
            seen.push(slot);
        }
        Some(cookie)
    }
}

/// Sets one attribute; `false` if it is not in the form it needs (a flag
/// with a value, or a value that is missing), in which case it is ignored.
fn apply(cookie: &mut Cookie, attribute: Attribute, token: &Token<'_>) -> bool {
    let Some(value) = token.value else {
        match attribute {
            Attribute::Discard => cookie.set_discard(true),
            Attribute::Secure => cookie.set_secure(true),
            Attribute::HttpOnly => cookie.set_http_only(true),
            // As in .NET, `Port` alone doesn't restrict the cookie.
            Attribute::Port => {}
            _ => return false,
        }
        return true;
    };
    let valid = match attribute {
        Attribute::Comment => {
            cookie.set_comment(value);
            true
        }
        Attribute::CommentUrl => {
            cookie.set_comment_uri(Uri::try_create(check_quoted(value), UriKind::Absolute));
            true
        }
        Attribute::Domain => {
            cookie.set_domain(check_quoted(value));
            cookie.quoted_domain = token.quoted;
            true
        }
        Attribute::Path => {
            cookie.set_path(value);
            true
        }
        Attribute::Expires => {
            let expires = parse_cookie_date(check_quoted(value));
            cookie.set_expires(expires);
            expires.is_some()
        }
        Attribute::MaxAge => {
            let expires = parse_max_age(check_quoted(value).trim());
            cookie.set_expires(expires);
            expires.is_some()
        }
        Attribute::Port => cookie.set_port(value).is_ok(),
        Attribute::Version => {
            match check_quoted(value).trim().parse::<i32>().ok().and_then(|v| u32::try_from(v).ok()) {
                Some(version) => {
                    cookie.set_version(version);
                    cookie.quoted_version = token.quoted;
                    true
                }
                None => false,
            }
        }
        Attribute::Discard | Attribute::Secure | Attribute::HttpOnly => return false,
    };
    if !valid {
        // The container rejects a cookie without a name.
        cookie.try_set_name("");
    }
    true
}

/// When a `Max-Age` ends. One past the last date a [`DateTime`] can hold is
/// that date; .NET rejects a cookie for more seconds than an `int` holds.
fn parse_max_age(value: &str) -> Option<DateTime> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() < value.len() {
        return Some(DateTime::UNIX_EPOCH);
    }
    let far = DateTime::MAX_VALUE.specify_kind(DateTimeKind::Utc);
    Some(value.parse::<u32>().ok().and_then(|s| DateTime::utc_now().add_seconds(f64::from(s)).ok()).unwrap_or(far))
}
