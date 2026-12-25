//! `ICorsService`, `CorsService` and `CorsResult`

use crate::CorsPolicy;
use rustnet_aspnetcore_http::{HeaderDictionary, HttpContext, HttpResponse, Method};
use rustnet_extensions_logging_abstractions::{ILogger, log_debug, log_information};
use rustnet_system::{Result, TimeSpan};
use std::fmt;
use std::sync::Arc;

/// `CorsConstants`: the names of the headers.
#[derive(Debug, Clone, Copy)]
pub struct CorsConstants;

#[allow(missing_docs)]
impl CorsConstants {
    pub const ORIGIN: &'static str = "Origin";
    pub const ACCESS_CONTROL_REQUEST_METHOD: &'static str = "Access-Control-Request-Method";
    pub const ACCESS_CONTROL_REQUEST_HEADERS: &'static str = "Access-Control-Request-Headers";
    pub const ACCESS_CONTROL_ALLOW_ORIGIN: &'static str = "Access-Control-Allow-Origin";
    pub const ACCESS_CONTROL_ALLOW_HEADERS: &'static str = "Access-Control-Allow-Headers";
    pub const ACCESS_CONTROL_EXPOSE_HEADERS: &'static str = "Access-Control-Expose-Headers";
    pub const ACCESS_CONTROL_ALLOW_METHODS: &'static str = "Access-Control-Allow-Methods";
    pub const ACCESS_CONTROL_ALLOW_CREDENTIALS: &'static str = "Access-Control-Allow-Credentials";
    pub const ACCESS_CONTROL_MAX_AGE: &'static str = "Access-Control-Max-Age";
}

/// `CorsResult`: what a policy says about a request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CorsResult {
    /// `IsPreflightRequest`: whether the browser asks if it may send a
    /// request, rather than sending it.
    pub is_preflight_request: bool,
    /// `IsOriginAllowed`. If not, the response gets no CORS headers.
    pub is_origin_allowed: bool,
    /// `AllowedOrigin`
    pub allowed_origin: Option<String>,
    /// `AllowedMethods`, for a preflight request.
    pub allowed_methods: Vec<String>,
    /// `AllowedHeaders`, for a preflight request.
    pub allowed_headers: Vec<String>,
    /// `AllowedExposedHeaders`, for other requests.
    pub allowed_exposed_headers: Vec<String>,
    /// `SupportsCredentials`
    pub supports_credentials: bool,
    /// `PreflightMaxAge`
    pub preflight_max_age: Option<TimeSpan>,
    /// `VaryByOrigin`: whether another origin could get another response, as
    /// caches must know. Also set when the origin isn't allowed.
    pub vary_by_origin: bool,
}

/// `ICorsService`: compares requests with policies and writes the headers.
pub trait ICorsService: Send + Sync {
    /// `EvaluatePolicy(context, policy)`
    fn evaluate_policy(&self, context: &HttpContext, policy: &CorsPolicy) -> CorsResult;

    /// `ApplyResult(result, response)`: sets the response's CORS headers.
    fn apply_result(&self, result: &CorsResult, response: &HttpResponse) -> Result<()>;
}

/// `CorsService`: the default [`ICorsService`].
pub struct CorsService {
    logger: Arc<dyn ILogger>,
}

impl CorsService {
    /// `new CorsService(logger)`
    pub fn new(logger: Arc<dyn ILogger>) -> Self {
        Self { logger }
    }

    fn is_origin_allowed(&self, policy: &CorsPolicy, origin: Option<&str>) -> bool {
        let Some(origin) = origin else {
            log_debug!(self.logger, event_id = 3, "The request does not have an origin header.");
            return false;
        };
        log_debug!(self.logger, event_id = 2, "The request has an origin header: '{origin}'.", origin);
        // Not an origin, and couldn't be sent back.
        let allowed = policy.allow_any_origin() || (origin.is_ascii() && policy.is_origin_allowed(origin));
        if allowed {
            log_information!(self.logger, event_id = 4, "CORS policy execution successful.");
        } else {
            log_information!(self.logger, event_id = 5, "CORS policy execution failed.");
            log_information!(
                self.logger,
                event_id = 6,
                "Request origin {origin} does not have permission to access the resource.",
                origin
            );
        }
        allowed
    }
}

/// Whether the method and headers are those of a preflight request that has
/// an `Origin`.
pub(crate) fn is_preflight(context: &HttpContext) -> bool {
    let request = context.request();
    request.method() == Method::OPTIONS && request.headers().contains_key(CorsConstants::ACCESS_CONTROL_REQUEST_METHOD)
}

impl ICorsService for CorsService {
    fn evaluate_policy(&self, context: &HttpContext, policy: &CorsPolicy) -> CorsResult {
        let headers = context.request().headers();
        let origin = headers.get(CorsConstants::ORIGIN).filter(|origin| !origin.is_empty());
        let mut result = CorsResult {
            is_preflight_request: is_preflight(context),
            is_origin_allowed: self.is_origin_allowed(policy, origin.as_deref()),
            vary_by_origin: policy.varies_by_origin(),
            ..Default::default()
        };
        if !result.is_preflight_request && context.request().method() == Method::OPTIONS {
            log_debug!(
                self.logger,
                event_id = 12,
                "This request uses the HTTP OPTIONS method but does not have an Access-Control-Request-Method header. \
                 This request will not be treated as a CORS preflight request."
            );
        }
        if !result.is_origin_allowed {
            return result;
        }

        result.allowed_origin = if policy.allow_any_origin() { Some("*".to_owned()) } else { origin };
        result.supports_credentials = policy.supports_credentials();
        if result.is_preflight_request {
            result.preflight_max_age = policy.preflight_max_age();
            result.allowed_methods = if policy.allow_any_method() {
                let method = headers.get(CorsConstants::ACCESS_CONTROL_REQUEST_METHOD);
                method.filter(|method| !method.is_empty() && method.is_ascii()).into_iter().collect()
            } else {
                policy.methods().to_vec()
            };
            result.allowed_headers =
                if policy.allow_any_header() { requested_headers(&headers) } else { policy.headers().to_vec() };
        } else {
            result.allowed_exposed_headers = policy.exposed_headers().to_vec();
        }
        result
    }

    fn apply_result(&self, result: &CorsResult, response: &HttpResponse) -> Result<()> {
        let headers = response.headers();
        if result.vary_by_origin {
            headers.append("Vary", CorsConstants::ORIGIN)?;
        }
        if !result.is_origin_allowed {
            return Ok(());
        }
        let set_list = |name: &str, values: &[String]| {
            if values.is_empty() { Ok(()) } else { headers.set(name, &join(values)) }
        };
        if let Some(origin) = &result.allowed_origin {
            headers.set(CorsConstants::ACCESS_CONTROL_ALLOW_ORIGIN, origin)?;
        }
        if result.supports_credentials {
            headers.set(CorsConstants::ACCESS_CONTROL_ALLOW_CREDENTIALS, "true")?;
        }
        if result.is_preflight_request {
            log_debug!(self.logger, event_id = 1, "The request is a preflight request.");
            set_list(CorsConstants::ACCESS_CONTROL_ALLOW_HEADERS, &result.allowed_headers)?;
            set_list(CorsConstants::ACCESS_CONTROL_ALLOW_METHODS, &result.allowed_methods)?;
            if let Some(max_age) = result.preflight_max_age {
                headers.set(CorsConstants::ACCESS_CONTROL_MAX_AGE, &max_age.total_seconds().to_string())?;
            }
        } else {
            set_list(CorsConstants::ACCESS_CONTROL_EXPOSE_HEADERS, &result.allowed_exposed_headers)?;
        }
        Ok(())
    }
}

impl fmt::Debug for CorsService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CorsService")
    }
}

/// `GetCommaSeparatedValues("Access-Control-Request-Headers")`, without
/// those that couldn't be sent back.
fn requested_headers(headers: &HeaderDictionary) -> Vec<String> {
    let mut values = Vec::new();
    for line in headers.get_values(CorsConstants::ACCESS_CONTROL_REQUEST_HEADERS) {
        let mut quoted = false;
        let parts = line.split(|c| {
            quoted ^= c == '"';
            c == ',' && !quoted
        });
        values.extend(
            parts.map(|part| unquote(part.trim())).filter(|v| !v.is_empty() && v.is_ascii()).map(str::to_owned),
        );
    }
    values
}

fn unquote(value: &str) -> &str {
    value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(value)
}

/// `SetCommaSeparatedValues`: quotes the values with a comma.
fn join(values: &[String]) -> String {
    let mut text = String::new();
    for value in values {
        if !text.is_empty() {
            text.push(',');
        }
        if value.contains(',') {
            text.extend(["\"", value, "\""]);
        } else {
            text.push_str(value);
        }
    }
    text
}
