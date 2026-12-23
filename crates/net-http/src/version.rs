//! `System.Net.HttpVersion`, `HttpVersionPolicy` and `HttpCompletionOption`.

use rustnet_system::Version;

/// `System.Net.HttpVersion`: the protocol versions as [`Version`]s.
pub struct HttpVersion;

impl HttpVersion {
    /// `HttpVersion.Unknown` (`0.0`)
    pub const UNKNOWN: Version = Version::from_major_minor(0, 0);
    /// `HttpVersion.Version10`
    pub const VERSION10: Version = Version::from_major_minor(1, 0);
    /// `HttpVersion.Version11`, the default request version.
    pub const VERSION11: Version = Version::from_major_minor(1, 1);
    /// `HttpVersion.Version20`
    pub const VERSION20: Version = Version::from_major_minor(2, 0);
    /// `HttpVersion.Version30`
    pub const VERSION30: Version = Version::from_major_minor(3, 0);
}

/// `HttpVersionPolicy`: how a request's version is chosen when the
/// connection can't use it exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HttpVersionPolicy {
    /// `RequestVersionOrLower` (the default): the requested version or a
    /// lower one.
    #[default]
    RequestVersionOrLower,
    /// `RequestVersionOrHigher`: the requested version or a higher one
    /// negotiated over TLS.
    RequestVersionOrHigher,
    /// `RequestVersionExact`: only the requested version.
    RequestVersionExact,
}

/// `HttpCompletionOption`: when `HttpClient::send_async` completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HttpCompletionOption {
    /// `ResponseContentRead` (the default): after the whole body has been
    /// read into memory.
    #[default]
    ResponseContentRead,
    /// `ResponseHeadersRead`: as soon as the headers have arrived; the body
    /// is then read as a stream.
    ResponseHeadersRead,
}
