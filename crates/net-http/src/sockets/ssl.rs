//! `SslClientAuthenticationOptions` and certificate validation.

use std::fmt;
use std::ops::{BitOr, BitOrAssign};
use std::sync::Arc;

/// `SslPolicyErrors`: what the platform's certificate validation found.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SslPolicyErrors(u8);

impl SslPolicyErrors {
    /// `None`: the certificate is valid.
    pub const NONE: Self = Self(0);
    /// `RemoteCertificateNotAvailable`
    pub const REMOTE_CERTIFICATE_NOT_AVAILABLE: Self = Self(1);
    /// `RemoteCertificateNameMismatch`: the certificate is not for this
    /// host, or doesn't say so in its subject alternative names. (.NET also
    /// takes the older common name; compare
    /// [`certificate`](RemoteCertificate::certificate) to accept one of
    /// those.)
    pub const REMOTE_CERTIFICATE_NAME_MISMATCH: Self = Self(2);
    /// `RemoteCertificateChainErrors`: untrusted issuer, expired, revoked, ...
    pub const REMOTE_CERTIFICATE_CHAIN_ERRORS: Self = Self(4);

    /// `HasFlag(flag)`
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    /// The raw bits.
    pub const fn bits(self) -> u8 {
        self.0
    }
}

impl BitOr for SslPolicyErrors {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for SslPolicyErrors {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl fmt::Debug for SslPolicyErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [
            (Self::REMOTE_CERTIFICATE_NOT_AVAILABLE, "RemoteCertificateNotAvailable"),
            (Self::REMOTE_CERTIFICATE_NAME_MISMATCH, "RemoteCertificateNameMismatch"),
            (Self::REMOTE_CERTIFICATE_CHAIN_ERRORS, "RemoteCertificateChainErrors"),
        ];
        let set: Vec<&str> = names.iter().filter(|(flag, _)| self.0 & flag.0 != 0).map(|(_, n)| *n).collect();
        if set.is_empty() { f.write_str("None") } else { f.write_str(&set.join(" | ")) }
    }
}

/// What a [`RemoteCertificateValidationCallback`] is shown: the server's
/// certificate and chain (DER) and the errors validation found.
#[derive(Debug)]
pub struct RemoteCertificate<'a> {
    /// The host name the client connected to.
    pub host: &'a str,
    /// The server's certificate, DER-encoded.
    pub certificate: &'a [u8],
    /// The intermediate certificates the server sent, DER-encoded.
    pub chain: &'a [&'a [u8]],
    /// `sslPolicyErrors`
    pub ssl_policy_errors: SslPolicyErrors,
}

/// `RemoteCertificateValidationCallback`: decides whether to trust the
/// server's certificate; `true` accepts it whatever the errors.
pub type RemoteCertificateValidationCallback = Arc<dyn Fn(&RemoteCertificate<'_>) -> bool + Send + Sync>;

/// `SslClientAuthenticationOptions`: TLS settings of a
/// [`SocketsHttpHandler`](crate::SocketsHttpHandler).
///
/// Certificates are validated against the operating system's trusted
/// roots. A callback can accept more, for example a development server's
/// self-signed certificate:
///
/// ```
/// use rustnet_net_http::{SocketsHttpHandler, SslPolicyErrors};
/// use std::sync::Arc;
///
/// let mut handler = SocketsHttpHandler::new();
/// handler.ssl_options().remote_certificate_validation_callback = Some(Arc::new(|cert| {
///     cert.ssl_policy_errors == SslPolicyErrors::NONE || cert.host == "localhost"
/// }));
/// ```
#[derive(Clone, Default)]
pub struct SslClientAuthenticationOptions {
    /// `RemoteCertificateValidationCallback`
    pub remote_certificate_validation_callback: Option<RemoteCertificateValidationCallback>,
}

impl SslClientAuthenticationOptions {
    /// `HttpClientHandler.DangerousAcceptAnyServerCertificateValidator`: a
    /// callback that accepts every certificate. Only for testing: it turns
    /// off the protection TLS gives.
    pub fn dangerous_accept_any_server_certificate_validator() -> RemoteCertificateValidationCallback {
        Arc::new(|_| true)
    }
}

impl fmt::Debug for SslClientAuthenticationOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SslClientAuthenticationOptions")
            .field("remote_certificate_validation_callback", &self.remote_certificate_validation_callback.is_some())
            .finish()
    }
}
