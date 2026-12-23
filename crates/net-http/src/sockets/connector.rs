//! Opening connections: TCP, `CONNECT` tunnels through proxies, and TLS.

use std::fmt;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::rt::{Read, ReadBufCursor, Write};
use hyper_util::client::legacy::connect::{Connected, Connection, HttpConnector};
use hyper_util::rt::TokioIo;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{WebPkiServerVerifier, verify_server_name};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use rustnet_system::{Exception, ExceptionKind, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tower_service::Service;

use super::ssl::{RemoteCertificate, SslClientAuthenticationOptions, SslPolicyErrors};
use crate::error::{HttpRequestError, http_request_exception};
use crate::proxy::ProxyRoute;

/// A connection: plain TCP, or TLS over TCP (possibly through a tunnel).
pub(crate) enum Conn {
    Plain(TokioIo<TcpStream>, bool),
    Tls(Box<TokioIo<TlsStream<TcpStream>>>),
}

impl Connection for Conn {
    fn connected(&self) -> Connected {
        match self {
            // A plain connection to a proxy sends absolute-form request targets.
            Conn::Plain(_, proxied) => Connected::new().proxy(*proxied),
            Conn::Tls(io) => {
                let connected = Connected::new();
                if io.inner().get_ref().1.alpn_protocol() == Some(b"h2") {
                    connected.negotiated_h2()
                } else {
                    connected
                }
            }
        }
    }
}

impl Read for Conn {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: ReadBufCursor<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(io, _) => Pin::new(io).poll_read(cx, buf),
            Conn::Tls(io) => Pin::new(&mut **io).poll_read(cx, buf),
        }
    }
}

impl Write for Conn {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Conn::Plain(io, _) => Pin::new(io).poll_write(cx, buf),
            Conn::Tls(io) => Pin::new(&mut **io).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(io, _) => Pin::new(io).poll_flush(cx),
            Conn::Tls(io) => Pin::new(&mut **io).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(io, _) => Pin::new(io).poll_shutdown(cx),
            Conn::Tls(io) => Pin::new(&mut **io).poll_shutdown(cx),
        }
    }

    fn is_write_vectored(&self) -> bool {
        match self {
            Conn::Plain(io, _) => io.is_write_vectored(),
            Conn::Tls(io) => io.is_write_vectored(),
        }
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Conn::Plain(io, _) => Pin::new(io).poll_write_vectored(cx, bufs),
            Conn::Tls(io) => Pin::new(&mut **io).poll_write_vectored(cx, bufs),
        }
    }
}

/// Opens connections for one hyper client: one ALPN setting, one route.
///
/// The route is fixed, never looked up here, so a pool only holds
/// connections that go where its requests were meant to go.
#[derive(Clone)]
pub(crate) struct Connector {
    tcp: HttpConnector,
    tls: TlsConnector,
    /// The proxy to go through, or `None` to connect directly.
    proxy: Option<Arc<ProxyRoute>>,
    /// The zone of a link-local IPv6 destination (`eth0` in `fe80::1%eth0`),
    /// which the request URI leaves out.
    zone: Option<Arc<str>>,
    connect_timeout: Option<Duration>,
}

impl Connector {
    pub(crate) fn new(
        alpn: &[&[u8]],
        ssl: &SslClientAuthenticationOptions,
        proxy: Option<Arc<ProxyRoute>>,
        zone: Option<Arc<str>>,
        connect_timeout: Option<Duration>,
    ) -> Self {
        let mut tcp = HttpConnector::new();
        tcp.enforce_http(false);
        tcp.set_nodelay(true);
        tcp.set_happy_eyeballs_timeout(Some(Duration::from_millis(300)));
        let mut config = tls_config(ssl);
        config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
        Connector { tcp, tls: TlsConnector::from(Arc::new(config)), proxy, zone, connect_timeout }
    }

    async fn connect(mut self, dst: http::Uri) -> Result<Conn> {
        let https = dst.scheme_str() == Some("https");
        let host = dst.host().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_owned();
        let port = dst.port_u16().unwrap_or(if https { 443 } else { 80 });
        let route = self.proxy.take();
        let mut tcp = match (&route, self.zone.take()) {
            (Some(r), _) => self.open_tcp(&r.host, r.port).await?,
            (None, Some(zone)) => self.open_tcp(&format!("{host}%{zone}"), port).await?,
            (None, None) => self.open_tcp(&host, port).await?,
        };
        if !https {
            return Ok(Conn::Plain(TokioIo::new(tcp), route.is_some()));
        }
        if let Some(route) = &route {
            tunnel(&mut tcp, &host, port, route).await?;
        }
        let server_name =
            ServerName::try_from(host.clone()).map_err(|_| Exception::uri_format(format!("Invalid host '{host}'.")))?;
        let tls = self.tls.connect(server_name, tcp).await.map_err(|e| {
            http_request_exception(
                HttpRequestError::SecureConnectionError,
                "The SSL connection could not be established, see inner exception.",
                Some(Exception::of_kind(
                    ExceptionKind::Custom("System.Security.Authentication.AuthenticationException".into()),
                    e.to_string(),
                )),
                None,
            )
        })?;
        Ok(Conn::Tls(Box::new(TokioIo::new(tls))))
    }

    async fn open_tcp(&mut self, host: &str, port: u16) -> Result<TcpStream> {
        if host.contains('%') {
            // An `http::Uri`, which hyper's connector takes, can't hold an
            // IPv6 zone; the system's resolver understands it.
            let addresses: Vec<_> = tokio::net::lookup_host((host, port))
                .await
                .map_err(|e| socket_error(HttpRequestError::NameResolutionError, e.to_string(), host, port))?
                .collect();
            let connect = async {
                let tcp = TcpStream::connect(&addresses[..]).await?;
                tcp.set_nodelay(true)?;
                Ok::<_, io::Error>(tcp)
            };
            return connect
                .await
                .map_err(|e| socket_error(HttpRequestError::ConnectionError, e.to_string(), host, port));
        }
        let uri: http::Uri = format!("http://{}:{port}", bracket(host))
            .parse()
            .map_err(|_| Exception::uri_format(format!("Invalid host '{host}'.")))?;
        Ok(self.tcp.call(uri).await.map_err(|e| connect_error(&e, host, port))?.into_inner())
    }
}

fn bracket(host: &str) -> String {
    if host.contains(':') { format!("[{host}]") } else { host.to_owned() }
}

fn connect_error(e: &(dyn std::error::Error + 'static), host: &str, port: u16) -> Exception {
    let text = e.to_string();
    let detail = match std::error::Error::source(e) {
        Some(source) => source.to_string(),
        None => text.clone(),
    };
    let kind = if text.contains("dns error") {
        HttpRequestError::NameResolutionError
    } else {
        HttpRequestError::ConnectionError
    };
    socket_error(kind, detail, host, port)
}

fn socket_error(kind: HttpRequestError, detail: String, host: &str, port: u16) -> Exception {
    http_request_exception(
        kind,
        format!("{detail} ({host}:{port})"),
        Some(Exception::of_kind(ExceptionKind::Custom("System.Net.Sockets.SocketException".into()), detail)),
        None,
    )
}

/// Opens a `CONNECT` tunnel to `host:port` through the proxy.
async fn tunnel(tcp: &mut TcpStream, host: &str, port: u16, route: &ProxyRoute) -> Result<()> {
    let authority = format!("{}:{port}", bracket(host));
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some(auth) = &route.authorization {
        request.push_str("Proxy-Authorization: ");
        request.push_str(auth.to_str().unwrap_or_default());
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    tcp.write_all(request.as_bytes()).await.map_err(|e| tunnel_error(route, Some(e.into()), None))?;
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    loop {
        let n = tcp.read(&mut chunk).await.map_err(|e| tunnel_error(route, Some(e.into()), None))?;
        if n == 0 {
            return Err(tunnel_error(route, None, None));
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() > 16 * 1024 {
            return Err(tunnel_error(route, None, None));
        }
    }
    let status_line = buf.split(|&b| b == b'\n').next().unwrap_or_default();
    let status = std::str::from_utf8(status_line)
        .ok()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok());
    match status {
        Some(200..=299) => Ok(()),
        other => Err(tunnel_error(route, None, other)),
    }
}

fn tunnel_error(route: &ProxyRoute, inner: Option<Exception>, status: Option<u16>) -> Exception {
    let proxy = format!("http://{}:{}/", bracket(&route.host), route.port);
    let message = match status {
        Some(code) => format!("The proxy tunnel request to proxy '{proxy}' failed with status code '{code}'."),
        None => format!("An error occurred while establishing a connection to the proxy tunnel '{proxy}'."),
    };
    http_request_exception(HttpRequestError::ProxyTunnelError, message, inner, status.map(Into::into))
}

impl Service<http::Uri> for Connector {
    type Response = Conn;
    type Error = Exception;
    type Future = Pin<Box<dyn Future<Output = Result<Conn>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<()>> {
        self.tcp.poll_ready(cx).map_err(|e| Exception::io(e.to_string()))
    }

    fn call(&mut self, dst: http::Uri) -> Self::Future {
        let this = self.clone();
        let timeout = self.connect_timeout;
        Box::pin(async move {
            match timeout {
                None => this.connect(dst).await,
                Some(t) => match tokio::time::timeout(t, this.connect(dst)).await {
                    Ok(r) => r,
                    Err(_) => Err(Exception::of_kind(
                        ExceptionKind::TaskCanceledException,
                        "The operation was canceled.",
                    )
                    .with_inner(Exception::of_kind(
                        ExceptionKind::TimeoutException,
                        format!(
                            "A connection could not be established within the configured ConnectTimeout ({} seconds).",
                            t.as_secs_f64()
                        ),
                    ))),
                },
            }
        })
    }
}

fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider())).clone()
}

/// The operating system's trusted roots, loaded once (what .NET trusts).
fn roots() -> Arc<RootCertStore> {
    static ROOTS: OnceLock<Arc<RootCertStore>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            let mut store = RootCertStore::empty();
            let loaded = rustls_native_certs::load_native_certs();
            store.add_parsable_certificates(loaded.certs);
            Arc::new(store)
        })
        .clone()
}

fn tls_config(ssl: &SslClientAuthenticationOptions) -> ClientConfig {
    let provider = provider();
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs supports the default TLS versions");
    let webpki = WebPkiServerVerifier::builder_with_provider(roots(), provider.clone()).build().ok();
    match (&ssl.remote_certificate_validation_callback, webpki) {
        (None, Some(verifier)) => builder.with_webpki_verifier(verifier).with_no_client_auth(),
        (callback, webpki) => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(CallbackVerifier {
                inner: webpki,
                callback: callback.clone(),
                provider,
            }))
            .with_no_client_auth(),
    }
}

/// Runs the platform-root verification, then lets the
/// `RemoteCertificateValidationCallback` decide, like .NET's `SslStream`:
/// the callback is told of every problem, not only the first.
struct CallbackVerifier {
    inner: Option<Arc<WebPkiServerVerifier>>,
    callback: Option<super::ssl::RemoteCertificateValidationCallback>,
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for CallbackVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackVerifier").finish_non_exhaustive()
    }
}

impl ServerCertVerifier for CallbackVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let result = match &self.inner {
            Some(v) => v.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now),
            None => Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)),
        };
        let Some(callback) = &self.callback else { return result };
        let mut errors = SslPolicyErrors::NONE;
        if let Err(error) = &result {
            // The verifier checks the name last and stops at the first
            // failure, so after any other one the name is still unchecked.
            let name = ParsedCertificate::try_from(end_entity).and_then(|c| verify_server_name(&c, server_name));
            if name.is_err() {
                errors |= SslPolicyErrors::REMOTE_CERTIFICATE_NAME_MISMATCH;
            }
            if !matches!(
                error,
                rustls::Error::InvalidCertificate(
                    rustls::CertificateError::NotValidForName | rustls::CertificateError::NotValidForNameContext { .. }
                )
            ) {
                errors |= SslPolicyErrors::REMOTE_CERTIFICATE_CHAIN_ERRORS;
            }
        }
        let host = server_name.to_str();
        let chain: Vec<&[u8]> = intermediates.iter().map(|c| c.as_ref()).collect();
        let certificate = RemoteCertificate {
            host: &host,
            certificate: end_entity.as_ref(),
            chain: &chain,
            ssl_policy_errors: errors,
        };
        if callback(&certificate) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(result.err().unwrap_or_else(|| {
                rustls::Error::General(
                    "The remote certificate was rejected by the provided RemoteCertificateValidationCallback.".into(),
                )
            }))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}
