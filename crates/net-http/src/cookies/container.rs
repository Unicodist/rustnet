//! `CookieContainer`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;

use parking_lot::Mutex;
use rustnet_system::{DateTime, Exception, Result};
use rustnet_uri::{Uri, UriKind};

use super::cookie::{cookie_host, format_error, without_root};
use super::parser::CookieParser;
use super::{Cookie, CookieCollection, check_quoted, cookie_exception, invalid_attribute};

/// `CookieContainer`: the cookies a client holds, filed by domain and path.
///
/// A [`SocketsHttpHandler`](crate::SocketsHttpHandler) has one of its own: it
/// stores the cookies of every response (redirects included) and sends the
/// matching ones with each request. Give it yours to read them, preset
/// them, or share them between handlers. The container has its own lock, so
/// it is used through `&self` from any number of tasks.
///
/// ```
/// use rustnet_net_http::{Cookie, CookieContainer, HttpClient, SocketsHttpHandler};
/// use rustnet_uri::Uri;
/// use std::sync::Arc;
///
/// let site = Uri::new("https://example.com/shop/cart")?;
/// let cookies = Arc::new(CookieContainer::new());
/// cookies.add(Cookie::with_domain("lang", "en", "/", "example.com")?)?;
/// cookies.set_cookies(&site, "session=42; Path=/shop; Secure; HttpOnly")?;
/// assert_eq!(cookies.get_cookie_header(&site)?, "session=42; lang=en");
///
/// let mut handler = SocketsHttpHandler::new();
/// handler.set_cookie_container(cookies.clone());
/// let client = HttpClient::with_handler(handler);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// As in .NET, at most [`capacity`](Self::capacity) cookies are kept, and
/// [`per_domain_capacity`](Self::per_domain_capacity) for one domain; the
/// least recently used make room for new ones.
///
/// The cookies it returns are copies. .NET deletes one by setting `Expired`
/// on the object it returned; here, call [`remove`](Self::remove).
pub struct CookieContainer {
    inner: Mutex<Inner>,
}

/// A cookie path, in the order requests list them: longer paths before
/// their prefixes.
#[derive(Debug, Clone)]
struct PathKey(String);

impl Ord for PathKey {
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b) = (check_quoted(&self.0).as_bytes(), check_quoted(&other.0).as_bytes());
        let common = a.len().min(b.len());
        a[..common].cmp(&b[..common]).then(b.len().cmp(&a.len()))
    }
}

impl PartialOrd for PathKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for PathKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for PathKey {}

/// The cookies of one domain and path, oldest first; never empty.
struct Bucket {
    cookies: Vec<Cookie>,
    /// Ticks of `Inner::clock`: when a request last used these cookies (0
    /// for never), then when the bucket was made.
    used: (u64, u64),
}

type Paths = BTreeMap<PathKey, Bucket>;

struct Inner {
    domains: BTreeMap<String, Paths>,
    count: usize,
    clock: u64,
    capacity: usize,
    per_domain_capacity: usize,
    max_cookie_size: usize,
}

/// Removes `excess` cookies, those of the least recently used paths first,
/// and returns how many it removed. .NET's `AgeCookies` picks them the same
/// way but removes more than it has to.
fn evict<'a>(buckets: impl Iterator<Item = &'a mut Bucket>, excess: usize) -> usize {
    if excess == 0 {
        return 0;
    }
    let mut buckets: Vec<_> = buckets.collect();
    buckets.sort_by_key(|b| b.used);
    let mut left = excess;
    for bucket in buckets {
        let n = left.min(bucket.cookies.len());
        bucket.cookies.drain(..n);
        left -= n;
        if left == 0 {
            break;
        }
    }
    excess - left
}

/// Path matching from RFC 6265 section 5.1.4.
fn path_matches(request: &str, cookie: &str) -> bool {
    let cookie = check_quoted(cookie);
    request.strip_prefix(cookie).is_some_and(|rest| rest.is_empty() || cookie.ends_with('/') || rest.starts_with('/'))
}

/// The domains whose cookies `host` can get: itself, then each parent with
/// at least two labels, shortest first.
fn matching_domains(host: &str) -> impl Iterator<Item = &str> {
    let parents = without_root(host)
        .rmatch_indices('.')
        .map(|(dot, _)| dot)
        .skip(1)
        .filter(|&dot| dot > 0)
        .map(move |dot| &host[dot + 1..]);
    std::iter::once(host).chain(parents)
}

impl Inner {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn check_size(&self, cookie: &Cookie) -> Result<()> {
        let size = cookie.value().len();
        if size > self.max_cookie_size {
            // .NET's message has the cookie itself, which may be a credential.
            return Err(cookie_exception(format!(
                "The value size of the cookie is '{size}'. This exceeds the configured maximum size, which is '{}'.",
                self.max_cookie_size
            )));
        }
        Ok(())
    }

    /// Adds a verified cookie, replacing the same one. An expired cookie
    /// only removes it.
    fn add(&mut self, cookie: Cookie) -> Result<()> {
        self.check_size(&cookie)?;
        if cookie.expired() {
            self.remove(&cookie);
            return Ok(());
        }
        let mut domain_count = 0;
        if let Some(paths) = self.domains.get_mut(cookie.domain_key()) {
            if let Some(existing) = paths
                .get_mut(&PathKey(cookie.path().to_owned()))
                .and_then(|bucket| bucket.cookies.iter_mut().find(|c| c.is_same(&cookie)))
            {
                // RFC 2965: an older kind of cookie doesn't replace a newer one.
                if existing.variant() <= cookie.variant() {
                    *existing = cookie;
                }
                return Ok(());
            }
            domain_count = paths.values().map(|b| b.cookies.len()).sum();
        }
        if domain_count >= self.per_domain_capacity {
            self.shrink_domain(cookie.domain_key(), self.per_domain_capacity - 1);
        } else if self.count >= self.capacity {
            self.shrink(self.capacity - 1);
        }
        let now = self.tick();
        self.domains
            .entry(cookie.domain_key().to_owned())
            .or_default()
            .entry(PathKey(cookie.path().to_owned()))
            .or_insert_with(|| Bucket { cookies: Vec::with_capacity(1), used: (0, now) })
            .cookies
            .push(cookie);
        self.count += 1;
        Ok(())
    }

    fn remove(&mut self, cookie: &Cookie) -> bool {
        let Some(paths) = self.domains.get_mut(cookie.domain_key()) else { return false };
        let key = PathKey(cookie.path().to_owned());
        let Some(bucket) = paths.get_mut(&key) else { return false };
        let Some(index) = bucket.cookies.iter().position(|c| c.is_same(cookie)) else { return false };
        bucket.cookies.remove(index);
        self.count -= 1;
        if bucket.cookies.is_empty() {
            paths.remove(&key);
            if paths.is_empty() {
                self.domains.remove(cookie.domain_key());
            }
        }
        true
    }

    /// Drops the expired cookies of `domain`, or of every domain.
    fn drop_expired(&mut self, domain: Option<&str>) {
        let now = DateTime::utc_now();
        for (_, paths) in self.domains.iter_mut().filter(|(key, _)| domain.is_none_or(|d| d == *key)) {
            for bucket in paths.values_mut() {
                let before = bucket.cookies.len();
                bucket.cookies.retain(|c| !c.expired_at(now));
                self.count -= before - bucket.cookies.len();
            }
        }
    }

    /// Makes `domain` hold at most `limit` cookies.
    fn shrink_domain(&mut self, domain: &str, limit: usize) {
        self.drop_expired(Some(domain));
        if let Some(paths) = self.domains.get_mut(domain) {
            let count = paths.values().map(|b| b.cookies.len()).sum::<usize>();
            self.count -= evict(paths.values_mut(), count.saturating_sub(limit));
        }
        self.drop_empty();
    }

    /// Makes the container hold at most `limit` cookies.
    fn shrink(&mut self, limit: usize) {
        self.drop_expired(None);
        let excess = self.count.saturating_sub(limit);
        self.count -= evict(self.domains.values_mut().flat_map(BTreeMap::values_mut), excess);
        self.drop_empty();
    }

    fn drop_empty(&mut self) {
        self.domains.retain(|_, paths| {
            paths.retain(|_, b| !b.cookies.is_empty());
            !paths.is_empty()
        });
    }

    /// Calls `visit` with every cookie to send to `uri`, in order, and drops
    /// the expired ones it meets.
    fn visit(&mut self, uri: &Uri, mut visit: impl FnMut(&Cookie)) -> Result<()> {
        let (host, path, port) = (cookie_host(uri)?, uri.absolute_path()?, uri.port()?);
        let secure = matches!(uri.scheme()?, "https" | "wss");
        if self.count == 0 {
            return Ok(());
        }
        let now = DateTime::utc_now();
        let tick = self.tick();
        for domain in matching_domains(host) {
            let Some(paths) = self.domains.get_mut(domain) else { continue };
            let mut expired = 0;
            for (_, bucket) in paths.iter_mut().filter(|(key, _)| path_matches(path, &key.0)) {
                bucket.used.0 = tick;
                bucket.cookies.retain(|cookie| {
                    if cookie.expired_at(now) {
                        expired += 1;
                        return false;
                    }
                    let port_matches = cookie.port_list().is_none_or(|l| l.iter().any(|p| i32::from(*p) == port));
                    let host_matches = !cookie.domain_implicit() || cookie.domain().eq_ignore_ascii_case(host);
                    if port_matches && host_matches && (secure || !cookie.secure()) {
                        visit(cookie);
                    }
                    true
                });
            }
            if expired > 0 {
                self.count -= expired;
                paths.retain(|_, b| !b.cookies.is_empty());
                if paths.is_empty() {
                    self.domains.remove(domain);
                }
            }
        }
        Ok(())
    }
}

fn out_of_range(param: &str, name: &str, max: usize) -> Exception {
    Exception::argument_out_of_range(param, format!("'{name}' has to be greater than '0' and less than '{max}'."))
}

fn not_zero(param: &str, value: usize) -> Result<()> {
    if value == 0 {
        return Err(Exception::argument_out_of_range(
            param,
            format!("{param} ('0') must be a non-negative and non-zero value."),
        ));
    }
    Ok(())
}

impl CookieContainer {
    /// `DefaultCookieLimit`
    pub const DEFAULT_COOKIE_LIMIT: usize = 300;
    /// `DefaultPerDomainCookieLimit`
    pub const DEFAULT_PER_DOMAIN_COOKIE_LIMIT: usize = 20;
    /// `DefaultCookieLengthLimit`, in bytes.
    pub const DEFAULT_COOKIE_LENGTH_LIMIT: usize = 4096;

    /// `new CookieContainer()`
    pub fn new() -> Self {
        CookieContainer {
            inner: Mutex::new(Inner {
                domains: BTreeMap::new(),
                count: 0,
                clock: 0,
                capacity: Self::DEFAULT_COOKIE_LIMIT,
                per_domain_capacity: Self::DEFAULT_PER_DOMAIN_COOKIE_LIMIT,
                max_cookie_size: Self::DEFAULT_COOKIE_LENGTH_LIMIT,
            }),
        }
    }

    /// `new CookieContainer(capacity)`. Fails with
    /// `ArgumentOutOfRangeException` for 0.
    pub fn with_capacity(capacity: usize) -> Result<Self> {
        not_zero("capacity", capacity)?;
        let mut container = Self::new();
        container.inner.get_mut().capacity = capacity;
        Ok(container)
    }

    /// `new CookieContainer(capacity, perDomainCapacity, maxCookieSize)`.
    /// `per_domain_capacity` can't be more than `capacity`, except for
    /// `usize::MAX` (no limit).
    pub fn with_limits(capacity: usize, per_domain_capacity: usize, max_cookie_size: usize) -> Result<Self> {
        let mut container = Self::with_capacity(capacity)?;
        if per_domain_capacity != usize::MAX && (per_domain_capacity == 0 || per_domain_capacity > capacity) {
            return Err(out_of_range("perDomainCapacity", "PerDomainCapacity", capacity));
        }
        not_zero("maxCookieSize", max_cookie_size)?;
        let inner = container.inner.get_mut();
        inner.per_domain_capacity = per_domain_capacity;
        inner.max_cookie_size = max_cookie_size;
        Ok(container)
    }

    /// `Capacity` (300): the most cookies kept.
    pub fn capacity(&self) -> usize {
        self.inner.lock().capacity
    }

    /// `Capacity = value`: lowering it drops cookies. Fails with
    /// `ArgumentOutOfRangeException` for 0 or less than
    /// [`per_domain_capacity`](Self::per_domain_capacity).
    pub fn set_capacity(&self, capacity: usize) -> Result<()> {
        let mut inner = self.inner.lock();
        let per_domain = inner.per_domain_capacity;
        if capacity == 0 || (capacity < per_domain && per_domain != usize::MAX) {
            return Err(out_of_range("value", "Capacity", per_domain));
        }
        inner.capacity = capacity;
        if inner.count > capacity {
            inner.shrink(capacity);
        }
        Ok(())
    }

    /// `PerDomainCapacity` (20): the most cookies kept for one domain.
    pub fn per_domain_capacity(&self) -> usize {
        self.inner.lock().per_domain_capacity
    }

    /// `PerDomainCapacity = value`: lowering it drops cookies. Fails with
    /// `ArgumentOutOfRangeException` for 0 or more than
    /// [`capacity`](Self::capacity), except for `usize::MAX` (no limit).
    pub fn set_per_domain_capacity(&self, per_domain_capacity: usize) -> Result<()> {
        not_zero("value", per_domain_capacity)?;
        let mut inner = self.inner.lock();
        if per_domain_capacity != usize::MAX && per_domain_capacity > inner.capacity {
            return Err(Exception::argument_out_of_range(
                "value",
                format!("value ('{per_domain_capacity}') must be less than or equal to '{}'.", inner.capacity),
            ));
        }
        let shrinks = per_domain_capacity < inner.per_domain_capacity;
        inner.per_domain_capacity = per_domain_capacity;
        if shrinks {
            let domains: Vec<String> = inner.domains.keys().cloned().collect();
            domains.iter().for_each(|d| inner.shrink_domain(d, per_domain_capacity));
        }
        Ok(())
    }

    /// `MaxCookieSize` (4096): the longest value accepted, in bytes.
    pub fn max_cookie_size(&self) -> usize {
        self.inner.lock().max_cookie_size
    }

    /// `MaxCookieSize = value`. Fails with `ArgumentOutOfRangeException`
    /// for 0.
    pub fn set_max_cookie_size(&self, max_cookie_size: usize) -> Result<()> {
        not_zero("value", max_cookie_size)?;
        self.inner.lock().max_cookie_size = max_cookie_size;
        Ok(())
    }

    /// `Count`: how many cookies are held. Expired ones count until a
    /// request comes across them.
    pub fn count(&self) -> usize {
        self.inner.lock().count
    }

    /// `Add(cookie)`: the cookie needs a `Domain`. Replaces the same cookie
    /// (name, domain and path); an expired one removes it. Fails with
    /// `ArgumentException` without a domain, and with `CookieException` if
    /// part of the cookie is invalid.
    pub fn add(&self, mut cookie: Cookie) -> Result<()> {
        if cookie.domain().is_empty() {
            return Err(Exception::argument("cookie", "The parameter 'cookie.Domain' cannot be an empty string."));
        }
        // A URI the cookie could have come from, to check it against.
        let mut uri = String::from(if cookie.secure() { "https://" } else { "http://" });
        if !cookie.domain_implicit() && cookie.domain().starts_with('.') {
            uri.push('0');
        }
        uri.push_str(cookie.domain());
        if let Some(port) = cookie.port_list().and_then(|l| l.first()) {
            uri.push_str(&format!(":{port}"));
        }
        uri.push_str(check_quoted(cookie.path()));
        let uri =
            Uri::try_create(&uri, UriKind::Absolute).ok_or_else(|| invalid_attribute("Domain", cookie.domain()))?;
        // A cookie that came out of a container goes back under its path,
        // which .NET would take for a document and cut its last segment.
        let path = cookie.has_derived_path().then(|| cookie.path().to_owned());
        cookie.verify_and_set_defaults(&uri)?;
        if let Some(path) = path {
            cookie.keep_path(&path);
        }
        self.inner.lock().add(cookie)
    }

    /// `Add(cookies)`: adds each as [`add`](Self::add) does, up to the first
    /// that fails.
    pub fn add_collection(&self, cookies: CookieCollection) -> Result<()> {
        cookies.into_iter().try_for_each(|c| self.add(c))
    }

    /// `Add(uri, cookie)`: as if a response from `uri` had set it, so the
    /// domain and path default to those of `uri`.
    pub fn add_with_uri(&self, uri: &Uri, mut cookie: Cookie) -> Result<()> {
        cookie.verify_and_set_defaults(uri)?;
        self.inner.lock().add(cookie)
    }

    /// `Add(uri, cookies)`
    pub fn add_collection_with_uri(&self, uri: &Uri, cookies: CookieCollection) -> Result<()> {
        cookies.into_iter().try_for_each(|c| self.add_with_uri(uri, c))
    }

    /// `SetCookies(uri, cookieHeader)`: adds the cookies of a `Set-Cookie`
    /// header, separated by commas. If one is invalid none is added, and it
    /// fails with `CookieException`.
    pub fn set_cookies(&self, uri: &Uri, cookie_header: &str) -> Result<()> {
        self.set_parsed(uri, CookieParser::list(cookie_header))
    }

    /// Adds the cookie of one `Set-Cookie` line of a response, for a handler
    /// that keeps cookies itself. Unlike in [`set_cookies`](Self::set_cookies),
    /// commas belong to the value.
    pub fn set_received_cookie(&self, uri: &Uri, line: &str) -> Result<()> {
        self.set_parsed(uri, CookieParser::single(line))
    }

    fn set_parsed(&self, uri: &Uri, parser: CookieParser<'_>) -> Result<()> {
        let parsed = parse_header(uri, parser).map_err(|e| {
            cookie_exception(format!("An error occurred when parsing the Cookie header for Uri '{uri}'.")).with_inner(e)
        })?;
        let mut inner = self.inner.lock();
        parsed.iter().try_for_each(|c| inner.check_size(c))?;
        parsed.into_iter().try_for_each(|c| inner.add(c))
    }

    /// `GetCookies(uri)`: copies of the cookies a request to `uri` sends.
    /// Fails with `InvalidOperationException` for a relative URI.
    pub fn get_cookies(&self, uri: &Uri) -> Result<CookieCollection> {
        let mut cookies = CookieCollection::new();
        self.inner.lock().visit(uri, |c| cookies.push(c.clone()))?;
        Ok(cookies)
    }

    /// `GetAllCookies()`: copies of every cookie, for example to save them.
    pub fn get_all_cookies(&self) -> CookieCollection {
        let mut cookies = CookieCollection::new();
        let inner = self.inner.lock();
        for bucket in inner.domains.values().flat_map(BTreeMap::values) {
            bucket.cookies.iter().for_each(|c| cookies.push(c.clone()));
        }
        cookies
    }

    /// `GetCookieHeader(uri)`: the `Cookie` header of a request to `uri`, or
    /// an empty string if no cookie matches.
    pub fn get_cookie_header(&self, uri: &Uri) -> Result<String> {
        let mut header = String::new();
        self.inner.lock().visit(uri, |cookie| {
            if !header.is_empty() {
                header.push_str("; ");
            }
            cookie.write_to(&mut header).expect("writing to a String");
        })?;
        Ok(header)
    }

    /// Removes a cookie returned by [`get_cookies`](Self::get_cookies) or
    /// [`get_all_cookies`](Self::get_all_cookies) (or any with the same
    /// name, domain and path); whether it was there.
    ///
    /// ```
    /// # use rustnet_net_http::CookieContainer;
    /// # use rustnet_uri::Uri;
    /// let site = Uri::new("https://example.com/")?;
    /// let cookies = CookieContainer::new();
    /// cookies.set_cookies(&site, "session=42")?;
    /// for cookie in cookies.get_cookies(&site)? {
    ///     cookies.remove(&cookie);
    /// }
    /// assert_eq!(cookies.count(), 0);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn remove(&self, cookie: &Cookie) -> bool {
        self.inner.lock().remove(cookie)
    }
}

/// .NET's `CookieCutter`: the cookies of a header, checked against `uri`,
/// the last one winning when one appears twice.
fn parse_header(uri: &Uri, mut parser: CookieParser<'_>) -> Result<Vec<Cookie>> {
    let mut cookies: Vec<Cookie> = Vec::new();
    while let Some(mut cookie) = parser.next_cookie() {
        if cookie.name().is_empty() {
            return Err(format_error());
        }
        cookie.verify_and_set_defaults(uri)?;
        match cookies.iter_mut().find(|c| c.is_same(&cookie)) {
            None => cookies.push(cookie),
            Some(same) if same.variant() <= cookie.variant() => *same = cookie,
            Some(_) => {}
        }
    }
    Ok(cookies)
}

impl Default for CookieContainer {
    fn default() -> Self {
        Self::new()
    }
}

/// Leaves out the cookies, which are often credentials.
impl fmt::Debug for CookieContainer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.lock();
        f.debug_struct("CookieContainer")
            .field("count", &inner.count)
            .field("capacity", &inner.capacity)
            .field("per_domain_capacity", &inner.per_domain_capacity)
            .field("max_cookie_size", &inner.max_cookie_size)
            .finish()
    }
}
