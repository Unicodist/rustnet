//! `System.UriBuilder`.

use std::fmt;

use rustnet_system::{Exception, Result};

use crate::escape;
use crate::syntax::{Syntax, flags as sf};
use crate::{Uri, UriKind};

/// `System.UriBuilder`: builds a [`Uri`] from its parts, or takes one
/// apart for editing.
///
/// ```
/// use rustnet_uri::UriBuilder;
///
/// let mut b = UriBuilder::new();
/// b.set_scheme("https")?;
/// b.set_host("example.com")?;
/// b.set_path("docs/a b");
/// b.set_query("lang=en");
/// assert_eq!(b.to_string()?, "https://example.com/docs/a%20b?lang=en");
///
/// let mut b = UriBuilder::with_uri_string("http://user:pw@host:8080/p?q#f")?;
/// assert_eq!((b.user_name(), b.password(), b.port()), ("user", "pw", 8080));
/// b.set_port(-1)?;
/// assert_eq!(b.uri()?.absolute_uri()?, "http://user:pw@host/p?q#f");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone)]
pub struct UriBuilder {
    scheme: String,
    username: String,
    password: String,
    host: String,
    port: i32,
    path: String,
    query: String,
    fragment: String,
    uri: Option<Uri>,
}

impl Default for UriBuilder {
    fn default() -> Self {
        Self::new()
    }
}

fn bad_host() -> Exception {
    Exception::argument("value", "Invalid URI: The hostname could not be parsed.")
}

impl UriBuilder {
    /// `new UriBuilder()`: `http://localhost/`.
    pub fn new() -> Self {
        UriBuilder {
            scheme: "http".to_owned(),
            username: String::new(),
            password: String::new(),
            host: "localhost".to_owned(),
            port: -1,
            path: "/".to_owned(),
            query: String::new(),
            fragment: String::new(),
            uri: None,
        }
    }

    /// `new UriBuilder(uri)`: a string without a scheme is taken as
    /// `http://` + `uri`.
    pub fn with_uri_string(uri: &str) -> Result<Self> {
        let mut parsed = Uri::with_kind(uri, UriKind::RelativeOrAbsolute)?;
        if !parsed.is_absolute_uri() {
            parsed = Uri::new(&format!("http://{uri}"))?;
        }
        Self::with_uri(&parsed)
    }

    /// `new UriBuilder(Uri)`.
    ///
    /// Fails with `InvalidOperationException` for a relative URI.
    pub fn with_uri(uri: &Uri) -> Result<Self> {
        let mut b = Self::new();
        b.set_fields_from_uri(uri)?;
        b.uri = Some(uri.clone());
        Ok(b)
    }

    /// `new UriBuilder(schemeName, hostName)`
    pub fn with_scheme_host(scheme: &str, host: &str) -> Result<Self> {
        let mut b = Self::new();
        b.set_scheme(scheme)?;
        b.set_host(host)?;
        Ok(b)
    }

    /// `new UriBuilder(scheme, host, portNumber)`
    pub fn with_scheme_host_port(scheme: &str, host: &str, port: i32) -> Result<Self> {
        let mut b = Self::with_scheme_host(scheme, host)?;
        b.set_port(port)?;
        Ok(b)
    }

    /// `new UriBuilder(scheme, host, port, pathValue)`
    pub fn with_scheme_host_port_path(scheme: &str, host: &str, port: i32, path: &str) -> Result<Self> {
        let mut b = Self::with_scheme_host_port(scheme, host, port)?;
        b.set_path(path);
        Ok(b)
    }

    /// `new UriBuilder(scheme, host, port, path, extraValue)`: `extra` is
    /// `?query`, `?query#fragment` or `#fragment`.
    ///
    /// Fails with `ArgumentException` when `extra` starts with anything
    /// else.
    pub fn with_scheme_host_port_path_extra(
        scheme: &str,
        host: &str,
        port: i32,
        path: &str,
        extra: &str,
    ) -> Result<Self> {
        let mut b = Self::with_scheme_host_port_path(scheme, host, port, path)?;
        if !extra.is_empty() {
            if extra.starts_with('#') {
                b.fragment = extra.to_owned();
            } else if extra.starts_with('?') {
                match extra.find('#') {
                    None => b.query = extra.to_owned(),
                    Some(i) => {
                        b.query = extra[..i].to_owned();
                        b.fragment = extra[i..].to_owned();
                    }
                }
            } else {
                return Err(Exception::argument("extraValue", "Extra portion of URI not valid."));
            }
            if b.query.len() == 1 {
                b.query.clear();
            }
            if b.fragment.len() == 1 {
                b.fragment.clear();
            }
        }
        Ok(b)
    }

    fn set_fields_from_uri(&mut self, uri: &Uri) -> Result<()> {
        self.scheme = uri.scheme()?.to_owned();
        self.host = uri.host()?.to_owned();
        self.port = uri.port()?;
        self.path = uri.absolute_path()?.to_owned();
        self.query = uri.query()?.to_owned();
        self.fragment = uri.fragment()?.to_owned();
        let user_info = uri.user_info()?;
        if !user_info.is_empty() {
            match user_info.find(':') {
                Some(i) => {
                    self.password = user_info[i + 1..].to_owned();
                    self.username = user_info[..i].to_owned();
                }
                None => self.username = user_info,
            }
        }
        Ok(())
    }

    /// `Scheme`
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// `Scheme = value`: lower-cased; anything from a `:` on is dropped
    /// (`"https://"` gives `https`).
    ///
    /// Fails with `ArgumentException` for an invalid scheme name.
    pub fn set_scheme(&mut self, value: &str) -> Result<()> {
        let mut value = value;
        if !value.is_empty() && !Uri::check_scheme_name(value) {
            if let Some(i) = value.find(':') {
                value = &value[..i];
            }
            if !Uri::check_scheme_name(value) {
                return Err(Exception::argument("value", "Invalid URI: The URI scheme is not valid."));
            }
        }
        self.scheme = value.to_ascii_lowercase();
        self.uri = None;
        Ok(())
    }

    /// `UserName`
    pub fn user_name(&self) -> &str {
        &self.username
    }

    /// `UserName = value`
    pub fn set_user_name(&mut self, value: &str) {
        value.clone_into(&mut self.username);
        self.uri = None;
    }

    /// `Password`
    pub fn password(&self) -> &str {
        &self.password
    }

    /// `Password = value`
    pub fn set_password(&mut self, value: &str) {
        value.clone_into(&mut self.password);
        self.uri = None;
    }

    /// `Host`
    pub fn host(&self) -> &str {
        &self.host
    }

    /// `Host = value`: an IPv6 address gets its brackets.
    ///
    /// Fails with `ArgumentException` when the host contains `/`, `\`, `?`,
    /// `#`, `@`, `[` or `]` (other than an IPv6 address's brackets).
    pub fn set_host(&mut self, value: &str) -> Result<()> {
        const RESERVED: [char; 8] = [':', '/', '\\', '?', '#', '@', '[', ']'];
        let mut host = value.to_owned();
        if value.contains(RESERVED) {
            if !value.contains(':') {
                return Err(bad_host());
            }
            if !(value.starts_with('[') && value.ends_with(']') && value.len() >= 2) {
                host = format!("[{value}]");
            }
            if host[1..host.len() - 1].contains(&RESERVED[1..]) {
                return Err(bad_host());
            }
        }
        self.host = host;
        self.uri = None;
        Ok(())
    }

    /// `Port` (`-1` for the scheme's default).
    pub fn port(&self) -> i32 {
        self.port
    }

    /// `Port = value`
    ///
    /// Fails with `ArgumentOutOfRangeException` outside `-1..=65535`.
    pub fn set_port(&mut self, value: i32) -> Result<()> {
        if value < -1 {
            return Err(Exception::argument_out_of_range(
                "value",
                format!("value ('{value}') must be greater than or equal to '-1'."),
            ));
        }
        if value > 0xFFFF {
            return Err(Exception::argument_out_of_range(
                "value",
                format!("value ('{value}') must be less than or equal to '65535'."),
            ));
        }
        self.port = value;
        self.uri = None;
        Ok(())
    }

    /// `Path`
    pub fn path(&self) -> &str {
        &self.path
    }

    /// `Path = value`: `\` becomes `/` and characters that are not allowed
    /// in a path are escaped (existing `%XX` escapes are kept); empty means
    /// `/`.
    pub fn set_path(&mut self, value: &str) {
        self.path = if value.is_empty() {
            "/".to_owned()
        } else {
            let chars: Vec<char> = value.chars().map(|c| if c == '\\' { '/' } else { c }).collect();
            let mut s = String::with_capacity(value.len());
            escape::escape_string(&chars, &mut s, true, escape::is_unreserved_reserved_except_question_hash);
            s
        };
        self.uri = None;
    }

    /// `Query`: with its `?` (or empty).
    pub fn query(&self) -> &str {
        &self.query
    }

    /// `Query = value`: a `?` is added when missing.
    pub fn set_query(&mut self, value: &str) {
        self.query = if !value.is_empty() && !value.starts_with('?') { format!("?{value}") } else { value.to_owned() };
        self.uri = None;
    }

    /// `Fragment`: with its `#` (or empty).
    pub fn fragment(&self) -> &str {
        &self.fragment
    }

    /// `Fragment = value`: a `#` is added when missing.
    pub fn set_fragment(&mut self, value: &str) {
        self.fragment =
            if !value.is_empty() && !value.starts_with('#') { format!("#{value}") } else { value.to_owned() };
        self.uri = None;
    }

    /// `Uri`: the built URI. Like .NET, the builder's fields are then
    /// replaced by the URI's canonical parts.
    ///
    /// Fails with `UriFormatException` when the parts do not form a valid
    /// URI.
    pub fn uri(&mut self) -> Result<Uri> {
        if let Some(uri) = &self.uri {
            return Ok(uri.clone());
        }
        let uri = Uri::new(&self.to_string()?)?;
        self.set_fields_from_uri(&uri)?;
        self.uri = Some(uri.clone());
        Ok(uri)
    }

    /// `ToString()`: the parts joined into a URI string.
    ///
    /// Fails with `UriFormatException` when a password is set without a
    /// user name.
    #[allow(clippy::inherent_to_string_shadow_display)]
    pub fn to_string(&self) -> Result<String> {
        if self.username.is_empty() && !self.password.is_empty() {
            return Err(Exception::uri_format("Invalid URI: The username:password construct is badly formed."));
        }
        let mut out = String::with_capacity(
            self.scheme.len() + self.host.len() + self.path.len() + self.query.len() + self.fragment.len() + 16,
        );
        if !self.scheme.is_empty() {
            let delimiter = match Syntax::find_built_in(&self.scheme) {
                None => {
                    if self.host.is_empty() {
                        ":"
                    } else {
                        Uri::SCHEME_DELIMITER
                    }
                }
                Some(syntax) => {
                    if syntax.in_fact(sf::MUST_HAVE_AUTHORITY)
                        || (!self.host.is_empty()
                            && syntax.not_any(sf::MAIL_TO_LIKE_URI)
                            && syntax.in_fact(sf::OPTIONAL_AUTHORITY))
                    {
                        Uri::SCHEME_DELIMITER
                    } else {
                        ":"
                    }
                }
            };
            out.push_str(&self.scheme);
            out.push_str(delimiter);
        }
        if !self.username.is_empty() {
            encode_user_info(&self.username, &mut out);
            if !self.password.is_empty() {
                out.push(':');
                encode_user_info(&self.password, &mut out);
            }
            out.push('@');
        }
        if !self.host.is_empty() {
            out.push_str(&self.host);
            if self.port != -1 {
                out.push(':');
                out.push_str(&self.port.to_string());
            }
        }
        if !self.path.is_empty() {
            if !self.path.starts_with('/') && !self.host.is_empty() {
                out.push('/');
            }
            out.push_str(&self.path);
        }
        out.push_str(&self.query);
        out.push_str(&self.fragment);
        Ok(out)
    }
}

/// `EncodeUserInfo`: escapes the characters that would end the user info.
fn encode_user_info(input: &str, out: &mut String) {
    for c in input.chars() {
        match c {
            '/' => out.push_str("%2F"),
            '\\' => out.push_str("%5C"),
            '?' => out.push_str("%3F"),
            '#' => out.push_str("%23"),
            '@' => out.push_str("%40"),
            _ => out.push(c),
        }
    }
}

impl PartialEq for UriBuilder {
    /// `Equals(object)`: the built URIs are equal.
    fn eq(&self, other: &Self) -> bool {
        match (self.to_string(), other.to_string()) {
            (Ok(a), Ok(b)) => match Uri::new(&a) {
                Ok(uri) => uri == *b.as_str(),
                Err(_) => false,
            },
            _ => false,
        }
    }
}

impl fmt::Debug for UriBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UriBuilder")
            .field("scheme", &self.scheme)
            .field("user_name", &self.username)
            .field("password", &"***")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("path", &self.path)
            .field("query", &self.query)
            .field("fragment", &self.fragment)
            .finish()
    }
}
