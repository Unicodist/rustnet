//! `System.Uri` for rustnet: [`Uri`], [`UriBuilder`] and their enums,
//! ported from .NET 11's `System.Private.Uri`.
//!
//! The parser follows .NET closely: the same scheme table (`http`, `https`,
//! `ws`, `wss`, `ftp`, `file`, `mailto`, `net.tcp`, ...), IRI handling
//! (non-ASCII text is kept, `%XX` escapes of unreserved and non-ASCII
//! characters are decoded), IDN hosts ([`Uri::idn_host`] gives the
//! punycode form), IPv4 shorthand (`127.1`, `0x7f.1`), compressed IPv6
//! with scope ids, implicit file paths (`C:\dir\file`, `\\server\share`,
//! and `/path` on Unix), dot-segment removal, default-port elision and
//! .NET's relative resolution rules.
//!
//! Members that throw in .NET return [`rustnet_system::Result`]:
//! `UriFormatException` for a string that is not a URI and
//! `InvalidOperationException` when an absolute-only property is read on a
//! relative URI.
//!
//! ```
//! use rustnet_uri::{Uri, UriKind, UriPartial};
//!
//! let uri = Uri::new("HTTP://User@Example.COM:80/a/./b/../c?q=1#top")?;
//! assert_eq!(uri.absolute_uri()?, "http://User@example.com/a/c?q=1#top");
//! assert_eq!(uri.host()?, "example.com");
//! assert_eq!(uri.port()?, 80);
//! assert!(uri.is_default_port()?);
//! assert_eq!(uri.get_left_part(UriPartial::Path)?, "http://User@example.com/a/c");
//!
//! let next = Uri::with_base(&uri, "../d/e?x")?;
//! assert_eq!(next.to_string(), "http://User@example.com/d/e?x");
//!
//! let relative = Uri::with_kind("docs/readme.md", UriKind::RelativeOrAbsolute)?;
//! assert!(!relative.is_absolute_uri());
//! # Ok::<(), rustnet_system::Exception>(())
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod builder;
mod escape;
mod host;
mod parser;
mod resolve;
#[cfg(feature = "serde")]
mod serialization;
mod syntax;

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};
use std::str::FromStr;
use std::sync::{Arc, OnceLock};

use rustnet_system::globalization::IFormatProvider;
use rustnet_system::{Exception, IFormattable, Result};

pub use builder::UriBuilder;
use parser::{Format, Parsed, fl};

/// `System.UriKind`: whether a string must be, may be, or must not be an
/// absolute URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UriKind {
    /// `RelativeOrAbsolute`: either kind is accepted.
    #[default]
    RelativeOrAbsolute = 0,
    /// `Absolute`
    Absolute = 1,
    /// `Relative`
    Relative = 2,
}

/// `System.UriFormat`: how escaped characters are rendered by
/// [`Uri::get_components`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UriFormat {
    /// `UriEscaped`: escaped per RFC 3986 (what `AbsoluteUri` returns).
    UriEscaped = 1,
    /// `Unescaped`: every escape is decoded.
    Unescaped = 2,
    /// `SafeUnescaped`: escapes are decoded except those whose characters
    /// would change the meaning of the URI (reserved characters, `%`).
    SafeUnescaped = 3,
}

impl UriFormat {
    fn internal(self) -> Format {
        match self {
            UriFormat::UriEscaped => Format::UriEscaped,
            UriFormat::Unescaped => Format::Unescaped,
            UriFormat::SafeUnescaped => Format::SafeUnescaped,
        }
    }
}

/// `System.UriHostNameType`: the kind of host in a URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UriHostNameType {
    /// `Unknown`: no host, or one that could not be classified.
    Unknown = 0,
    /// `Basic`: a host that is not an internet host (for example a UNC
    /// name or a host of an unknown scheme).
    Basic = 1,
    /// `Dns`: a domain name.
    Dns = 2,
    /// `IPv4`
    IPv4 = 3,
    /// `IPv6`
    IPv6 = 4,
}

/// `System.UriPartial`: where [`Uri::get_left_part`] stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UriPartial {
    /// `Scheme`: `http://`
    Scheme = 0,
    /// `Authority`: `http://user@host:8080`
    Authority = 1,
    /// `Path`: `http://user@host:8080/dir/file`
    Path = 2,
    /// `Query`: `http://user@host:8080/dir/file?q`
    Query = 3,
}

/// `System.UriCreationOptions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UriCreationOptions {
    /// `DangerousDisablePathAndQueryCanonicalization`: keep the path and
    /// query exactly as given (no unescaping, no dot-segment removal, no
    /// slash conversion). [`Uri::get_components`] then refuses the path
    /// and query.
    pub dangerous_disable_path_and_query_canonicalization: bool,
}

/// `System.UriComponents`: the parts of a URI, combined with `|`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UriComponents(u32);

impl UriComponents {
    /// `Scheme`
    pub const SCHEME: Self = Self(0x1);
    /// `UserInfo`
    pub const USER_INFO: Self = Self(0x2);
    /// `Host`
    pub const HOST: Self = Self(0x4);
    /// `Port`: the port, only when it is not the scheme's default.
    pub const PORT: Self = Self(0x8);
    /// `Path`
    pub const PATH: Self = Self(0x10);
    /// `Query`
    pub const QUERY: Self = Self(0x20);
    /// `Fragment`
    pub const FRAGMENT: Self = Self(0x40);
    /// `StrongPort`: the port, even when it is the default.
    pub const STRONG_PORT: Self = Self(0x80);
    /// `NormalizedHost`
    pub const NORMALIZED_HOST: Self = Self(0x100);
    /// `KeepDelimiter`: keep the `:`, `?`, `#` or leading `/` of a single
    /// component.
    pub const KEEP_DELIMITER: Self = Self(0x4000_0000);
    /// `SerializationInfoString`: the whole URI, also for a relative one.
    pub const SERIALIZATION_INFO_STRING: Self = Self(0x8000_0000);
    /// `AbsoluteUri`: every part.
    pub const ABSOLUTE_URI: Self = Self(0x7F);
    /// `HostAndPort`
    pub const HOST_AND_PORT: Self = Self(0x84);
    /// `StrongAuthority`
    pub const STRONG_AUTHORITY: Self = Self(0x86);
    /// `SchemeAndServer`
    pub const SCHEME_AND_SERVER: Self = Self(0xD);
    /// `HttpRequestUrl`: everything but the user info and fragment.
    pub const HTTP_REQUEST_URL: Self = Self(0x3D);
    /// `PathAndQuery`
    pub const PATH_AND_QUERY: Self = Self(0x30);

    /// The raw bits.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Builds a value from raw bits.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// `HasFlag(flag)`
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

impl BitOr for UriComponents {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}
impl BitOrAssign for UriComponents {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
impl BitAnd for UriComponents {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}
impl BitAndAssign for UriComponents {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}
impl Not for UriComponents {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0)
    }
}

impl fmt::Debug for UriComponents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const NAMED: [(u32, &str); 11] = [
            (0x8000_0000, "SerializationInfoString"),
            (0x4000_0000, "KeepDelimiter"),
            (0x100, "NormalizedHost"),
            (0x80, "StrongPort"),
            (0x40, "Fragment"),
            (0x20, "Query"),
            (0x10, "Path"),
            (0x8, "Port"),
            (0x4, "Host"),
            (0x2, "UserInfo"),
            (0x1, "Scheme"),
        ];
        let mut rest = self.0;
        let mut names = Vec::new();
        for (bit, name) in NAMED {
            if rest & bit != 0 {
                names.push(name);
                rest &= !bit;
            }
        }
        if rest != 0 || names.is_empty() {
            return write!(f, "UriComponents({:#x})", self.0);
        }
        names.reverse();
        write!(f, "UriComponents({})", names.join(" | "))
    }
}

const NOT_ABSOLUTE: &str = "This operation is not supported for a relative URI.";

fn not_absolute() -> Exception {
    Exception::invalid_operation(NOT_ABSOLUTE)
}

/// `System.Uri`: an immutable, parsed URI.
///
/// Cloning is cheap (the parsed data is shared). The string-returning
/// properties that .NET caches ([`absolute_uri`](Self::absolute_uri),
/// [`absolute_path`](Self::absolute_path), [`query`](Self::query), ...)
/// are computed once and returned as `&str`.
///
/// Equality and hashing follow .NET's `Uri.Equals`: the user info and
/// fragment are ignored, escapes are compared after safe unescaping, and
/// UNC and DOS file paths compare without regard to case.
///
/// ```
/// use rustnet_uri::Uri;
///
/// let a = Uri::new("http://example.com/a%41b#one")?;
/// let b = Uri::new("http://EXAMPLE.com:80/aAb#two")?;
/// assert_eq!(a, b);
/// assert_eq!(a.absolute_path()?, "/aAb");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone)]
pub struct Uri(Arc<Inner>);

struct Inner {
    p: Parsed,
    absolute_uri: OnceLock<String>,
    path: OnceLock<String>,
    path_and_query: OnceLock<String>,
    query: OnceLock<String>,
    fragment: OnceLock<String>,
    display: OnceLock<String>,
    remote_url: OnceLock<String>,
    idn_host: OnceLock<String>,
}

impl Uri {
    /// `Uri.UriSchemeFile`
    pub const URI_SCHEME_FILE: &'static str = "file";
    /// `Uri.UriSchemeFtp`
    pub const URI_SCHEME_FTP: &'static str = "ftp";
    /// `Uri.UriSchemeSftp`
    pub const URI_SCHEME_SFTP: &'static str = "sftp";
    /// `Uri.UriSchemeFtps`
    pub const URI_SCHEME_FTPS: &'static str = "ftps";
    /// `Uri.UriSchemeGopher`
    pub const URI_SCHEME_GOPHER: &'static str = "gopher";
    /// `Uri.UriSchemeHttp`
    pub const URI_SCHEME_HTTP: &'static str = "http";
    /// `Uri.UriSchemeHttps`
    pub const URI_SCHEME_HTTPS: &'static str = "https";
    /// `Uri.UriSchemeWs`
    pub const URI_SCHEME_WS: &'static str = "ws";
    /// `Uri.UriSchemeWss`
    pub const URI_SCHEME_WSS: &'static str = "wss";
    /// `Uri.UriSchemeMailto`
    pub const URI_SCHEME_MAILTO: &'static str = "mailto";
    /// `Uri.UriSchemeNews`
    pub const URI_SCHEME_NEWS: &'static str = "news";
    /// `Uri.UriSchemeNntp`
    pub const URI_SCHEME_NNTP: &'static str = "nntp";
    /// `Uri.UriSchemeSsh`
    pub const URI_SCHEME_SSH: &'static str = "ssh";
    /// `Uri.UriSchemeTelnet`
    pub const URI_SCHEME_TELNET: &'static str = "telnet";
    /// `Uri.UriSchemeNetTcp`
    pub const URI_SCHEME_NET_TCP: &'static str = "net.tcp";
    /// `Uri.UriSchemeNetPipe`
    pub const URI_SCHEME_NET_PIPE: &'static str = "net.pipe";
    /// `Uri.UriSchemeData`
    pub const URI_SCHEME_DATA: &'static str = "data";
    /// `Uri.SchemeDelimiter`
    pub const SCHEME_DELIMITER: &'static str = "://";

    fn from_parsed(p: Parsed) -> Self {
        Uri(Arc::new(Inner {
            p,
            absolute_uri: OnceLock::new(),
            path: OnceLock::new(),
            path_and_query: OnceLock::new(),
            query: OnceLock::new(),
            fragment: OnceLock::new(),
            display: OnceLock::new(),
            remote_url: OnceLock::new(),
            idn_host: OnceLock::new(),
        }))
    }

    fn create(s: &str, kind: UriKind, options: &UriCreationOptions) -> Result<Uri> {
        Parsed::create(s, kind, options.dangerous_disable_path_and_query_canonicalization)
            .map(Uri::from_parsed)
            .map_err(|e| Exception::uri_format(e.message()))
    }

    /// `new Uri(uriString)`: parses an absolute URI (or an implicit file
    /// path such as `C:\dir\file`).
    ///
    /// Fails with `UriFormatException` when the string is not an absolute
    /// URI.
    pub fn new(uri_string: &str) -> Result<Uri> {
        Self::create(uri_string, UriKind::Absolute, &UriCreationOptions::default())
    }

    /// `new Uri(uriString, uriKind)`
    ///
    /// With [`UriKind::RelativeOrAbsolute`], anything that is not an
    /// absolute URI becomes a relative one; on Unix, `/path` is relative
    /// unless `kind` is [`UriKind::Absolute`] (then it is `file:///path`).
    pub fn with_kind(uri_string: &str, kind: UriKind) -> Result<Uri> {
        Self::create(uri_string, kind, &UriCreationOptions::default())
    }

    /// `new Uri(uriString, in creationOptions)`: an absolute URI.
    pub fn with_options(uri_string: &str, options: &UriCreationOptions) -> Result<Uri> {
        Self::create(uri_string, UriKind::Absolute, options)
    }

    /// `new Uri(baseUri, relativeUri)`: resolves `relative_uri` against
    /// `base_uri`. An absolute `relative_uri` is returned as is.
    ///
    /// Fails with `ArgumentOutOfRangeException` when `base_uri` is
    /// relative, and with `UriFormatException` when the result is not a
    /// valid URI.
    pub fn with_base(base_uri: &Uri, relative_uri: &str) -> Result<Uri> {
        if !base_uri.is_absolute_uri() {
            return Err(base_not_absolute());
        }
        let relative = Self::with_kind(relative_uri, UriKind::RelativeOrAbsolute)?;
        resolve::resolve(base_uri, &relative)
    }

    /// `new Uri(baseUri, relativeUri)` with a parsed relative URI.
    pub fn with_base_uri(base_uri: &Uri, relative_uri: &Uri) -> Result<Uri> {
        if !base_uri.is_absolute_uri() {
            return Err(base_not_absolute());
        }
        resolve::resolve(base_uri, relative_uri)
    }

    /// `Uri.TryCreate(uriString, uriKind, out result)`
    pub fn try_create(uri_string: &str, kind: UriKind) -> Option<Uri> {
        Parsed::create(uri_string, kind, false).ok().map(Uri::from_parsed)
    }

    /// `Uri.TryCreate(uriString, in creationOptions, out result)`: an
    /// absolute URI.
    pub fn try_create_with_options(uri_string: &str, options: &UriCreationOptions) -> Option<Uri> {
        Parsed::create(uri_string, UriKind::Absolute, options.dangerous_disable_path_and_query_canonicalization)
            .ok()
            .map(Uri::from_parsed)
    }

    /// `Uri.TryCreate(baseUri, relativeUri, out result)`
    pub fn try_create_with_base(base_uri: &Uri, relative_uri: &str) -> Option<Uri> {
        let relative = Self::try_create(relative_uri, UriKind::RelativeOrAbsolute)?;
        if relative.is_absolute_uri() {
            return Some(relative);
        }
        Self::try_create_with_base_uri(base_uri, &relative)
    }

    /// `Uri.TryCreate(baseUri, relativeUri, out result)` with a parsed
    /// relative URI.
    pub fn try_create_with_base_uri(base_uri: &Uri, relative_uri: &Uri) -> Option<Uri> {
        if !base_uri.is_absolute_uri() {
            return None;
        }
        resolve::resolve(base_uri, relative_uri).ok()
    }

    pub(crate) fn parsed(&self) -> &Parsed {
        &self.0.p
    }

    fn absolute(&self) -> Result<&Parsed> {
        let p = &self.0.p;
        if p.syntax.is_some() { Ok(p) } else { Err(not_absolute()) }
    }

    pub(crate) fn parts(&self, parts: UriComponents, format: Format) -> String {
        self.0.p.components(parts, format)
    }

    /// `IsAbsoluteUri`
    pub fn is_absolute_uri(&self) -> bool {
        self.0.p.syntax.is_some()
    }

    /// `OriginalString`: the string this URI was created from.
    pub fn original_string(&self) -> &str {
        &self.0.p.original
    }

    /// `AbsoluteUri`: the canonical, escaped URI.
    pub fn absolute_uri(&self) -> Result<&str> {
        self.absolute()?;
        Ok(self.0.absolute_uri.get_or_init(|| self.parts(UriComponents::ABSOLUTE_URI, Format::UriEscaped)))
    }

    fn private_absolute_path(&self) -> &str {
        self.0.path.get_or_init(|| self.parts(UriComponents::PATH | UriComponents::KEEP_DELIMITER, Format::UriEscaped))
    }

    /// `AbsolutePath`: the escaped path (for a DOS path, without the
    /// leading `/`: `C:/dir/file`).
    pub fn absolute_path(&self) -> Result<&str> {
        let p = self.absolute()?;
        let path = self.private_absolute_path();
        Ok(if p.is_dos_path() { path.strip_prefix('/').unwrap_or(path) } else { path })
    }

    /// `LocalPath`: the operating-system form of a file URI
    /// (`C:\dir\file`, `\\server\share\file`, `/home/file`); for other
    /// schemes, the unescaped path.
    pub fn local_path(&self) -> Result<String> {
        Ok(self.absolute()?.local_path())
    }

    /// `Authority`: the host and, when it is not the default, the port.
    pub fn authority(&self) -> Result<String> {
        self.absolute()?;
        Ok(self.parts(UriComponents::HOST | UriComponents::PORT, Format::UriEscaped))
    }

    /// `HostNameType`
    pub fn host_name_type(&self) -> Result<UriHostNameType> {
        Ok(match self.absolute()?.host_type() {
            fl::DNS_HOST_TYPE => UriHostNameType::Dns,
            fl::IPV4_HOST_TYPE => UriHostNameType::IPv4,
            fl::IPV6_HOST_TYPE => UriHostNameType::IPv6,
            fl::BASIC_HOST_TYPE | fl::UNC_HOST_TYPE => UriHostNameType::Basic,
            _ => UriHostNameType::Unknown,
        })
    }

    /// `IsDefaultPort`
    pub fn is_default_port(&self) -> Result<bool> {
        Ok(!self.absolute()?.has(fl::NOT_DEFAULT_PORT))
    }

    /// `IsFile`: whether the scheme is `file`.
    pub fn is_file(&self) -> Result<bool> {
        Ok(self.absolute()?.syntax().scheme_name() == Self::URI_SCHEME_FILE)
    }

    /// `IsLoopback`: whether the host is `localhost`, `loopback`,
    /// `127.x.x.x` or `::1` (also for a file path without a host).
    pub fn is_loopback(&self) -> Result<bool> {
        Ok(self.absolute()?.has(fl::LOOPBACK_HOST))
    }

    /// `IsUnc`: whether this is a UNC path (`\\server\share`).
    pub fn is_unc(&self) -> Result<bool> {
        Ok(self.absolute()?.is_unc_path())
    }

    /// `PathAndQuery`
    pub fn path_and_query(&self) -> Result<&str> {
        let p = self.absolute()?;
        Ok(self.0.path_and_query.get_or_init(|| {
            let mut s = self.parts(UriComponents::PATH_AND_QUERY, Format::UriEscaped);
            if p.is_dos_path() && s.starts_with('/') {
                s.remove(0);
            }
            s
        }))
    }

    /// `Segments`: the path split after each `/`
    /// (`/a/b/c` gives `["/", "a/", "b/", "c"]`).
    pub fn segments(&self) -> Result<Vec<String>> {
        self.absolute()?;
        let path = self.private_absolute_path();
        let mut segments = Vec::new();
        let mut current = 0;
        while current < path.len() {
            let next = path[current..].find('/').map_or(path.len(), |i| current + i + 1);
            segments.push(path[current..next].to_owned());
            current = next;
        }
        Ok(segments)
    }

    /// `Host`: the canonical host (lower-case DNS name, IPv6 in brackets).
    pub fn host(&self) -> Result<&str> {
        Ok(&self.absolute()?.host)
    }

    /// `Port`: the port, or the scheme's default (`-1` when it has none).
    pub fn port(&self) -> Result<i32> {
        let p = self.absolute()?;
        Ok(if p.has(fl::NOT_DEFAULT_PORT) { i32::from(p.offsets.port_value) } else { p.syntax().default_port })
    }

    /// `Query`: the escaped query, with its `?` (or empty).
    pub fn query(&self) -> Result<&str> {
        self.absolute()?;
        Ok(self
            .0
            .query
            .get_or_init(|| self.parts(UriComponents::QUERY | UriComponents::KEEP_DELIMITER, Format::UriEscaped)))
    }

    /// `Fragment`: the escaped fragment, with its `#` (or empty).
    pub fn fragment(&self) -> Result<&str> {
        self.absolute()?;
        Ok(self
            .0
            .fragment
            .get_or_init(|| self.parts(UriComponents::FRAGMENT | UriComponents::KEEP_DELIMITER, Format::UriEscaped)))
    }

    /// `Scheme`: the lower-case scheme name.
    pub fn scheme(&self) -> Result<&str> {
        Ok(self.absolute()?.syntax().scheme_name())
    }

    /// `UserInfo`: the escaped `user:password` part (or empty).
    pub fn user_info(&self) -> Result<String> {
        self.absolute()?;
        Ok(self.parts(UriComponents::USER_INFO, Format::UriEscaped))
    }

    /// `UserEscaped`: always `false` (the obsolete `dontEscape`
    /// constructors are not provided).
    pub fn user_escaped(&self) -> bool {
        false
    }

    /// `DnsSafeHost`: the host as a name resolver wants it (IPv6 without
    /// brackets but with its scope id, escapes decoded).
    pub fn dns_safe_host(&self) -> Result<&str> {
        let p = self.absolute()?;
        let host_type = p.host_type();
        if host_type == fl::IPV6_HOST_TYPE
            || (host_type == fl::BASIC_HOST_TYPE && p.has(fl::HOST_NOT_CANONICAL | fl::E_HOST_NOT_CANONICAL))
        {
            self.idn_host()
        } else {
            Ok(&p.host)
        }
    }

    /// `IdnHost`: the host with internationalized labels in punycode
    /// (`bücher.example` gives `xn--bcher-kva.example`), IPv6 without
    /// brackets.
    ///
    /// Fails with `UriFormatException` when the host has no valid IDNA
    /// form, like .NET.
    pub fn idn_host(&self) -> Result<&str> {
        let p = self.absolute()?;
        if let Some(cached) = self.0.idn_host.get() {
            return Ok(cached);
        }
        let host = &p.host;
        let value = match p.host_type() {
            fl::DNS_HOST_TYPE => parser::idn_equivalent(host).map_err(|()| {
                Exception::uri_format("An invalid Unicode character by IDN standards was specified in the host.")
            })?,
            fl::IPV6_HOST_TYPE => {
                let mut s = host[1..host.len() - 1].to_owned();
                if let Some(scope) = &p.scope_id {
                    s.push_str(scope);
                }
                s
            }
            fl::BASIC_HOST_TYPE if p.has(fl::HOST_NOT_CANONICAL | fl::E_HOST_NOT_CANONICAL) => {
                Self::unescape_data_string(host)
            }
            _ => host.clone(),
        };
        Ok(self.0.idn_host.get_or_init(|| value))
    }

    /// `GetComponents(components, format)`
    ///
    /// Fails with `InvalidOperationException` for a relative URI (unless
    /// only [`UriComponents::SERIALIZATION_INFO_STRING`] is asked for) and
    /// for the path or query of a URI created with
    /// `dangerous_disable_path_and_query_canonicalization`; with
    /// `ArgumentOutOfRangeException` when `SERIALIZATION_INFO_STRING` is
    /// combined with other components.
    pub fn get_components(&self, components: UriComponents, format: UriFormat) -> Result<String> {
        let p = &self.0.p;
        if p.has(fl::DISABLE_PATH_AND_QUERY_CANONICALIZATION) && components.intersects(UriComponents::PATH_AND_QUERY) {
            return Err(Exception::invalid_operation(
                "GetComponents() may not be used for Path/Query on a Uri instance created with UriCreationOptions.DangerousDisablePathAndQueryCanonicalization.",
            ));
        }
        if components.intersects(UriComponents::SERIALIZATION_INFO_STRING)
            && components != UriComponents::SERIALIZATION_INFO_STRING
        {
            return Err(Exception::argument_out_of_range(
                "components",
                "UriComponents.SerializationInfoString must not be combined with other UriComponents.",
            ));
        }
        if p.syntax.is_none() {
            if components == UriComponents::SERIALIZATION_INFO_STRING {
                return Ok(p.relative_string(format.internal()));
            }
            return Err(not_absolute());
        }
        Ok(p.components(components, format.internal()))
    }

    /// `GetLeftPart(part)`: the URI up to and including `part`.
    pub fn get_left_part(&self, part: UriPartial) -> Result<String> {
        let p = self.absolute()?;
        const NON_PATH: UriComponents = UriComponents(0xF);
        Ok(match part {
            UriPartial::Scheme => self.parts(UriComponents::SCHEME | UriComponents::KEEP_DELIMITER, Format::UriEscaped),
            UriPartial::Authority => {
                if !p.has(fl::AUTHORITY_FOUND) || p.is_dos_path() {
                    String::new()
                } else {
                    self.parts(NON_PATH, Format::UriEscaped)
                }
            }
            UriPartial::Path => self.parts(NON_PATH | UriComponents::PATH, Format::UriEscaped),
            UriPartial::Query => self.parts(NON_PATH | UriComponents::PATH_AND_QUERY, Format::UriEscaped),
        })
    }

    /// `IsWellFormedOriginalString()`: whether the original string was
    /// already properly escaped and canonical enough to be used as is.
    pub fn is_well_formed_original_string(&self) -> bool {
        self.0.p.is_well_formed_original_string()
    }

    /// `Uri.IsWellFormedUriString(uriString, uriKind)`
    pub fn is_well_formed_uri_string(uri_string: &str, kind: UriKind) -> bool {
        Self::try_create(uri_string, kind).is_some_and(|u| u.is_well_formed_original_string())
    }

    /// `IsBaseOf(uri)`: whether `uri` (resolved against this URI when
    /// relative) is under this URI's path.
    pub fn is_base_of(&self, uri: &Uri) -> bool {
        resolve::is_base_of(self, uri)
    }

    /// `MakeRelativeUri(uri)`: the relative URI that leads from this URI to
    /// `uri`, or `uri` itself when the scheme, host or port differ.
    ///
    /// Fails with `InvalidOperationException` when either URI is relative.
    pub fn make_relative_uri(&self, uri: &Uri) -> Result<Uri> {
        resolve::make_relative_uri(self, uri)
    }

    /// `Uri.Compare(uri1, uri2, partsToCompare, compareFormat,
    /// comparisonType)` with an ordinal comparison (`ignore_case` selects
    /// `OrdinalIgnoreCase`).
    ///
    /// A missing URI sorts first and a relative URI sorts before an
    /// absolute one; two relative URIs compare their original strings.
    pub fn compare(
        uri1: Option<&Uri>,
        uri2: Option<&Uri>,
        parts_to_compare: UriComponents,
        compare_format: UriFormat,
        ignore_case: bool,
    ) -> Ordering {
        let (a, b) = match (uri1, uri2) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => (a, b),
        };
        match (a.is_absolute_uri(), b.is_absolute_uri()) {
            (true, true) => {
                let format = compare_format.internal();
                ordinal_compare(&a.parts(parts_to_compare, format), &b.parts(parts_to_compare, format), ignore_case)
            }
            (false, false) => ordinal_compare(a.original_string(), b.original_string(), ignore_case),
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
        }
    }

    /// `Uri.CheckHostName(name)`: what kind of host `name` would be.
    pub fn check_host_name(name: &str) -> UriHostNameType {
        if name.is_empty() {
            return UriHostNameType::Unknown;
        }
        let chars: Vec<char> = escape::to_chars(name);
        let len = chars.len();
        if name.starts_with('[') && name.ends_with(']') && host::ipv6::is_valid(&chars) == Some(len) {
            return UriHostNameType::IPv6;
        }
        if host::ipv4::is_valid(&chars, false, false, false) == Some(len) {
            return UriHostNameType::IPv4;
        }
        if host::dns::is_valid(&chars, false, false) == Some(len)
            || host::dns::is_valid(&chars, true, false) == Some(len)
        {
            return UriHostNameType::Dns;
        }
        let mut bracketed = Vec::with_capacity(len + 2);
        bracketed.push('[');
        bracketed.extend_from_slice(&chars);
        bracketed.push(']');
        if host::ipv6::is_valid(&bracketed) == Some(len + 2) {
            return UriHostNameType::IPv6;
        }
        UriHostNameType::Unknown
    }

    /// `Uri.CheckSchemeName(schemeName)`: a letter followed by letters,
    /// digits, `+`, `-` or `.`.
    pub fn check_scheme_name(scheme_name: &str) -> bool {
        let mut chars = scheme_name.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    }

    /// `Uri.EscapeDataString(stringToEscape)`: percent-encodes (as UTF-8)
    /// everything but the RFC 3986 unreserved characters.
    pub fn escape_data_string(string_to_escape: &str) -> String {
        let mut out = String::with_capacity(string_to_escape.len());
        for &b in string_to_escape.as_bytes() {
            if escape::is_unreserved(char::from(b)) {
                out.push(char::from(b));
            } else {
                escape::percent_encode_byte(b, &mut out);
            }
        }
        out
    }

    /// `Uri.UnescapeDataString(stringToUnescape)`: decodes every valid
    /// `%XX` escape (multi-byte UTF-8 sequences as a whole; invalid ones
    /// are kept as is).
    pub fn unescape_data_string(string_to_unescape: &str) -> String {
        if !string_to_unescape.contains('%') {
            return string_to_unescape.to_owned();
        }
        let chars: Vec<char> = escape::to_chars(string_to_unescape);
        let mut out = String::with_capacity(string_to_unescape.len());
        escape::unescape(&chars, &mut out);
        out
    }

    /// `Uri.HexEscape(character)`: `%XX` for a character up to U+00FF.
    ///
    /// Fails with `ArgumentOutOfRangeException` above U+00FF.
    pub fn hex_escape(character: char) -> Result<String> {
        let b = u8::try_from(u32::from(character)).map_err(|_| {
            Exception::argument_out_of_range(
                "character",
                format!("character ('{character}') must be less than or equal to 'ÿ'."),
            )
        })?;
        let mut s = String::with_capacity(3);
        escape::percent_encode_byte(b, &mut s);
        Ok(s)
    }

    /// `Uri.HexUnescape(pattern, ref index)`: decodes the `%XX` at `index`
    /// (a char index) and advances past it, or returns the character at
    /// `index` and advances by one.
    ///
    /// Fails with `ArgumentOutOfRangeException` when `index` is past the
    /// end.
    pub fn hex_unescape(pattern: &str, index: &mut usize) -> Result<char> {
        let mut chars = pattern.chars().skip(*index);
        let Some(first) = chars.next() else {
            return Err(Exception::argument_out_of_range(
                "index",
                format!("index ('{}') must be less than '{}'.", *index, pattern.chars().count()),
            ));
        };
        if first == '%' {
            if let (Some(a), Some(b)) = (chars.next(), chars.next()) {
                if let Some(c) = escape::decode_hex(a, b) {
                    *index += 3;
                    return Ok(c);
                }
            }
        }
        *index += 1;
        Ok(first)
    }

    /// `Uri.IsHexEncoding(pattern, index)`: whether a `%XX` escape starts
    /// at char index `index`.
    pub fn is_hex_encoding(pattern: &str, index: usize) -> bool {
        let mut chars = pattern.chars().skip(index);
        chars.next() == Some('%')
            && chars.next().is_some_and(|c| c.is_ascii_hexdigit())
            && chars.next().is_some_and(|c| c.is_ascii_hexdigit())
    }

    /// `Uri.IsHexDigit(character)`
    pub fn is_hex_digit(character: char) -> bool {
        character.is_ascii_hexdigit()
    }

    /// `Uri.FromHex(digit)`: the value of a hexadecimal digit.
    ///
    /// Fails with `ArgumentException` for any other character.
    pub fn from_hex(digit: char) -> Result<i32> {
        digit
            .to_digit(16)
            .map(|d| d as i32)
            .ok_or_else(|| Exception::argument("digit", "Value does not fall within the expected range."))
    }

    fn remote_url(&self) -> &str {
        self.0.remote_url.get_or_init(|| {
            let p = &self.0.p;
            let mut components = UriComponents::HTTP_REQUEST_URL;
            if p.syntax().in_fact(syntax::flags::MAIL_TO_LIKE_URI) {
                components |= UriComponents::USER_INFO;
            }
            p.components(components, Format::SafeUnescaped)
        })
    }

    fn is_mail_to_like(&self) -> bool {
        self.0.p.syntax().in_fact(syntax::flags::MAIL_TO_LIKE_URI)
    }

    /// `Equals(Uri)`.
    fn equals(&self, other: &Uri) -> bool {
        if Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        let (a, b) = (&self.0.p, &other.0.p);
        if a.has(fl::DISABLE_PATH_AND_QUERY_CANONICALIZATION) != b.has(fl::DISABLE_PATH_AND_QUERY_CANONICALIZATION) {
            return false;
        }
        if self.is_absolute_uri() != other.is_absolute_uri() {
            return false;
        }
        if !self.is_absolute_uri() {
            return a.original == b.original;
        }
        // .NET looks only at `this`; checking both keeps `==` symmetric.
        let ignore_case = a.is_unc_or_dos_path() || b.is_unc_or_dos_path();
        if eq_maybe_ignore_case(&a.string, &b.string, ignore_case) {
            return true;
        }
        if a.host != b.host || self.port().ok() != other.port().ok() {
            return false;
        }
        if self.is_mail_to_like() && !other.is_mail_to_like() {
            return false;
        }
        let (x, y) = (self.remote_url(), other.remote_url());
        if ignore_case { str_eq_ignore_case(x, y) } else { x == y }
    }
}

fn base_not_absolute() -> Exception {
    Exception::argument_out_of_range("baseUri", "Specified argument was out of the range of valid values.")
}

/// Ordinal comparison over UTF-16 code units, like `string.CompareOrdinal`
/// (`OrdinalIgnoreCase` upper-cases each unit first).
fn ordinal_compare(a: &str, b: &str, ignore_case: bool) -> Ordering {
    if !ignore_case {
        return a.encode_utf16().cmp(b.encode_utf16());
    }
    let x: String = a.chars().map(simple_upper).collect();
    let y: String = b.chars().map(simple_upper).collect();
    x.encode_utf16().cmp(y.encode_utf16())
}

pub(crate) fn simple_upper(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// `OrdinalIgnoreCase` equality.
pub(crate) fn str_eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars().map(simple_upper).eq(b.chars().map(simple_upper))
}

fn eq_maybe_ignore_case(a: &[char], b: &[char], ignore_case: bool) -> bool {
    if ignore_case {
        a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| x == y || simple_upper(x) == simple_upper(y))
    } else {
        a == b
    }
}

impl PartialEq for Uri {
    fn eq(&self, other: &Self) -> bool {
        self.equals(other)
    }
}

impl Eq for Uri {}

/// `Equals(object)` with a string: the string is parsed as a relative or
/// absolute URI and compared.
impl PartialEq<str> for Uri {
    fn eq(&self, other: &str) -> bool {
        if self.0.p.has(fl::DISABLE_PATH_AND_QUERY_CANONICALIZATION) {
            return false;
        }
        Uri::try_create(other, UriKind::RelativeOrAbsolute).is_some_and(|u| self.equals(&u))
    }
}

impl PartialEq<&str> for Uri {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}

impl Hash for Uri {
    /// `GetHashCode()`: consistent with equality (the user info and
    /// fragment are not hashed; file URIs hash without regard to case).
    fn hash<H: Hasher>(&self, state: &mut H) {
        if !self.is_absolute_uri() {
            self.0.p.original.hash(state);
            return;
        }
        let url = self.remote_url();
        if self.0.p.syntax().is_file_scheme() {
            for c in url.chars() {
                simple_upper(c).hash(state);
            }
            state.write_u8(0xFF);
        } else {
            url.hash(state);
        }
    }
}

impl fmt::Display for Uri {
    /// `ToString()`: the canonical URI with escapes decoded where that is
    /// safe (a relative URI shows its string as given).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = &self.0.p;
        if p.syntax.is_none() {
            let s: String = p.string.iter().collect();
            return f.write_str(&s);
        }
        f.write_str(self.0.display.get_or_init(|| p.components(UriComponents::ABSOLUTE_URI, Format::V1ToString)))
    }
}

impl fmt::Debug for Uri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Uri({:?})", self.to_string())
    }
}

impl IFormattable for Uri {
    /// `IFormattable.ToString(format, provider)`: the format and provider
    /// are ignored, like .NET.
    fn format_to(
        &self,
        destination: &mut String,
        _format: &str,
        _provider: Option<&dyn IFormatProvider>,
    ) -> Result<()> {
        use fmt::Write;
        let _ = write!(destination, "{self}");
        Ok(())
    }
}

impl FromStr for Uri {
    type Err = Exception;

    /// Parses an absolute URI, like [`Uri::new`].
    fn from_str(s: &str) -> Result<Self> {
        Uri::new(s)
    }
}

impl TryFrom<&str> for Uri {
    type Error = Exception;

    fn try_from(s: &str) -> Result<Self> {
        Uri::new(s)
    }
}

impl TryFrom<String> for Uri {
    type Error = Exception;

    fn try_from(s: String) -> Result<Self> {
        Uri::new(&s)
    }
}

#[cfg(test)]
mod tests;
