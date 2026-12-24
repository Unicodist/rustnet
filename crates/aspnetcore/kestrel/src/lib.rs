//! # rustnet-aspnetcore-server-kestrel
//!
//! `Microsoft.AspNetCore.Server.Kestrel` for Rust: the server behind
//! `WebApplication`. hyper parses HTTP/1.1 and HTTP/2 and rustls does TLS;
//! the limits, addresses, configuration, timeouts and shutdown behave like
//! Kestrel's.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `KestrelServer` | [`KestrelServer`] |
//! | `KestrelServerOptions`, `Listen`, `ListenAnyIP`, `ListenLocalhost` | [`KestrelServerOptions`] |
//! | `KestrelServerLimits`, `Http2Limits` | [`KestrelServerLimits`], [`Http2Limits`] |
//! | `ListenOptions`, `HttpProtocols` | [`ListenOptions`], [`HttpProtocols`] |
//! | `UseHttps`, `HttpsConnectionAdapterOptions` | [`ListenOptions::use_https`], [`HttpsConnectionAdapterOptions`] |
//! | The `Kestrel` configuration section | [`KestrelServerOptions::configure`] |
//!
//! ## Differences from Kestrel
//!
//! - HTTP/3, client certificates and Unix sockets are not supported yet.
//! - Endpoints and certificate files are read when the server starts;
//!   changing the configuration later has no effect. To renew a certificate
//!   without a restart, set
//!   [`server_certificate_selector`](HttpsConnectionAdapterOptions::server_certificate_selector).
//! - Certificates come from files, not from the machine's certificate
//!   stores. TLS 1.2 and 1.3 are the only versions.
//! - An unknown value in the `Kestrel` section fails the start instead of
//!   being ignored.
//! - A client that is too slow to send its headers is disconnected without
//!   a 408 response, and minimum data rates are not enforced.
//! - Request header values that are not UTF-8 are read with replacement
//!   characters instead of being refused.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod address;
mod configuration;
mod connection;
mod development_certificate;
mod https;
mod listen;
mod options;
mod timeouts;

pub use https::{HttpsConnectionAdapterOptions, ServerCertificateSelector, SslProtocols};
pub use listen::{HttpProtocols, ListenOptions};
pub use options::{Http2Limits, KestrelServerLimits, KestrelServerOptions};

use connection::{Protocol, Shared, Socket};
use https::{DefaultCertificate, Tls};
use parking_lot::Mutex;
use rustnet_aspnetcore_http::{ConnectionInfo, HostingApplication, HttpTask, IServer};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_hosting_abstractions::IHostEnvironment;
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger, log_debug, log_error, log_warning};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use timeouts::Timeouts;
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken as StopToken;
use tokio_util::task::TaskTracker;

/// `KestrelServer`: an [`IServer`] that listens on TCP. It runs on the
/// Tokio runtime it is started on.
///
/// Dropping it closes its connections.
pub struct KestrelServer {
    options: Arc<KestrelServerOptions>,
    logger: Arc<dyn ILogger>,
    /// Where relative certificate paths start.
    content_root: PathBuf,
    running: Mutex<Option<Running>>,
    addresses: Mutex<Vec<String>>,
}

struct Running {
    shared: Arc<Shared>,
    /// The listeners and connections.
    tasks: TaskTracker,
}

const DEFAULT_URL: &str = "http://localhost:5000";

impl KestrelServer {
    /// `new KestrelServer(options, loggerFactory)`
    pub fn new(options: Arc<KestrelServerOptions>, logger: Arc<dyn ILogger>) -> Self {
        Self {
            options,
            logger,
            content_root: PathBuf::new(),
            running: Mutex::new(None),
            addresses: Mutex::new(Vec::new()),
        }
    }

    /// Creates the server from the registered options and logging.
    pub fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
        let options = match services.get_service::<dyn IOptions<KestrelServerOptions>>()? {
            Some(options) => options.value()?,
            None => Arc::default(),
        };
        let logger = match services.get_service::<dyn ILoggerFactory>()? {
            Some(loggers) => loggers.create_logger("Microsoft.AspNetCore.Server.Kestrel"),
            None => NullLogger::instance(),
        };
        let mut server = Self::new(options, logger);
        if let Some(environment) = services.get_service::<dyn IHostEnvironment>()? {
            server.content_root = environment.content_root_path().to_owned();
        }
        Ok(server)
    }

    /// Where to listen: the endpoints of the configuration and the code, else
    /// `urls`, else the default.
    fn endpoints(&self, urls: &[String]) -> Result<Vec<ListenOptions>> {
        let mut endpoints = match self.options.reader() {
            Some(reader) => reader.endpoints(&self.options)?,
            None => Vec::new(),
        };
        endpoints.extend(self.options.endpoints.iter().cloned());
        if !endpoints.is_empty() {
            if !urls.is_empty() {
                log_warning!(
                    self.logger,
                    "Overriding address(es) '{addresses}'. Binding to endpoints defined via IConfiguration and/or \
                     configure_kestrel() instead.",
                    urls.join(", ")
                );
            }
            return Ok(endpoints);
        }
        let default = [DEFAULT_URL.to_owned()];
        let urls = if urls.is_empty() {
            log_debug!(
                self.logger,
                "No listening endpoints were configured. Binding to {address} by default.",
                DEFAULT_URL
            );
            &default
        } else {
            urls
        };
        urls.iter()
            .map(|url| {
                let (endpoint, is_https) = address::parse(url)?;
                let mut listen = self.options.listen_options(endpoint);
                if is_https && listen.https.is_none() {
                    listen.use_https();
                }
                Ok(listen)
            })
            .collect()
    }

    /// `AddressBinder.BindAsync`: prepares every endpoint, then opens them.
    fn bind(&self, urls: &[String]) -> Result<Vec<(TcpListener, Arc<Endpoint>)>> {
        self.options.limits.http2.validate()?;
        let endpoints = self.endpoints(urls)?;
        let default_certificate = match self.options.reader() {
            Some(reader) => reader.default_certificate()?,
            None => None,
        };
        let mut certificates = DefaultCertificate::new(&self.content_root, default_certificate, &self.logger);
        let mut prepared = Vec::with_capacity(endpoints.len());
        for listen in endpoints {
            if let Some(error) = listen.error {
                return Err(error);
            }
            if listen.protocols == HttpProtocols::NONE {
                return Err(Exception::invalid_operation("At least one HTTP protocol must be enabled on an endpoint."));
            }
            let tls = listen.https.as_ref().map(|https| Tls::new(https, &listen, &mut certificates)).transpose()?;
            prepared.push((listen.endpoint, Endpoint { protocols: listen.protocols, tls }));
        }
        let mut listeners = Vec::new();
        let mut addresses = Vec::new();
        for (address, endpoint) in prepared {
            let scheme = if endpoint.tls.is_some() { "https" } else { "http" };
            let (bound, url) = address::bind(address, scheme, &*self.logger)?;
            let endpoint = Arc::new(endpoint);
            listeners.extend(bound.into_iter().map(|listener| (listener, endpoint.clone())));
            addresses.push(url);
        }
        *self.addresses.lock() = addresses;
        Ok(listeners)
    }
}

/// How an address answers.
struct Endpoint {
    protocols: HttpProtocols,
    tls: Option<Tls>,
}

impl IServer for KestrelServer {
    fn start_async(
        self: Arc<Self>,
        application: Arc<HostingApplication>,
        urls: Vec<String>,
        cancellation_token: CancellationToken,
    ) -> HttpTask {
        Box::pin(async move {
            cancellation_token.throw_if_cancellation_requested()?;
            if self.running.lock().is_some() {
                return Err(Exception::invalid_operation("Server has already started."));
            }
            let listeners = self.bind(&urls)?;
            let tasks = TaskTracker::new();
            let shared = Arc::new(Shared {
                application,
                limits: self.options.limits.clone(),
                add_server_header: self.options.add_server_header,
                allow_alternate_schemes: self.options.allow_alternate_schemes,
                tasks: tasks.clone(),
                stopping: StopToken::new(),
                abort: StopToken::new(),
            });
            let connections = Arc::new(AtomicUsize::new(0));
            for (listener, endpoint) in listeners {
                tasks.spawn(accept(listener, endpoint, shared.clone(), connections.clone(), self.logger.clone()));
            }
            *self.running.lock() = Some(Running { shared, tasks });
            Ok(())
        })
    }

    fn stop_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HttpTask {
        let running = self.running.lock().take();
        Box::pin(async move {
            let Some(Running { shared, tasks }) = running else { return Ok(()) };
            shared.stopping.cancel();
            tasks.close();
            let drained = async {
                tasks.wait().await;
                shared.application.wait_for_detached_requests().await;
            };
            tokio::select! {
                () = drained => {}
                _ = cancellation_token.when_canceled() => {
                    log_debug!(self.logger, "Some connections failed to close gracefully during server shutdown.");
                    shared.abort.cancel();
                    tasks.wait().await;
                }
            }
            Ok(())
        })
    }

    fn addresses(&self) -> Vec<String> {
        self.addresses.lock().clone()
    }
}

impl Drop for KestrelServer {
    fn drop(&mut self) {
        if let Some(running) = self.running.get_mut().take() {
            running.shared.stopping.cancel();
            running.shared.abort.cancel();
        }
    }
}

impl fmt::Debug for KestrelServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KestrelServer").field("addresses", &self.addresses()).finish()
    }
}

struct Open(Arc<AtomicUsize>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Accepts connections until the server stops.
async fn accept(
    listener: TcpListener,
    endpoint: Arc<Endpoint>,
    shared: Arc<Shared>,
    connections: Arc<AtomicUsize>,
    logger: Arc<dyn ILogger>,
) {
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = shared.stopping.cancelled() => return,
        };
        let (stream, remote) = match accepted {
            Ok(accepted) => accepted,
            Err(error) if is_connection_error(&error) => continue,
            Err(error) => {
                // Most likely out of file descriptors: wait for some to close.
                log_error!(logger, exception = &Exception::from(error), "Accepting a connection failed.");
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(1)) => continue,
                    () = shared.stopping.cancelled() => return,
                }
            }
        };
        let open = connections.fetch_add(1, Ordering::Relaxed) + 1;
        let guard = Open(connections.clone());
        if shared.limits.max_concurrent_connections.is_some_and(|max| open > max) {
            log_warning!(
                logger,
                event_id = 24,
                "Connection rejected because the maximum number of concurrent connections has been reached."
            );
            continue;
        }
        let _ = stream.set_nodelay(true);
        let info = ConnectionInfo {
            id: next_connection_id(),
            remote_endpoint: Some(remote),
            local_endpoint: stream.local_addr().ok(),
            is_https: endpoint.tls.is_some(),
        };
        let (endpoint, shared, logger) = (endpoint.clone(), shared.clone(), logger.clone());
        shared.tasks.clone().spawn(async move {
            let _guard = guard;
            serve(stream, info, &endpoint, shared, &*logger).await;
        });
    }
}

/// `HttpConnection.ProcessRequestsAsync`: agrees on the protocol, then
/// answers requests.
async fn serve(
    stream: TcpStream,
    info: ConnectionInfo,
    endpoint: &Endpoint,
    shared: Arc<Shared>,
    logger: &dyn ILogger,
) {
    let timeouts = Arc::new(Timeouts::new(&shared.limits));
    let socket = Socket::new(stream, timeouts.clone());
    let Some(tls) = &endpoint.tls else {
        let http1 = endpoint.protocols.has_flag(HttpProtocols::HTTP1);
        let protocol = if http1 { Protocol::Http1 } else { Protocol::Http2 };
        return connection::serve(socket, timeouts, protocol, info, shared).await;
    };
    let accepted = tokio::select! {
        accepted = tls.accept(socket) => accepted,
        () = shared.stopping.cancelled() => return,
    };
    let (stream, protocols) = match accepted {
        Ok(accepted) => accepted,
        Err(error) => return https::log_failure(logger, error),
    };
    let protocol = match stream.get_ref().1.alpn_protocol() {
        Some(b"h2") => Protocol::Http2,
        Some(_) => Protocol::Http1,
        None if protocols.has_flag(HttpProtocols::HTTP1) => Protocol::Http1,
        None => {
            log_debug!(logger, "HTTP/2 over TLS was not negotiated on an HTTP/2-only endpoint.");
            return;
        }
    };
    connection::serve(stream, timeouts, protocol, info, shared).await;
}

/// The client gave up before it was accepted.
fn is_connection_error(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset, Interrupted};
    matches!(error.kind(), ConnectionAborted | ConnectionRefused | ConnectionReset | Interrupted)
}

/// `CorrelationIdGenerator.GetNextId()`: a counter that starts at the
/// current time, in base 32.
fn next_connection_id() -> String {
    static NEXT: LazyLock<AtomicU64> = LazyLock::new(|| {
        let ticks = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() / 100);
        AtomicU64::new(ticks as u64 + 621_355_968_000_000_000)
    });
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    (0..13).rev().map(|i| b"0123456789ABCDEFGHIJKLMNOPQRSTUV"[(id >> (i * 5)) as usize & 31] as char).collect()
}
