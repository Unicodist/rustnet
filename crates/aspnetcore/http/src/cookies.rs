//! Request and response cookies.

use crate::{HttpContext, values};
use http::header::{COOKIE, HeaderMap, HeaderValue, SET_COOKIE};
use rustnet_extensions_dependency_injection_abstractions::ServiceProviderExt;
use rustnet_extensions_logging_abstractions::{ILoggerFactory, log_warning};
use rustnet_system::{DateTimeOffset, Exception, Result, TimeSpan};
use rustnet_uri::Uri;
use std::collections::HashMap;
use std::fmt::{self, Write};

/// `IRequestCookieCollection`: the cookies a client sent. Names ignore case,
/// and the last of several cookies with one name wins.
///
/// Values are percent-decoded, the counterpart of
/// [`ResponseCookies::append`]. As in .NET, cookies that aren't well-formed
/// are left out, and so are those with an empty value.
///
/// ```
/// use rustnet_aspnetcore_http::RequestCookieCollection;
///
/// let cookies = RequestCookieCollection::parse("theme=dark; name=Ada%20Lovelace");
/// assert_eq!(cookies.get("Theme"), Some("dark"));
/// assert_eq!(cookies.get("name"), Some("Ada Lovelace"));
/// ```
#[derive(Clone, Default)]
pub struct RequestCookieCollection {
    cookies: Vec<(String, String)>,
}

/// With more cookies than this, duplicates are found with a hash table.
const LINEAR_SEARCH: usize = 16;

impl RequestCookieCollection {
    /// Parses the value of a `Cookie` header.
    pub fn parse(header: &str) -> Self {
        Self::from_lines([header.as_bytes()])
    }

    pub(crate) fn from_headers(headers: &HeaderMap) -> Self {
        Self::from_lines(headers.get_all(COOKIE).iter().map(HeaderValue::as_bytes))
    }

    fn from_lines<'a>(lines: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let mut cookies: Vec<(String, String)> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for (name, value) in lines.into_iter().flat_map(|line| line.split(|b| *b == b';')).filter_map(parse_pair) {
            let existing = if cookies.len() < LINEAR_SEARCH {
                cookies.iter().position(|(existing, _)| existing.eq_ignore_ascii_case(name))
            } else {
                if index.is_empty() {
                    index.extend(cookies.iter().enumerate().map(|(i, (name, _))| (name.to_ascii_lowercase(), i)));
                }
                index.get(&name.to_ascii_lowercase()).copied()
            };
            let cookie = (name.to_owned(), Uri::unescape_data_string(value));
            match existing {
                Some(i) => cookies[i] = cookie,
                None => {
                    if !index.is_empty() {
                        index.insert(name.to_ascii_lowercase(), cookies.len());
                    }
                    cookies.push(cookie);
                }
            }
        }
        Self { cookies }
    }

    /// `cookies[key]`
    pub fn get(&self, key: &str) -> Option<&str> {
        self.cookies.iter().find(|(name, _)| values::eq_ignore_case(name, key)).map(|(_, value)| value.as_str())
    }

    /// `ContainsKey(key)`
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.cookies.len()
    }

    /// `Keys`
    pub fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.cookies.iter().map(|(name, _)| name.as_str())
    }

    /// The names and values.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.cookies.iter().map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

impl fmt::Debug for RequestCookieCollection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Values can hold credentials.
        f.debug_set().entries(self.keys()).finish()
    }
}

/// `name=value` as RFC 6265 defines it, or `None`.
fn parse_pair(pair: &[u8]) -> Option<(&str, &str)> {
    let pair = std::str::from_utf8(pair).ok()?.trim_matches([' ', '\t']);
    let (name, value) = pair.split_once('=')?;
    let unquoted = value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(value);
    let valid = is_token(name) && !value.is_empty() && unquoted.bytes().all(is_cookie_octet);
    valid.then_some((name, value))
}

/// Whether `name` is a `token`, which a cookie's name must be.
fn is_token(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn is_cookie_octet(b: u8) -> bool {
    b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b';' | b'\\')
}

/// `SameSiteMode`: whether browsers send a cookie with requests that another
/// site causes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SameSiteMode {
    /// Doesn't say, which leaves it to the browser: most use `Lax`.
    #[default]
    Unspecified,
    /// With every request. Browsers require [`CookieOptions::secure`] too.
    None,
    /// With requests from the same site, and when the user follows a link to it.
    Lax,
    /// Only with requests from the same site.
    Strict,
}

/// `CookieOptions`: the attributes of a cookie.
///
/// ```
/// use rustnet_aspnetcore_http::{CookieOptions, SameSiteMode};
/// use rustnet_system::TimeSpan;
///
/// let options = CookieOptions {
///     http_only: true,
///     secure: true,
///     same_site: SameSiteMode::Lax,
///     max_age: Some(TimeSpan::from_days(30.0).unwrap()),
///     ..Default::default()
/// };
/// assert_eq!(options.path.as_deref(), Some("/"));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct CookieOptions {
    /// `Domain`: also send the cookie to subdomains of this domain. `None`
    /// is only the host that set it.
    pub domain: Option<String>,
    /// `Path`: send the cookie for paths below this one. `/` by default.
    pub path: Option<String>,
    /// `Expires`: when the browser forgets the cookie. Without it and
    /// [`max_age`](Self::max_age), when the browser closes.
    pub expires: Option<DateTimeOffset>,
    /// `MaxAge`: after how long the browser forgets the cookie. Wins over
    /// [`expires`](Self::expires).
    pub max_age: Option<TimeSpan>,
    /// `Secure`: only send the cookie over HTTPS.
    pub secure: bool,
    /// `HttpOnly`: hide the cookie from scripts.
    pub http_only: bool,
    /// `SameSite`
    pub same_site: SameSiteMode,
    /// `Extensions`: further attributes, such as `Partitioned`, added as
    /// they are.
    pub extensions: Vec<String>,
}

impl Default for CookieOptions {
    fn default() -> Self {
        Self {
            domain: None,
            path: Some("/".into()),
            expires: None,
            max_age: None,
            secure: false,
            http_only: false,
            same_site: SameSiteMode::Unspecified,
            extensions: Vec::new(),
        }
    }
}

impl CookieOptions {
    /// `new CookieOptions()`: a cookie for the whole site that lasts until
    /// the browser closes.
    pub fn new() -> Self {
        Self::default()
    }

    /// The value of a `Set-Cookie` header. `value` is already encoded.
    fn header(&self, name: &str, value: &str) -> Result<HeaderValue> {
        if !is_token(name) {
            return Err(Exception::argument("key", format!("Invalid cookie name: {}", name.escape_debug())));
        }
        let mut header = format!("{name}={value}");
        if let Some(expires) = self.expires {
            write!(header, "; expires={}", expires.to_string_format("r")?).expect("a string");
        }
        if let Some(max_age) = self.max_age {
            write!(header, "; max-age={}", max_age.ticks() / TimeSpan::TICKS_PER_SECOND).expect("a string");
        }
        for (attribute, value) in [("domain", &self.domain), ("path", &self.path)] {
            let Some(value) = value.as_deref().filter(|value| !value.is_empty()) else { continue };
            // A semicolon would add attributes.
            check_attribute(attribute, value, !value.contains(';'))?;
            write!(header, "; {attribute}={value}").expect("a string");
        }
        if self.secure {
            header.push_str("; secure");
        }
        header.push_str(match self.same_site {
            SameSiteMode::Unspecified => "",
            SameSiteMode::None => "; samesite=none",
            SameSiteMode::Lax => "; samesite=lax",
            SameSiteMode::Strict => "; samesite=strict",
        });
        if self.http_only {
            header.push_str("; httponly");
        }
        for extension in &self.extensions {
            check_attribute("extension", extension, true)?;
            write!(header, "; {extension}").expect("a string");
        }
        crate::headers::parse_value(&header)
    }

    /// Whether [`ResponseCookies::delete_with`] replaces the cookie that
    /// `line` sets: one with this name, and these domain and path if given.
    fn deletes(&self, name: &str, line: &str) -> bool {
        let mut parts = line.split(';').map(str::trim);
        let named =
            parts.next().and_then(|pair| pair.split_once('=')).is_some_and(|(n, _)| n.eq_ignore_ascii_case(name));
        let has = |attribute: &str, wanted: &Option<String>| {
            let Some(wanted) = wanted.as_deref().filter(|wanted| !wanted.is_empty()) else { return true };
            parts
                .clone()
                .filter_map(|part| part.split_once('='))
                .any(|(key, value)| key.eq_ignore_ascii_case(attribute) && value.eq_ignore_ascii_case(wanted))
        };
        named && has("domain", &self.domain) && has("path", &self.path)
    }
}

/// Fails for an attribute that a header can't hold, before the error could
/// quote the whole header with the cookie's value.
fn check_attribute(name: &str, value: &str, allowed: bool) -> Result<()> {
    if allowed && HeaderValue::from_str(value).is_ok() {
        return Ok(());
    }
    Err(Exception::argument(name, format!("Invalid cookie {name}: {value:?}")))
}

/// `IResponseCookies`: sets cookies in the client. From
/// [`HttpResponse::cookies`](crate::HttpResponse::cookies).
///
/// ```
/// use rustnet_aspnetcore_http::{CookieOptions, HttpContext};
///
/// fn remember(context: &HttpContext, theme: &str) -> rustnet_system::Result<()> {
///     let options = CookieOptions { http_only: true, secure: true, ..Default::default() };
///     context.response().cookies().append_with("theme", theme, &options)
/// }
/// ```
///
/// Clients can read and change their cookies. Data that must stay secret or
/// unchanged needs protection: see `rustnet-aspnetcore-data-protection`.
///
/// Every method fails once the response has started.
#[derive(Clone)]
pub struct ResponseCookies {
    pub(crate) context: HttpContext,
}

impl ResponseCookies {
    /// `Append(key, value)`: sets a cookie for the whole site that lasts
    /// until the browser closes. The value is percent-encoded.
    pub fn append(&self, key: &str, value: &str) -> Result<()> {
        self.append_with(key, value, &CookieOptions::default())
    }

    /// `Append(key, value, options)`. Fails with `ArgumentException` for a
    /// name that a cookie can't have.
    pub fn append_with(&self, key: &str, value: &str, options: &CookieOptions) -> Result<()> {
        let header = options.header(key, &Uri::escape_data_string(value))?;
        if options.same_site == SameSiteMode::None && !options.secure {
            self.warn_not_secure(key);
        }
        self.context.response().headers().change(|map| map.append(SET_COOKIE, header)).map(drop)
    }

    /// `Delete(key)`: tells the client to forget a cookie of the path `/`.
    pub fn delete(&self, key: &str) -> Result<()> {
        self.delete_with(key, &CookieOptions::default())
    }

    /// `Delete(key, options)`: tells the client to forget a cookie. It only
    /// does if the domain and path are those the cookie was set with.
    pub fn delete_with(&self, key: &str, options: &CookieOptions) -> Result<()> {
        let expired = CookieOptions {
            expires: Some(DateTimeOffset::from_unix_time_seconds(0)?),
            max_age: None,
            ..options.clone()
        };
        let header = expired.header(key, "")?;
        self.context.response().headers().change(|map| {
            // A cookie this response set before must not come back.
            let lines: Vec<HeaderValue> = map.get_all(SET_COOKIE).iter().cloned().collect();
            map.remove(SET_COOKIE);
            for line in lines {
                if !options.deletes(key, &crate::headers::decode(&line)) {
                    map.append(SET_COOKIE, line);
                }
            }
            map.append(SET_COOKIE, header);
        })
    }

    #[cold]
    fn warn_not_secure(&self, name: &str) {
        if let Ok(Some(loggers)) = self.context.request_services().get_service::<dyn ILoggerFactory>() {
            log_warning!(
                loggers.create_logger("Microsoft.AspNetCore.Http.ResponseCookies"),
                event_id = 1,
                "The cookie '{name}' has set 'SameSite=None' and must also set 'Secure'.",
                name
            );
        }
    }
}

impl fmt::Debug for ResponseCookies {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResponseCookies")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(header: &str) -> Vec<(String, String)> {
        RequestCookieCollection::parse(header).cookies
    }

    /// The answers of ASP.NET Core 10.
    #[test]
    fn reads_what_aspnet_core_reads() {
        for (header, expected) in [
            ("a=b; c=d", &[("a", "b"), ("c", "d")] as &[_]),
            ("a=b;c=d;", &[("a", "b"), ("c", "d")]),
            (";a=b;  ;\tc=d\t;", &[("a", "b"), ("c", "d")]),
            ("a=1; b=2; A=3", &[("A", "3"), ("b", "2")]),
            ("a=b,c=d", &[]),
            ("a", &[]),
            ("a=; c=d", &[("c", "d")]),
            ("=b", &[]),
            ("a =b; a= b; c=d", &[("c", "d")]),
            ("a=\"b c\"; d=e", &[("d", "e")]),
            ("a=\"b;c\"; d=e", &[("d", "e")]),
            ("a=\"b\"; d=\"\"", &[("a", "\"b\""), ("d", "\"\"")]),
            ("a=\"b\"x; a=\"b; d=e", &[("d", "e")]),
            ("a==b=; d=e", &[("a", "=b="), ("d", "e")]),
            ("a=%20%C3%A9%zz%2; b=%FF%25", &[("a", " é%zz%2"), ("b", "%FF%")]),
            ("%61=x+y", &[("%61", "x+y")]),
            ("a@b=c; é=b; b=é; d=e", &[("d", "e")]),
            ("a=b\\c; d=(x)/?&<'>", &[("d", "(x)/?&<'>")]),
            ("$Version=1; a=b", &[("$Version", "1"), ("a", "b")]),
        ] {
            let expected: Vec<_> = expected.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect();
            assert_eq!(parsed(header), expected, "{header}");
        }
    }

    #[test]
    fn many_cookies() {
        let header: Vec<_> = (0..5000).map(|i| format!("n{i}={i}")).collect();
        let cookies = RequestCookieCollection::parse(&format!("{}; N3=x; N4999=y", header.join("; ")));
        assert_eq!(cookies.count(), 5000);
        assert_eq!((cookies.get("n3"), cookies.get("n15"), cookies.get("n4999")), (Some("x"), Some("15"), Some("y")));
    }
}
