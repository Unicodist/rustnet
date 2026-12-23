//! `Cookie`.

use std::fmt;
use std::hash::{Hash, Hasher};

use rustnet_system::{DateTime, Result};
use rustnet_uri::{Uri, UriHostNameType, UriKind};

use super::{cookie_exception, invalid_attribute};

/// Which specification a cookie follows; decides its default path and
/// whether its attributes are sent back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Variant {
    /// Netscape / RFC 6265: what every current server sends.
    Plain,
    Rfc2109,
    Rfc2965,
}

/// `Cookie`: a name and value, and the attributes that say which requests
/// they are sent with.
///
/// ```
/// use rustnet_net_http::Cookie;
///
/// let mut cookie = Cookie::with_domain("theme", "dark", "/", "example.com")?;
/// cookie.set_secure(true);
/// assert_eq!(cookie.to_string(), "theme=dark");
/// assert!(Cookie::new("bad;name", "").is_err());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// A session cookie, which .NET marks with `Expires == DateTime.MinValue`,
/// has [`expires`](Self::expires) `None`.
#[derive(Clone)]
pub struct Cookie {
    pub(super) name: String,
    pub(super) value: String,
    comment: String,
    comment_uri: Option<Uri>,
    discard: bool,
    domain: String,
    domain_implicit: bool,
    /// The domain without its leading dot, in lower case and punycode.
    domain_key: String,
    expires: Option<DateTime>,
    http_only: bool,
    path: String,
    path_implicit: bool,
    port: String,
    /// The ports in `port`; `None` if there is no `Port` attribute.
    port_list: Option<Vec<u16>>,
    secure: bool,
    time_stamp: DateTime,
    version: u32,
    variant: Variant,
    pub(super) quoted_version: bool,
    pub(super) quoted_domain: bool,
}

fn is_valid_name(name: &str) -> bool {
    !(name.is_empty()
        || name.starts_with(['$', ' '])
        || name.ends_with(' ')
        // A space inside is tolerated, as browsers do.
        || name.contains(|c: char| matches!(c, '=' | ';' | ',') || c.is_ascii_control()))
}

/// Whether `value` is one quoted string, with any quotes inside escaped.
fn is_quoted_string(value: &str) -> bool {
    let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else { return false };
    let mut escaped = false;
    for b in inner.bytes() {
        match b {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return false,
            _ => {}
        }
    }
    !escaped
}

/// The host cookies are matched against: in punycode, which is what servers
/// write in `Domain` (.NET compares the Unicode form, and rejects them).
pub(super) fn cookie_host(uri: &Uri) -> Result<&str> {
    if uri.host_name_type()? == UriHostNameType::IPv6 { uri.host() } else { uri.idn_host() }
}

/// Whether `value` can be sent in a `Cookie` header without ending early.
/// .NET refuses an unquoted `,` too, which servers do use and no recipient
/// gives a meaning to.
fn is_sendable(value: &str) -> bool {
    (!value.contains(';') || is_quoted_string(value)) && !value.contains(|c: char| c.is_ascii_control() && c != '\t')
}

/// Domain matching from RFC 6265 section 5.1.3, plus .NET's rule that a
/// single-label domain (`com`, `localhost`) has to match exactly. Public
/// suffixes with a dot (`co.uk`) are not recognized, as in .NET. The dot
/// that ends a fully qualified name (`com.`) doesn't separate labels.
fn host_matches_domain(host: &str, domain: &str) -> bool {
    match host.strip_suffix(domain) {
        None => false,
        Some("") => true,
        Some(rest) => {
            rest.ends_with('.')
                && without_root(domain).contains('.')
                && without_root(host).parse::<std::net::IpAddr>().is_err()
        }
    }
}

/// A host name without the final dot of a fully qualified one.
pub(super) fn without_root(host: &str) -> &str {
    host.strip_suffix('.').unwrap_or(host)
}

fn is_valid_domain_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

fn strip_leading_dot(domain: &str) -> &str {
    domain.strip_prefix('.').unwrap_or(domain)
}

impl Cookie {
    /// A cookie whose name is not valid (yet): what the parser starts from.
    pub(super) fn unnamed() -> Self {
        Cookie {
            name: String::new(),
            value: String::new(),
            comment: String::new(),
            comment_uri: None,
            discard: false,
            domain: String::new(),
            domain_implicit: true,
            domain_key: String::new(),
            expires: None,
            http_only: false,
            path: String::new(),
            path_implicit: true,
            port: String::new(),
            port_list: None,
            secure: false,
            time_stamp: DateTime::utc_now(),
            version: 0,
            variant: Variant::Plain,
            quoted_version: false,
            quoted_domain: false,
        }
    }

    /// `new Cookie(name, value)`. Fails with `CookieException` for an
    /// invalid name.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Result<Self> {
        let mut cookie = Self::unnamed();
        cookie.set_name(name)?;
        cookie.value = value.into();
        Ok(cookie)
    }

    /// `new Cookie(name, value, path)`
    pub fn with_path(name: impl Into<String>, value: impl Into<String>, path: impl Into<String>) -> Result<Self> {
        let mut cookie = Self::new(name, value)?;
        cookie.set_path(path);
        Ok(cookie)
    }

    /// `new Cookie(name, value, path, domain)`
    pub fn with_domain(
        name: impl Into<String>,
        value: impl Into<String>,
        path: impl Into<String>,
        domain: impl Into<String>,
    ) -> Result<Self> {
        let mut cookie = Self::with_path(name, value, path)?;
        cookie.set_domain(domain);
        Ok(cookie)
    }

    /// `Name`
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `Name = value`. Fails with `CookieException` if it is empty, starts
    /// with `$` or a space, ends with a space, or contains `=`, `;`, `,`, a
    /// tab, a new line or NUL.
    pub fn set_name(&mut self, name: impl Into<String>) -> Result<()> {
        let name = name.into();
        if !self.try_set_name(&name) {
            return Err(invalid_attribute("Name", &name));
        }
        Ok(())
    }

    /// .NET's `InternalSetName`: an invalid name leaves the cookie unnamed,
    /// which is how the parser marks a cookie to reject.
    pub(super) fn try_set_name(&mut self, name: &str) -> bool {
        self.name.clear();
        let valid = is_valid_name(name);
        if valid {
            self.name.push_str(name);
        }
        valid
    }

    /// `Value`
    pub fn value(&self) -> &str {
        &self.value
    }

    /// `Value = value`. Not checked until the cookie is added to a
    /// [`CookieContainer`](super::CookieContainer): `;` is only allowed inside
    /// a quoted value, and control characters never are.
    pub fn set_value(&mut self, value: impl Into<String>) {
        self.value = value.into();
    }

    /// `Comment`
    pub fn comment(&self) -> &str {
        &self.comment
    }

    /// `Comment = value`
    pub fn set_comment(&mut self, comment: impl Into<String>) {
        self.comment = comment.into();
    }

    /// `CommentUri`
    pub fn comment_uri(&self) -> Option<&Uri> {
        self.comment_uri.as_ref()
    }

    /// `CommentUri = value`
    pub fn set_comment_uri(&mut self, comment_uri: Option<Uri>) {
        self.comment_uri = comment_uri;
    }

    /// `Discard`: the server asked to forget the cookie when the session ends.
    pub fn discard(&self) -> bool {
        self.discard
    }

    /// `Discard = value`
    pub fn set_discard(&mut self, discard: bool) {
        self.discard = discard;
    }

    /// `Domain`: empty until set, or until the cookie is added to a
    /// container (then the host that set it).
    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// `Domain = value`: the cookie is sent to this host and its
    /// subdomains. A leading dot makes no difference.
    pub fn set_domain(&mut self, domain: impl Into<String>) {
        self.set_domain_and_key(domain.into());
        self.domain_implicit = false;
    }

    fn set_domain_and_key(&mut self, domain: String) {
        self.domain_key = strip_leading_dot(&domain).to_ascii_lowercase();
        if !domain.is_ascii() {
            let as_uri = Uri::try_create(&format!("http://{}/", self.domain_key), UriKind::Absolute);
            if let Some(punycode) = as_uri.as_ref().and_then(|u| u.idn_host().ok()) {
                self.domain_key = punycode.to_ascii_lowercase();
            }
        }
        self.domain = domain;
    }

    /// Whether the domain is that of the host that set the cookie, which
    /// is then the only one it is sent to.
    pub(super) fn domain_implicit(&self) -> bool {
        self.domain_implicit
    }

    /// What the container files the cookie under.
    pub(super) fn domain_key(&self) -> &str {
        &self.domain_key
    }

    /// `Expires`: `None` for a session cookie (.NET's `DateTime.MinValue`).
    pub fn expires(&self) -> Option<DateTime> {
        self.expires
    }

    /// `Expires = value`. A time of [`DateTimeKind::Unspecified`] is taken as
    /// local, as in .NET.
    ///
    /// [`DateTimeKind::Unspecified`]: rustnet_system::DateTimeKind::Unspecified
    pub fn set_expires(&mut self, expires: impl Into<Option<DateTime>>) {
        self.expires = expires.into().filter(|e| *e != DateTime::MIN_VALUE);
    }

    /// `Expired`
    pub fn expired(&self) -> bool {
        self.expires.is_some() && self.expired_at(DateTime::utc_now())
    }

    pub(super) fn expired_at(&self, utc_now: DateTime) -> bool {
        self.expires.is_some_and(|e| e.to_universal_time() <= utc_now)
    }

    /// `Expired = value`: `true` expires the cookie now; `false` does
    /// nothing, as in .NET.
    pub fn set_expired(&mut self, expired: bool) {
        if expired {
            self.expires = Some(DateTime::utc_now());
        }
    }

    /// `HttpOnly`
    pub fn http_only(&self) -> bool {
        self.http_only
    }

    /// `HttpOnly = value`
    pub fn set_http_only(&mut self, http_only: bool) {
        self.http_only = http_only;
    }

    /// `Path`
    pub fn path(&self) -> &str {
        &self.path
    }

    /// `Path = value`: the cookie is sent to this path and those below it.
    pub fn set_path(&mut self, path: impl Into<String>) {
        self.path = path.into();
        self.path_implicit = false;
    }

    /// `Port`: the quoted list of ports, or empty for any port.
    pub fn port(&self) -> &str {
        &self.port
    }

    /// `Port = value`: a quoted list of ports the cookie is sent to, such as
    /// `"\"80,8080\""`; empty for any. Fails with `CookieException` for
    /// anything else. A port makes this a version 1 cookie.
    pub fn set_port(&mut self, port: impl Into<String>) -> Result<()> {
        let port = port.into();
        if port.is_empty() {
            self.port.clear();
            self.port_list = None;
            return Ok(());
        }
        let ports = port
            .strip_prefix('"')
            .and_then(|p| p.strip_suffix('"'))
            .and_then(|list| {
                list.split([' ', ',', '"'])
                    .filter(|p| !p.is_empty())
                    .map(|p| p.parse::<u16>().ok())
                    .collect::<Option<Vec<_>>>()
            })
            .filter(|ports| !ports.is_empty())
            .ok_or_else(|| invalid_attribute("Port", &port))?;
        self.port_list = Some(ports);
        self.port = port;
        self.version = 1;
        self.variant = Variant::Rfc2965;
        Ok(())
    }

    pub(super) fn port_list(&self) -> Option<&[u16]> {
        self.port_list.as_deref()
    }

    /// `Secure`: only sent over HTTPS.
    pub fn secure(&self) -> bool {
        self.secure
    }

    /// `Secure = value`
    pub fn set_secure(&mut self, secure: bool) {
        self.secure = secure;
    }

    /// `TimeStamp`: when the cookie was created, in UTC.
    pub fn time_stamp(&self) -> DateTime {
        self.time_stamp
    }

    /// `Version`: 0, unless the cookie follows RFC 2109 or RFC 2965.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// `Version = value`
    pub fn set_version(&mut self, version: u32) {
        self.version = version;
        if version > 0 && self.variant < Variant::Rfc2109 {
            self.variant = Variant::Rfc2109;
        }
    }

    pub(super) fn variant(&self) -> Variant {
        self.variant
    }

    /// Whether both are the same cookie to a container: name (ignoring
    /// case), domain and path, as .NET's `CookieComparer` does.
    pub(super) fn is_same(&self, other: &Cookie) -> bool {
        self.name.eq_ignore_ascii_case(&other.name) && self.domain_key == other.domain_key && self.path == other.path
    }

    /// Checks every attribute against the URI the cookie comes from, and
    /// fills in the domain and path it didn't set.
    pub(super) fn verify_and_set_defaults(&mut self, uri: &Uri) -> Result<()> {
        let host = cookie_host(uri)?;
        if self.version == 0 {
            self.variant = Variant::Plain;
        }

        if !is_valid_name(&self.name) {
            return Err(invalid_attribute("Name", &self.name));
        }
        if !is_sendable(&self.value) {
            // Named, not quoted: the value may be a credential.
            return Err(cookie_exception(format!("The 'Value' part of the cookie '{}' is invalid.", self.name)));
        }
        if !is_sendable(&self.comment) {
            return Err(invalid_attribute("Comment", &self.comment));
        }
        if !is_sendable(&self.path) {
            return Err(invalid_attribute("Path", &self.path));
        }

        if self.domain_implicit {
            self.set_domain_and_key(host.to_owned());
        } else if !is_valid_domain_name(&self.domain_key)
            || !host_matches_domain(&host.to_ascii_lowercase(), &self.domain_key)
        {
            return Err(invalid_attribute("Domain", &self.domain));
        }

        if self.path_implicit {
            let path = uri.absolute_path()?;
            let last_slash = path.rfind('/');
            self.path = match (self.variant, last_slash) {
                // RFC 6265 section 5.1.4.
                (Variant::Plain, None | Some(0)) => "/",
                (Variant::Plain | Variant::Rfc2109, Some(slash)) => &path[..slash],
                (Variant::Rfc2109, None) => "",
                (Variant::Rfc2965, slash) => &path[..slash.map_or(0, |s| s + 1)],
            }
            .to_owned();
        }

        if let Some(ports) = &self.port_list {
            let port = uri.port()?;
            if !ports.iter().any(|p| i32::from(*p) == port) {
                return Err(invalid_attribute("Port", &self.port));
            }
        }
        Ok(())
    }

    /// Keeps `path` even though it was derived from a URI.
    pub(super) fn keep_path(&mut self, path: &str) {
        path.clone_into(&mut self.path);
    }

    pub(super) fn has_derived_path(&self) -> bool {
        self.path_implicit && !self.path.is_empty()
    }

    /// Writes the cookie as it goes into a `Cookie` header.
    pub(super) fn write_to(&self, out: &mut impl fmt::Write) -> fmt::Result {
        if self.version != 0 {
            let quote = if self.quoted_version { "\"" } else { "" };
            write!(out, "$Version={quote}{}{quote}; ", self.version)?;
        }
        if !self.name.is_empty() || !self.value.is_empty() {
            out.write_str(&self.name)?;
            out.write_char('=')?;
            out.write_str(&self.value)?;
        }
        if self.variant != Variant::Plain {
            if !self.path_implicit && !self.path.is_empty() {
                write!(out, "; $Path={}", self.path)?;
            }
            if !self.domain_implicit && !self.domain.is_empty() {
                let quote = if self.quoted_domain { "\"" } else { "" };
                write!(out, "; $Domain={quote}{}{quote}", self.domain)?;
            }
        }
        if !self.port.is_empty() {
            write!(out, "; $Port={}", self.port)?;
        }
        Ok(())
    }
}

/// The error for a cookie the parser marked as invalid.
pub(super) fn format_error() -> rustnet_system::Exception {
    cookie_exception("Cookie format error.")
}

/// `ToString()`: `name=value`, as sent in a `Cookie` header.
impl fmt::Display for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_to(f)
    }
}

/// Leaves out the value, which is often a credential.
impl fmt::Debug for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cookie")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .field("path", &self.path)
            .field("expires", &self.expires)
            .field("secure", &self.secure)
            .field("http_only", &self.http_only)
            .finish_non_exhaustive()
    }
}

/// `Equals`: the same name (ignoring case), value, path, domain and version.
impl PartialEq for Cookie {
    fn eq(&self, other: &Self) -> bool {
        self.is_same(other) && self.value == other.value && self.version == other.version
    }
}

impl Eq for Cookie {}

impl Hash for Cookie {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.to_ascii_lowercase().hash(state);
        self.value.hash(state);
        self.path.hash(state);
        self.domain_key.hash(state);
        self.version.hash(state);
    }
}
