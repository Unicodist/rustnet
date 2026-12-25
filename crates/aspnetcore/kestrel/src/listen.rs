//! `ListenOptions`: one endpoint.

use crate::https::{CertificateFile, Https, HttpsConnectionAdapterOptions, HttpsDefaults, SslProtocols};
use rustnet_system::Exception;
use rustnet_x509_certificates::X509Certificate2;
use std::fmt;
use std::net::SocketAddr;
use std::ops::{BitOr, BitOrAssign};
use std::path::PathBuf;

/// Where an endpoint listens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EndPoint {
    Address(SocketAddr),
    AnyIp(u16),
    Localhost(u16),
}

/// `HttpProtocols`: the HTTP versions an endpoint speaks.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct HttpProtocols(u8);

impl HttpProtocols {
    /// `None`
    pub const NONE: Self = Self(0);
    /// `Http1`: HTTP/1.0 and HTTP/1.1.
    pub const HTTP1: Self = Self(1);
    /// `Http2`: without TLS, clients must know that the server speaks it
    /// ("prior knowledge"), as gRPC clients do.
    pub const HTTP2: Self = Self(2);
    /// `Http1AndHttp2`: the client chooses during the TLS handshake. Without
    /// TLS there is no such choice and the endpoint speaks HTTP/1.1.
    pub const HTTP1_AND_HTTP2: Self = Self(3);

    /// `HasFlag(flag)`
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }
}

/// `Http1AndHttp2`, as in .NET.
impl Default for HttpProtocols {
    fn default() -> Self {
        Self::HTTP1_AND_HTTP2
    }
}

impl BitOr for HttpProtocols {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for HttpProtocols {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

impl fmt::Debug for HttpProtocols {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::NONE => "None",
            Self::HTTP1 => "Http1",
            Self::HTTP2 => "Http2",
            _ => "Http1AndHttp2",
        })
    }
}

/// `ListenOptions`: the settings of one endpoint, from
/// [`KestrelServerOptions::listen_with`](crate::KestrelServerOptions::listen_with).
///
/// Certificates are loaded when the server starts, so a missing file or a
/// wrong password fails the start.
#[derive(Clone)]
pub struct ListenOptions {
    /// `Protocols`
    pub protocols: HttpProtocols,
    pub(crate) endpoint: EndPoint,
    pub(crate) https: Option<Https>,
    /// `EndpointDefaults:SslProtocols` of the configuration.
    pub(crate) default_ssl_protocols: Option<SslProtocols>,
    https_defaults: Option<HttpsDefaults>,
    /// Reported when the server starts.
    pub(crate) error: Option<Exception>,
}

impl ListenOptions {
    pub(crate) fn new(endpoint: EndPoint, https_defaults: Option<HttpsDefaults>) -> Self {
        Self {
            protocols: HttpProtocols::default(),
            endpoint,
            https: None,
            default_ssl_protocols: None,
            https_defaults,
            error: None,
        }
    }

    /// `IPEndPoint`: the address, unless the endpoint listens on every
    /// address or on localhost.
    pub fn ip_end_point(&self) -> Option<SocketAddr> {
        match self.endpoint {
            EndPoint::Address(address) => Some(address),
            _ => None,
        }
    }

    /// `UseHttps()`: with the default certificate. That is, in order, the
    /// one from
    /// [`configure_https_defaults`](crate::KestrelServerOptions::configure_https_defaults),
    /// `Kestrel:Certificates:Default` in the configuration, or the
    /// development certificate that `rustnet dev-certs https` makes.
    pub fn use_https(&mut self) -> &mut Self {
        self.use_https_with(|_| {})
    }

    /// `UseHttps(httpsOptions => ...)`
    pub fn use_https_with(&mut self, configure: impl FnOnce(&mut HttpsConnectionAdapterOptions)) -> &mut Self {
        let mut options = HttpsConnectionAdapterOptions::default();
        if let Some(protocols) = self.default_ssl_protocols {
            options.ssl_protocols = protocols;
        }
        if let Some(defaults) = &self.https_defaults {
            defaults(&mut options);
        }
        configure(&mut options);
        self.https = Some(Https { options, file: None, sni: Vec::new() });
        self
    }

    /// `UseHttps(serverCertificate)`
    pub fn use_https_with_certificate(&mut self, certificate: X509Certificate2) -> &mut Self {
        self.use_https_with(|options| options.server_certificate = Some(certificate))
    }

    /// `UseHttps(fileName, password)`: a PKCS#12 (`.pfx`) file, or a PEM
    /// file with the certificate and its private key. A relative path starts
    /// at the content root.
    pub fn use_https_with_file(&mut self, file_name: impl Into<PathBuf>, password: Option<&str>) -> &mut Self {
        self.use_https_with(|_| {});
        if let Some(https) = &mut self.https {
            let password = password.map(str::to_owned);
            https.file = Some(CertificateFile { path: file_name.into(), key_path: None, password });
        }
        self
    }
}

impl fmt::Debug for ListenOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListenOptions")
            .field("endpoint", &self.endpoint)
            .field("protocols", &self.protocols)
            .field("https", &self.https.as_ref().map(|https| &https.options))
            .finish_non_exhaustive()
    }
}
