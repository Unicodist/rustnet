//! HTTPS: `HttpsConnectionAdapterOptions` and the TLS handshake.

use crate::development_certificate;
use crate::listen::{HttpProtocols, ListenOptions};
use parking_lot::Mutex;
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::PrivateKeyDer;
use rustls::server::{Acceptor, ClientHello, ResolvesServerCert, ServerConfig};
use rustls::sign::CertifiedKey;
use rustls::{InconsistentKeys, SupportedProtocolVersion};
use rustnet_extensions_logging_abstractions::{ILogger, log_debug, log_error, log_warning};
use rustnet_system::{Exception, Result};
use rustnet_x509_certificates::{X509Certificate2, X509CertificateLoader};
use std::fmt;
use std::io;
use std::ops::{BitOr, BitOrAssign};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::LazyConfigAcceptor;
use tokio_rustls::server::TlsStream;

/// `SslProtocols`: the TLS versions a server accepts. Older ones are not
/// supported.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SslProtocols(u8);

impl SslProtocols {
    /// `None`: the default, which is every supported version.
    pub const NONE: Self = Self(0);
    /// `Tls12`
    pub const TLS12: Self = Self(1);
    /// `Tls13`
    pub const TLS13: Self = Self(2);

    /// `HasFlag(flag)`
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    fn versions(self) -> &'static [&'static SupportedProtocolVersion] {
        use rustls::version::{TLS12, TLS13};
        static BOTH: [&SupportedProtocolVersion; 2] = [&TLS13, &TLS12];
        match self {
            Self::TLS12 => &BOTH[1..],
            Self::TLS13 => &BOTH[..1],
            _ => &BOTH,
        }
    }
}

impl BitOr for SslProtocols {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for SslProtocols {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

impl fmt::Debug for SslProtocols {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::NONE => "None",
            Self::TLS12 => "Tls12",
            Self::TLS13 => "Tls13",
            _ => "Tls12, Tls13",
        })
    }
}

/// `ServerCertificateSelector`: chooses the certificate for the host name
/// the client asks for, if it names one. `None` refuses the connection.
pub type ServerCertificateSelector = Arc<dyn Fn(Option<&str>) -> Option<X509Certificate2> + Send + Sync>;

pub(crate) type HttpsDefaults = Arc<dyn Fn(&mut HttpsConnectionAdapterOptions) + Send + Sync>;

/// `HttpsConnectionAdapterOptions`: the HTTPS settings of an endpoint, from
/// [`ListenOptions::use_https_with`].
#[derive(Clone)]
pub struct HttpsConnectionAdapterOptions {
    /// `ServerCertificate`: must have its private key. The certificates in
    /// its [`chain`](X509Certificate2::chain) are sent along.
    pub server_certificate: Option<X509Certificate2>,
    /// `ServerCertificateSelector`: used instead of `server_certificate`
    /// when set. It is called for every handshake, so a renewed certificate
    /// can be put into use without a restart.
    pub server_certificate_selector: Option<ServerCertificateSelector>,
    /// `SslProtocols`
    pub ssl_protocols: SslProtocols,
    /// `HandshakeTimeout`: 10 seconds. `Duration::MAX` is no limit.
    pub handshake_timeout: Duration,
}

impl Default for HttpsConnectionAdapterOptions {
    fn default() -> Self {
        Self {
            server_certificate: None,
            server_certificate_selector: None,
            ssl_protocols: SslProtocols::NONE,
            handshake_timeout: Duration::from_secs(10),
        }
    }
}

impl fmt::Debug for HttpsConnectionAdapterOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpsConnectionAdapterOptions")
            .field("server_certificate", &self.server_certificate)
            .field("server_certificate_selector", &self.server_certificate_selector.is_some())
            .field("ssl_protocols", &self.ssl_protocols)
            .field("handshake_timeout", &self.handshake_timeout)
            .finish()
    }
}

/// A certificate to load when the server starts.
#[derive(Clone)]
pub(crate) struct CertificateFile {
    pub path: PathBuf,
    pub key_path: Option<PathBuf>,
    pub password: Option<String>,
}

impl CertificateFile {
    pub fn load(&self, content_root: &Path) -> Result<X509Certificate2> {
        let path = content_root.join(&self.path);
        let key_path = self.key_path.as_ref().map(|path| content_root.join(path));
        let certificate = if key_path.is_some() || is_pem(&path) {
            match self.password.as_deref().filter(|password| !password.is_empty()) {
                Some(password) => X509Certificate2::create_from_encrypted_pem_file(&path, password, key_path),
                None => X509Certificate2::create_from_pem_file(&path, key_path),
            }
        } else {
            X509CertificateLoader::load_pkcs12_from_file(&path, self.password.as_deref())
        };
        certificate.map_err(|inner| {
            let message = format!("Failed to load the certificate '{}': {}", path.display(), inner.message());
            Exception::invalid_operation(message).with_inner(inner)
        })
    }
}

fn is_pem(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|data| data.windows(11).any(|window| window == b"-----BEGIN "))
}

/// What `use_https` and the configuration ask for.
#[derive(Clone)]
pub(crate) struct Https {
    pub options: HttpsConnectionAdapterOptions,
    /// Takes the place of `options.server_certificate`.
    pub file: Option<CertificateFile>,
    /// Settings by host name. When there are some, other names are refused.
    pub sni: Vec<Sni>,
}

#[derive(Clone)]
pub(crate) struct Sni {
    /// `www.example.org`, `*.example.org` or `*`.
    pub host: String,
    pub protocols: Option<HttpProtocols>,
    pub https: Https,
}

/// Where endpoints without a certificate of their own get it.
pub(crate) struct DefaultCertificate<'a> {
    pub content_root: &'a Path,
    /// `Certificates:Default`
    pub file: Option<CertificateFile>,
    pub logger: &'a Arc<dyn ILogger>,
    loaded: Option<X509Certificate2>,
}

impl<'a> DefaultCertificate<'a> {
    pub fn new(content_root: &'a Path, file: Option<CertificateFile>, logger: &'a Arc<dyn ILogger>) -> Self {
        Self { content_root, file, logger, loaded: None }
    }

    fn get(&mut self) -> Result<X509Certificate2> {
        if let Some(certificate) = &self.loaded {
            return Ok(certificate.clone());
        }
        let certificate = match &self.file {
            Some(file) => file.load(self.content_root)?,
            None => development_certificate::find(&**self.logger)?,
        };
        Ok(self.loaded.insert(certificate).clone())
    }
}

/// The settings of a host name.
#[derive(Clone)]
struct Host {
    config: Arc<ServerConfig>,
    protocols: HttpProtocols,
}

/// The TLS side of a listening endpoint.
pub(crate) struct Tls {
    /// Not there when only the names in `hosts` are served.
    default: Option<Host>,
    /// Exact names, then wildcards from the longest to `*`.
    hosts: Vec<(String, Host)>,
    handshake_timeout: Duration,
}

impl Tls {
    pub fn new(https: &Https, listen: &ListenOptions, certificates: &mut DefaultCertificate<'_>) -> Result<Self> {
        let mut hosts = Vec::with_capacity(https.sni.len());
        for sni in &https.sni {
            let host = Host::new(&sni.https, sni.protocols.unwrap_or(listen.protocols), certificates)?;
            hosts.push((sni.host.to_ascii_lowercase(), host));
        }
        hosts.sort_by_key(|(host, _)| (host.starts_with('*'), std::cmp::Reverse(host.len())));
        let default = if hosts.is_empty() { Some(Host::new(https, listen.protocols, certificates)?) } else { None };
        Ok(Self { default, hosts, handshake_timeout: https.options.handshake_timeout })
    }

    fn host(&self, server_name: Option<&str>) -> Option<&Host> {
        if self.default.is_some() {
            return self.default.as_ref();
        }
        let name = server_name.unwrap_or_default().to_ascii_lowercase();
        let matches = |pattern: &str| match pattern.strip_prefix('*') {
            Some(suffix) => name.ends_with(suffix),
            None => name == pattern,
        };
        self.hosts.iter().find(|(pattern, _)| matches(pattern)).map(|(_, host)| host)
    }

    /// The server's side of the handshake. Also returns the protocols of the
    /// host name the client asked for.
    pub async fn accept<S>(&self, stream: S) -> io::Result<(TlsStream<S>, HttpProtocols)>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let handshake = async {
            let hello = LazyConfigAcceptor::new(Acceptor::default(), stream).await?;
            let Host { config, protocols } = {
                let server_name = hello.client_hello().server_name().map(str::to_owned);
                self.host(server_name.as_deref()).cloned().ok_or_else(|| {
                    let name = server_name.unwrap_or_default();
                    io::Error::other(format!("no SNI configuration matches the host name '{name}'"))
                })?
            };
            Ok((hello.into_stream(config).await?, protocols))
        };
        match tokio::time::timeout(self.handshake_timeout, handshake).await {
            Ok(accepted) => accepted,
            Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "the TLS handshake timed out")),
        }
    }
}

impl Host {
    fn new(https: &Https, protocols: HttpProtocols, certificates: &mut DefaultCertificate<'_>) -> Result<Self> {
        if protocols == HttpProtocols::NONE {
            return Err(Exception::invalid_operation("At least one HTTP protocol must be enabled on an endpoint."));
        }
        Ok(Self { config: server_config(https, protocols, certificates)?, protocols })
    }
}

static PROVIDER: LazyLock<Arc<CryptoProvider>> = LazyLock::new(|| Arc::new(aws_lc_rs::default_provider()));

fn server_config(
    https: &Https,
    protocols: HttpProtocols,
    certificates: &mut DefaultCertificate<'_>,
) -> Result<Arc<ServerConfig>> {
    let options = &https.options;
    let resolver: Arc<dyn ResolvesServerCert> = if let Some(file) = &https.file {
        Arc::new(Fixed(certified_key(&file.load(certificates.content_root)?)?))
    } else if let Some(select) = &options.server_certificate_selector {
        Arc::new(Selected {
            select: select.clone(),
            recent: Mutex::new(Vec::new()),
            logger: certificates.logger.clone(),
        })
    } else {
        let certificate = match &options.server_certificate {
            Some(certificate) => certificate.clone(),
            None => certificates.get()?,
        };
        if !certificate.is_current() {
            log_warning!(
                certificates.logger,
                "The certificate {subject} is not valid at this time. Clients will refuse it.",
                certificate.subject()
            );
        }
        Arc::new(Fixed(certified_key(&certificate)?))
    };
    let failed = |inner: rustls::Error| Exception::invalid_operation(format!("Unable to configure HTTPS: {inner}."));
    let mut config = ServerConfig::builder_with_provider(PROVIDER.clone())
        .with_protocol_versions(options.ssl_protocols.versions())
        .map_err(failed)?
        .with_no_client_auth()
        .with_cert_resolver(resolver);
    config.ticketer = aws_lc_rs::Ticketer::new().map_err(failed)?;
    if protocols.has_flag(HttpProtocols::HTTP2) {
        config.alpn_protocols.push(b"h2".to_vec());
    }
    if protocols.has_flag(HttpProtocols::HTTP1) {
        config.alpn_protocols.push(b"http/1.1".to_vec());
    }
    Ok(Arc::new(config))
}

/// The certificate as rustls signs with it.
fn certified_key(certificate: &X509Certificate2) -> Result<Arc<CertifiedKey>> {
    let subject = certificate.subject();
    let Some(key) = certificate.private_key() else {
        return Err(Exception::invalid_operation(format!(
            "The server certificate '{subject}' must have its private key."
        )));
    };
    let key = PROVIDER.key_provider.load_private_key(key.clone_key()).map_err(|inner| {
        Exception::invalid_operation(format!("The private key of the certificate '{subject}' can't be used: {inner}."))
    })?;
    // Clients have the root themselves.
    let is_root = |der: &[u8]| {
        X509CertificateLoader::load_certificate(der).is_ok_and(|issuer| issuer.subject() == issuer.issuer())
    };
    let chain = std::iter::once(certificate.certificate())
        .chain(certificate.chain().iter().filter(|der| !is_root(der)))
        .cloned()
        .collect();
    let certified = CertifiedKey::new(chain, key);
    match certified.keys_match() {
        Ok(()) | Err(rustls::Error::InconsistentKeys(InconsistentKeys::Unknown)) => Ok(Arc::new(certified)),
        Err(rustls::Error::InconsistentKeys(_)) => Err(Exception::invalid_operation(format!(
            "The private key does not belong to the certificate '{subject}'."
        ))),
        Err(inner) => Err(Exception::invalid_operation(format!("The certificate '{subject}' can't be used: {inner}."))),
    }
}

#[derive(Debug)]
struct Fixed(Arc<CertifiedKey>);

impl ResolvesServerCert for Fixed {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// `ServerCertificateSelector`
struct Selected {
    select: ServerCertificateSelector,
    /// The latest certificates it chose, most recent last, so that their
    /// keys are not parsed for every connection.
    recent: Mutex<Vec<(X509Certificate2, Arc<CertifiedKey>)>>,
    logger: Arc<dyn ILogger>,
}

const MAX_RECENT: usize = 64;

/// Two certificates are equal when they differ in their chain or key only.
fn is_same(a: &X509Certificate2, b: &X509Certificate2) -> bool {
    a == b
        && a.chain() == b.chain()
        && a.private_key().map(PrivateKeyDer::secret_der) == b.private_key().map(PrivateKeyDer::secret_der)
}

impl ResolvesServerCert for Selected {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let certificate = (self.select)(hello.server_name())?;
        let mut recent = self.recent.lock();
        if let Some(i) = recent.iter().rposition(|(known, _)| is_same(known, &certificate)) {
            let entry = recent.remove(i);
            let key = entry.1.clone();
            recent.push(entry);
            return Some(key);
        }
        drop(recent);
        let key = match certified_key(&certificate) {
            Ok(key) => key,
            Err(exception) => {
                log_error!(
                    self.logger,
                    exception = &exception,
                    "The server certificate selector chose a bad certificate."
                );
                return None;
            }
        };
        let mut recent = self.recent.lock();
        if recent.len() == MAX_RECENT {
            recent.remove(0);
        }
        recent.push((certificate, key.clone()));
        Some(key)
    }
}

impl fmt::Debug for Selected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Selected")
    }
}

/// Says why a connection got no further than its handshake.
pub(crate) fn log_failure(logger: &dyn ILogger, error: io::Error) {
    if error.kind() == io::ErrorKind::TimedOut {
        log_debug!(logger, event_id = 2, "Authentication of the HTTPS connection timed out.");
    } else {
        log_debug!(
            logger,
            exception = &Exception::from(error),
            event_id = 1,
            "Failed to authenticate HTTPS connection."
        );
    }
}
