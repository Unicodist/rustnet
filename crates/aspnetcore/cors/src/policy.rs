//! `CorsPolicy` and `CorsPolicyBuilder`

use rustnet_system::{Exception, Result, TimeSpan};
use rustnet_uri::{Uri, UriKind};
use std::fmt;
use std::sync::Arc;

const ANY: &str = "*";
const INSECURE_CONFIGURATION: &str = "The CORS protocol does not allow specifying a wildcard (any) origin and \
    credentials at the same time. Configure the CORS policy by listing individual origins if credentials needs to be \
    supported.";

/// `CorsPolicy`: which origins may use a resource, and how. Made with
/// [`CorsPolicyBuilder`].
#[derive(Debug, Clone, Default)]
pub struct CorsPolicy {
    origins: Vec<String>,
    methods: Vec<String>,
    headers: Vec<String>,
    exposed_headers: Vec<String>,
    preflight_max_age: Option<TimeSpan>,
    supports_credentials: bool,
    origin_rule: OriginRule,
}

/// `IsOriginAllowed`: which origins are allowed, unless any is.
#[derive(Clone, Default)]
enum OriginRule {
    /// The listed ones.
    #[default]
    Listed,
    /// Also those below a listed `https://*.example.com`.
    Subdomains(Vec<Domain>),
    Custom(Arc<dyn Fn(&str) -> bool + Send + Sync>),
}

impl fmt::Debug for OriginRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Listed => "Listed",
            Self::Subdomains(_) => "Subdomains",
            Self::Custom(_) => "Custom",
        })
    }
}

/// The domain of `https://*.example.com`.
#[derive(Clone)]
struct Domain {
    scheme: String,
    port: i32,
    /// `.example.com`
    suffix: String,
}

impl Domain {
    /// `None` if `origin` has no wildcard.
    fn parse(origin: &str) -> Option<Result<Self>> {
        let (scheme, domain) = origin.split_once("://*.")?;
        let parse = || {
            let uri = Uri::new(&format!("{scheme}://{domain}"))?;
            Ok(Self { scheme: uri.scheme()?.to_owned(), port: uri.port()?, suffix: format!(".{}", uri.idn_host()?) })
        };
        Some(parse().map_err(|error: Exception| {
            Exception::argument("origins", format!("'{origin}' is not a valid origin.")).with_inner(error)
        }))
    }

    /// `UriHelpers.IsSubdomainOf`
    fn contains(&self, origin: &Uri) -> bool {
        origin.scheme().is_ok_and(|scheme| scheme == self.scheme)
            && origin.port().is_ok_and(|port| port == self.port)
            && origin.idn_host().is_ok_and(|host| host.ends_with(&self.suffix))
    }
}

fn is_any(values: &[String]) -> bool {
    matches!(values, [value] if value == ANY)
}

impl CorsPolicy {
    /// `Origins`
    pub fn origins(&self) -> &[String] {
        &self.origins
    }

    /// `Methods`
    pub fn methods(&self) -> &[String] {
        &self.methods
    }

    /// `Headers`: the request headers a script may set.
    pub fn headers(&self) -> &[String] {
        &self.headers
    }

    /// `ExposedHeaders`: the response headers a script may read.
    pub fn exposed_headers(&self) -> &[String] {
        &self.exposed_headers
    }

    /// `PreflightMaxAge`: how long a browser may remember the answer to a
    /// preflight request.
    pub fn preflight_max_age(&self) -> Option<TimeSpan> {
        self.preflight_max_age
    }

    /// `SupportsCredentials`: whether requests may carry cookies and other
    /// credentials.
    pub fn supports_credentials(&self) -> bool {
        self.supports_credentials
    }

    /// `AllowAnyOrigin`
    pub fn allow_any_origin(&self) -> bool {
        is_any(&self.origins)
    }

    /// `AllowAnyMethod`
    pub fn allow_any_method(&self) -> bool {
        is_any(&self.methods)
    }

    /// `AllowAnyHeader`
    pub fn allow_any_header(&self) -> bool {
        is_any(&self.headers)
    }

    /// `IsOriginAllowed(origin)`: whether the policy names `origin`, when it
    /// doesn't [allow any](Self::allow_any_origin). Case matters: browsers
    /// send origins in lower case.
    pub fn is_origin_allowed(&self, origin: &str) -> bool {
        let is_listed = || self.origins.iter().any(|allowed| allowed == origin);
        match &self.origin_rule {
            OriginRule::Listed => is_listed(),
            OriginRule::Subdomains(domains) => {
                is_listed()
                    || Uri::try_create(origin, UriKind::Absolute)
                        .is_some_and(|origin| domains.iter().any(|domain| domain.contains(&origin)))
            }
            OriginRule::Custom(is_allowed) => is_allowed(origin),
        }
    }

    /// Whether the response depends on which origin asks, as caches must know.
    /// It does even with one allowed origin: others get no headers.
    pub(crate) fn varies_by_origin(&self) -> bool {
        let refuses_all = self.origins.is_empty() && matches!(self.origin_rule, OriginRule::Listed);
        !self.allow_any_origin() && !refuses_all
    }
}

/// `CorsPolicyBuilder`: puts a [`CorsPolicy`] together. A new one allows
/// nothing.
///
/// ```
/// use rustnet_aspnetcore_cors::CorsPolicyBuilder;
/// use rustnet_system::TimeSpan;
///
/// let policy = CorsPolicyBuilder::new()
///     .with_origins(["https://shop.example.com", "https://localhost:5173"])
///     .with_methods(["GET", "PUT", "DELETE"])
///     .with_headers(["Content-Type", "X-Request-Id"])
///     .with_exposed_headers(["X-Total-Count"])
///     .allow_credentials()
///     .set_preflight_max_age(TimeSpan::from_minutes(10.0)?)
///     .build()?;
/// assert!(policy.is_origin_allowed("https://shop.example.com"));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Default)]
pub struct CorsPolicyBuilder {
    policy: CorsPolicy,
    wildcard_subdomains: bool,
    error: Option<Exception>,
}

impl CorsPolicyBuilder {
    /// `new CorsPolicyBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `new CorsPolicyBuilder(policy)`: starts with everything `policy`
    /// allows.
    pub fn from_policy(policy: &CorsPolicy) -> Self {
        let wildcard_subdomains = matches!(policy.origin_rule, OriginRule::Subdomains(_));
        Self { policy: policy.clone(), wildcard_subdomains, error: None }
    }

    /// `WithOrigins(origins)`: adds origins, such as
    /// `https://shop.example.com` or `http://localhost:5173`. They are put
    /// in the form browsers send: lower case, without the default port, and
    /// international names in punycode.
    pub fn with_origins<S: AsRef<str>>(mut self, origins: impl IntoIterator<Item = S>) -> Self {
        self.policy.origins.extend(origins.into_iter().map(|origin| normalize(origin.as_ref())));
        self
    }

    /// `WithMethods(methods)`: adds methods. `GET`, `HEAD` and `POST` are
    /// always allowed by browsers. Case matters.
    pub fn with_methods<S: Into<String>>(mut self, methods: impl IntoIterator<Item = S>) -> Self {
        let methods = self.names("methods", methods);
        self.policy.methods.extend(methods);
        self
    }

    /// `WithHeaders(headers)`: adds request headers that scripts may set.
    pub fn with_headers<S: Into<String>>(mut self, headers: impl IntoIterator<Item = S>) -> Self {
        let headers = self.names("headers", headers);
        self.policy.headers.extend(headers);
        self
    }

    /// `WithExposedHeaders(exposedHeaders)`: adds response headers that
    /// scripts may read, besides the few that browsers always show.
    pub fn with_exposed_headers<S: Into<String>>(mut self, exposed_headers: impl IntoIterator<Item = S>) -> Self {
        let exposed_headers = self.names("exposedHeaders", exposed_headers);
        self.policy.exposed_headers.extend(exposed_headers);
        self
    }

    /// `AllowAnyOrigin()`: every website may use the resource. Not together
    /// with [`allow_credentials`](Self::allow_credentials).
    pub fn allow_any_origin(mut self) -> Self {
        self.policy.origins = vec![ANY.to_owned()];
        self
    }

    /// `AllowAnyMethod()`
    pub fn allow_any_method(mut self) -> Self {
        self.policy.methods = vec![ANY.to_owned()];
        self
    }

    /// `AllowAnyHeader()`: scripts may set any request header.
    pub fn allow_any_header(mut self) -> Self {
        self.policy.headers = vec![ANY.to_owned()];
        self
    }

    /// `AllowCredentials()`: requests may carry cookies, client certificates
    /// and HTTP authentication, so scripts of the allowed origins act as the
    /// user who is signed in.
    pub fn allow_credentials(mut self) -> Self {
        self.policy.supports_credentials = true;
        self
    }

    /// `DisallowCredentials()`: the default.
    pub fn disallow_credentials(mut self) -> Self {
        self.policy.supports_credentials = false;
        self
    }

    /// `SetPreflightMaxAge(preflightMaxAge)`: how long a browser may remember
    /// the answer to a preflight request, instead of 5 seconds.
    pub fn set_preflight_max_age(mut self, preflight_max_age: TimeSpan) -> Self {
        if preflight_max_age < TimeSpan::ZERO {
            self.error.get_or_insert_with(|| {
                Exception::argument_out_of_range(
                    "preflightMaxAge",
                    "PreflightMaxAge must be greater than or equal to 0.",
                )
            });
        }
        self.policy.preflight_max_age = Some(preflight_max_age);
        self
    }

    /// `SetIsOriginAllowed(isOriginAllowed)`: `is_origin_allowed` decides,
    /// instead of the listed origins.
    pub fn set_is_origin_allowed(mut self, is_origin_allowed: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        self.policy.origin_rule = OriginRule::Custom(Arc::new(is_origin_allowed));
        self.wildcard_subdomains = false;
        self
    }

    /// `SetIsOriginAllowedToAllowWildcardSubdomains()`: an origin
    /// `https://*.example.com` allows every subdomain of `example.com`, at
    /// any depth, but not `example.com` itself.
    pub fn set_is_origin_allowed_to_allow_wildcard_subdomains(mut self) -> Self {
        self.wildcard_subdomains = true;
        self
    }

    /// `Build()`: fails for any origin together with credentials, and for
    /// values that can't be right.
    pub fn build(self) -> Result<CorsPolicy> {
        let Self { mut policy, wildcard_subdomains, error } = self;
        if let Some(error) = error {
            return Err(error);
        }
        if policy.allow_any_origin() && policy.supports_credentials {
            return Err(Exception::invalid_operation(INSECURE_CONFIGURATION));
        }
        if wildcard_subdomains {
            let domains = policy.origins.iter().filter_map(|origin| Domain::parse(origin)).collect::<Result<_>>()?;
            policy.origin_rule = OriginRule::Subdomains(domains);
        }
        Ok(policy)
    }

    /// Notes a mistake if one of `names` is no name: it would end up in a
    /// header that browsers can't read.
    fn names<S: Into<String>>(&mut self, parameter: &str, names: impl IntoIterator<Item = S>) -> Vec<String> {
        let names: Vec<String> = names.into_iter().map(Into::into).collect();
        let is_token = |name: &str| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        };
        if let Some(wrong) = names.iter().find(|name| !is_token(name)) {
            self.error.get_or_insert_with(|| {
                Exception::argument(parameter, format!("'{}' is not a valid name.", wrong.escape_debug()))
            });
        }
        names
    }
}

/// `CorsPolicyBuilder.GetNormalizedOrigin`
fn normalize(origin: &str) -> String {
    if !origin.is_ascii() {
        if let Some(normalized) = to_punycode(origin) {
            return normalized;
        }
    }
    let origin = origin.to_lowercase();
    let Some((scheme, authority)) = origin.split_once("://") else { return origin };
    // Copied from an address bar: an origin has no path.
    let authority = match authority.split_once('/') {
        Some((authority, "")) => authority,
        _ => authority,
    };
    let default_port = match scheme {
        "http" => ":80",
        "https" => ":443",
        _ => "",
    };
    format!("{scheme}://{}", authority.strip_suffix(default_port).unwrap_or(authority))
}

fn to_punycode(origin: &str) -> Option<String> {
    // The parser doesn't take a wildcard in a host.
    let (scheme, wildcard, rest) = match origin.split_once("://*.") {
        Some((scheme, rest)) => (scheme, "*.", rest),
        None => origin.split_once("://").map(|(scheme, rest)| (scheme, "", rest))?,
    };
    let uri = Uri::try_create(&format!("{scheme}://{rest}"), UriKind::Absolute)?;
    let scheme = uri.scheme().ok().filter(|scheme| matches!(*scheme, "http" | "https"))?;
    let host = uri.idn_host().ok()?.to_lowercase();
    let port = if uri.is_default_port().ok()? { String::new() } else { format!(":{}", uri.port().ok()?) };
    Some(format!("{scheme}://{wildcard}{host}{port}"))
}
