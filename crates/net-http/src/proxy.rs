//! `System.Net`: `IWebProxy`, `WebProxy`, `NetworkCredential`, and the
//! environment proxy `HttpClient.DefaultProxy` reads.

use std::fmt;
use std::sync::{Arc, OnceLock};

use hyper_util::client::proxy::matcher::Matcher;
use parking_lot::RwLock;
use rustnet_system::{Convert, Exception, Result};
use rustnet_uri::{Uri, UriHostNameType};

use crate::util::{split_zone, without_user_info};

/// `NetworkCredential`: a user name and password (and optional domain).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct NetworkCredential {
    user_name: String,
    password: String,
    domain: String,
}

impl NetworkCredential {
    /// `new NetworkCredential(userName, password)`
    pub fn new(user_name: impl Into<String>, password: impl Into<String>) -> Self {
        NetworkCredential { user_name: user_name.into(), password: password.into(), domain: String::new() }
    }

    /// `new NetworkCredential(userName, password, domain)`
    pub fn with_domain(user_name: impl Into<String>, password: impl Into<String>, domain: impl Into<String>) -> Self {
        NetworkCredential { user_name: user_name.into(), password: password.into(), domain: domain.into() }
    }

    /// `UserName`
    pub fn user_name(&self) -> &str {
        &self.user_name
    }

    /// `Password`
    pub fn password(&self) -> &str {
        &self.password
    }

    /// `Domain`
    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// The `Basic` credentials for a `Proxy-Authorization` header.
    pub(crate) fn basic(&self) -> String {
        let user = if self.domain.is_empty() {
            self.user_name.clone()
        } else {
            format!("{}\\{}", self.domain, self.user_name)
        };
        format!("Basic {}", Convert::to_base64_string(format!("{user}:{}", self.password).as_bytes()))
    }
}

impl fmt::Debug for NetworkCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print the password.
        f.debug_struct("NetworkCredential").field("user_name", &self.user_name).field("domain", &self.domain).finish()
    }
}

/// `IWebProxy`: decides which proxy, if any, a request goes through.
///
/// Only `http://` proxies are supported (plain requests are forwarded,
/// `https://` ones tunneled with `CONNECT`); the credentials are sent as
/// `Basic` `Proxy-Authorization`.
pub trait IWebProxy: Send + Sync + 'static {
    /// `GetProxy(destination)`: the proxy to use, or `None` to connect directly.
    fn get_proxy(&self, destination: &Uri) -> Option<Uri>;

    /// `IsBypassed(host)`
    fn is_bypassed(&self, host: &Uri) -> bool {
        self.get_proxy(host).is_none()
    }

    /// `Credentials`
    fn credentials(&self) -> Option<NetworkCredential> {
        None
    }

    /// The credentials for the proxy used for `destination`; by default
    /// [`credentials`](Self::credentials). The environment proxy takes them
    /// from the proxy URL instead.
    fn credentials_for(&self, destination: &Uri) -> Option<NetworkCredential> {
        let _ = destination;
        self.credentials()
    }
}

/// `WebProxy`: one proxy address, with a bypass list.
///
/// Bypass entries are host names, optionally with a leading `*.` wildcard
/// (`*.internal.example.com`) or a port; .NET treats them as regular
/// expressions, which this does not.
///
/// ```
/// use rustnet_net_http::{IWebProxy, WebProxy};
/// use rustnet_uri::Uri;
///
/// let mut proxy = WebProxy::new(Uri::new("http://proxy.local:3128")?);
/// proxy.bypass_list.push("*.corp.example".into());
/// proxy.bypass_proxy_on_local = true;
/// assert!(proxy.is_bypassed(&Uri::new("https://git.corp.example/")?));
/// assert!(proxy.is_bypassed(&Uri::new("http://localhost:8080/")?));
/// assert_eq!(proxy.get_proxy(&Uri::new("https://example.com/")?).unwrap().to_string(), "http://proxy.local:3128/");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone, Default)]
pub struct WebProxy {
    /// `Address`
    pub address: Option<Uri>,
    /// `BypassProxyOnLocal`: connect directly to loopback and dot-less hosts.
    pub bypass_proxy_on_local: bool,
    /// `BypassList`
    pub bypass_list: Vec<String>,
    /// `Credentials`
    pub credentials: Option<NetworkCredential>,
}

impl fmt::Debug for WebProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The address may hold a password.
        f.debug_struct("WebProxy")
            .field("address", &self.address.as_ref().map(without_user_info))
            .field("bypass_proxy_on_local", &self.bypass_proxy_on_local)
            .field("bypass_list", &self.bypass_list)
            .field("credentials", &self.credentials)
            .finish()
    }
}

impl WebProxy {
    /// `new WebProxy(address)`
    pub fn new(address: Uri) -> Self {
        WebProxy { address: Some(address), ..Default::default() }
    }

    /// `new WebProxy(host, port)`
    pub fn with_host_port(host: &str, port: u16) -> Result<Self> {
        let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_owned() };
        Ok(Self::new(Uri::new(&format!("http://{host}:{port}"))?))
    }

    fn bypass_matches(&self, destination: &Uri) -> bool {
        let Ok(host) = destination.host() else { return true };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if self.bypass_proxy_on_local {
            // .NET's IsLocal: loopback, or a dot-less host name (IP
            // addresses other than loopback are not local).
            let is_ip = matches!(destination.host_name_type(), Ok(UriHostNameType::IPv4 | UriHostNameType::IPv6));
            if destination.is_loopback().unwrap_or(false) || (!is_ip && !host.contains('.')) {
                return true;
            }
        }
        let port = destination.port().unwrap_or(-1);
        self.bypass_list.iter().any(|entry| {
            let entry = entry.trim();
            let entry = entry.split_once("://").map_or(entry, |(_, rest)| rest);
            let (pattern, entry_port) = split_host_port(entry);
            if entry_port.is_some_and(|p| p != port) {
                return false;
            }
            match pattern.strip_prefix("*.") {
                Some(suffix) => {
                    let (host, suffix) = (host.as_bytes(), suffix.as_bytes());
                    host.len() > suffix.len()
                        && host[host.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
                        && host[host.len() - suffix.len() - 1] == b'.'
                }
                None if pattern == "*" => true,
                None => host.eq_ignore_ascii_case(pattern),
            }
        })
    }
}

/// Splits a bypass entry into host and optional port: `host`, `host:80`,
/// `[::1]`, `[::1]:80`, or a bare IPv6 address.
fn split_host_port(entry: &str) -> (&str, Option<i32>) {
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    if let Some(rest) = entry.strip_prefix('[') {
        return match rest.split_once(']') {
            Some((host, "")) => (host, None),
            Some((host, port)) => match port.strip_prefix(':') {
                Some(p) if digits(p) => (host, p.parse().ok()),
                _ => (entry, None),
            },
            None => (entry, None),
        };
    }
    match entry.rsplit_once(':') {
        Some((h, p)) if digits(p) && !h.contains(':') => (h, p.parse().ok()),
        _ => (entry, None),
    }
}

impl IWebProxy for WebProxy {
    fn get_proxy(&self, destination: &Uri) -> Option<Uri> {
        if self.bypass_matches(destination) {
            return None;
        }
        self.address.clone()
    }

    fn credentials(&self) -> Option<NetworkCredential> {
        self.credentials.clone()
    }
}

/// The proxy `HttpClient.DefaultProxy` starts as: `HTTP_PROXY`,
/// `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` (upper or lower case), read
/// once, with credentials taken from the proxy URL.
pub struct HttpEnvironmentProxy {
    /// `None` when no variable names a proxy, so requests needn't be matched.
    matcher: Option<Matcher>,
}

impl HttpEnvironmentProxy {
    /// Reads the proxy variables now.
    pub fn from_environment() -> Self {
        let set = ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
            .iter()
            .any(|name| std::env::var_os(name).is_some());
        HttpEnvironmentProxy { matcher: set.then(Matcher::from_env) }
    }

    /// The proxy for `destination`. Only `http://` proxies are used: a
    /// variable naming another kind (such as `socks5://`) is ignored, so
    /// requests connect directly rather than fail.
    fn intercept(&self, destination: &Uri) -> Option<hyper_util::client::proxy::matcher::Intercept> {
        let matcher = self.matcher.as_ref()?;
        let dst: http::Uri = destination.get_left_part(rustnet_uri::UriPartial::Authority).ok()?.parse().ok()?;
        matcher.intercept(&dst).filter(|i| i.uri().scheme_str().is_some_and(|s| s.eq_ignore_ascii_case("http")))
    }
}

impl IWebProxy for HttpEnvironmentProxy {
    fn get_proxy(&self, destination: &Uri) -> Option<Uri> {
        Uri::new(&self.intercept(destination)?.uri().to_string()).ok()
    }

    fn credentials_for(&self, destination: &Uri) -> Option<NetworkCredential> {
        let intercept = self.intercept(destination)?;
        let header = intercept.basic_auth()?.to_str().ok()?;
        let decoded = Convert::from_base64_string(header.strip_prefix("Basic ")?).ok()?;
        let decoded = String::from_utf8(decoded).ok()?;
        let (user, password) = decoded.split_once(':')?;
        Some(NetworkCredential::new(user, password))
    }
}

impl fmt::Debug for HttpEnvironmentProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpEnvironmentProxy").field("matcher", &self.matcher).finish()
    }
}

fn default_proxy_cell() -> &'static RwLock<Arc<dyn IWebProxy>> {
    static CELL: OnceLock<RwLock<Arc<dyn IWebProxy>>> = OnceLock::new();
    CELL.get_or_init(|| RwLock::new(Arc::new(HttpEnvironmentProxy::from_environment())))
}

/// `HttpClient.DefaultProxy`: the proxy handlers use when none is set.
pub fn default_proxy() -> Arc<dyn IWebProxy> {
    default_proxy_cell().read().clone()
}

/// `HttpClient.DefaultProxy = value`: affects handlers that start sending
/// afterwards.
pub fn set_default_proxy(proxy: Arc<dyn IWebProxy>) {
    *default_proxy_cell().write() = proxy;
}

/// The proxy for one request: where to connect and how to authenticate.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ProxyRoute {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) authorization: Option<http::HeaderValue>,
}

pub(crate) fn route(proxy: &dyn IWebProxy, destination: &Uri) -> Result<Option<ProxyRoute>> {
    let Some(address) = proxy.get_proxy(destination) else { return Ok(None) };
    if address == *destination {
        // .NET's convention for "no proxy".
        return Ok(None);
    }
    if !address.scheme()?.eq_ignore_ascii_case("http") {
        return Err(Exception::not_supported(format!(
            "Only the 'http' scheme is allowed for proxies; '{}' is not supported.",
            address.scheme()?
        )));
    }
    let port = u16::try_from(address.port()?).unwrap_or(80);
    let host = match split_zone(address.dns_safe_host()?) {
        (host, Some(zone)) => format!("{host}%{zone}"),
        (host, None) => host.to_owned(),
    };
    let credentials = proxy.credentials_for(destination).or_else(|| {
        let info = address.user_info().ok()?;
        if info.is_empty() {
            return None;
        }
        let (user, password) = info.split_once(':').unwrap_or((&info, ""));
        Some(NetworkCredential::new(Uri::unescape_data_string(user), Uri::unescape_data_string(password)))
    });
    let authorization = credentials.and_then(|c| http::HeaderValue::from_str(&c.basic()).ok());
    Ok(Some(ProxyRoute { host, port, authorization }))
}
