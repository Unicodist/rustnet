//! `System.Net.Http.HttpMethod`.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

use rustnet_system::{Exception, Result};

/// `HttpMethod`: the request method, `GET`, `POST` or any other token.
///
/// Like .NET, methods compare case-insensitively, and [`HttpMethod::parse`]
/// maps the standard methods to their canonical upper-case form.
///
/// ```
/// use rustnet_net_http::HttpMethod;
///
/// assert_eq!(HttpMethod::GET.method(), "GET");
/// assert_eq!(HttpMethod::parse("post")?, HttpMethod::POST);
/// let custom = HttpMethod::new("PURGE")?;
/// assert_eq!(custom.to_string(), "PURGE");
/// assert!(HttpMethod::new("BAD METHOD").is_err());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone)]
pub struct HttpMethod(http::Method);

impl HttpMethod {
    /// `HttpMethod.Get`
    pub const GET: HttpMethod = HttpMethod(http::Method::GET);
    /// `HttpMethod.Put`
    pub const PUT: HttpMethod = HttpMethod(http::Method::PUT);
    /// `HttpMethod.Post`
    pub const POST: HttpMethod = HttpMethod(http::Method::POST);
    /// `HttpMethod.Delete`
    pub const DELETE: HttpMethod = HttpMethod(http::Method::DELETE);
    /// `HttpMethod.Head`
    pub const HEAD: HttpMethod = HttpMethod(http::Method::HEAD);
    /// `HttpMethod.Options`
    pub const OPTIONS: HttpMethod = HttpMethod(http::Method::OPTIONS);
    /// `HttpMethod.Trace`
    pub const TRACE: HttpMethod = HttpMethod(http::Method::TRACE);
    /// `HttpMethod.Patch`
    pub const PATCH: HttpMethod = HttpMethod(http::Method::PATCH);
    /// `HttpMethod.Connect`
    pub const CONNECT: HttpMethod = HttpMethod(http::Method::CONNECT);

    /// `new HttpMethod(method)`: any token, kept as written. Fails with
    /// `ArgumentException` if `method` is empty or not a token.
    pub fn new(method: &str) -> Result<HttpMethod> {
        if method.is_empty() {
            return Err(Exception::argument("method", "The value cannot be an empty string."));
        }
        if !crate::headers::rules::is_token(method) {
            return Err(Exception::format("The format of the HTTP method is invalid.").with_param_name("method"));
        }
        http::Method::from_bytes(method.as_bytes())
            .map(HttpMethod)
            .map_err(|_| Exception::format("The format of the HTTP method is invalid."))
    }

    /// `HttpMethod.Parse(method)`: the standard methods in any case map to
    /// the shared instances (`"get"` is [`HttpMethod::GET`]); anything else
    /// is [`HttpMethod::new`].
    pub fn parse(method: &str) -> Result<HttpMethod> {
        for known in [
            Self::GET,
            Self::POST,
            Self::PUT,
            Self::DELETE,
            Self::HEAD,
            Self::PATCH,
            Self::OPTIONS,
            Self::TRACE,
            Self::CONNECT,
        ] {
            if known.0.as_str().eq_ignore_ascii_case(method) {
                return Ok(known);
            }
        }
        Self::new(method)
    }

    /// `Method`
    pub fn method(&self) -> &str {
        self.0.as_str()
    }

    /// The `http` crate's method, for interop.
    pub fn as_http(&self) -> &http::Method {
        &self.0
    }
}

impl PartialEq for HttpMethod {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str().eq_ignore_ascii_case(other.0.as_str())
    }
}

impl Eq for HttpMethod {}

impl Hash for HttpMethod {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for b in self.0.as_str().bytes() {
            state.write_u8(b.to_ascii_uppercase());
        }
    }
}

impl Default for HttpMethod {
    fn default() -> Self {
        Self::GET
    }
}

impl fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

impl fmt::Debug for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.0.as_str(), f)
    }
}

impl FromStr for HttpMethod {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl From<http::Method> for HttpMethod {
    fn from(m: http::Method) -> Self {
        HttpMethod(m)
    }
}

impl From<HttpMethod> for http::Method {
    fn from(m: HttpMethod) -> Self {
        m.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equality_is_case_insensitive() {
        let lower = HttpMethod::new("get").unwrap();
        assert_eq!(lower, HttpMethod::GET);
        assert_eq!(lower.method(), "get");
        let hash = |m: &HttpMethod| {
            use std::collections::hash_map::DefaultHasher;
            let mut h = DefaultHasher::new();
            m.hash(&mut h);
            h.finish()
        };
        assert_eq!(hash(&lower), hash(&HttpMethod::GET));
        assert!(HttpMethod::new("").unwrap_err().is(&rustnet_system::ExceptionKind::ArgumentException));
    }
}
