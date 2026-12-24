//! # rustnet-aspnetcore-server-kestrel
//!
//! `Microsoft.AspNetCore.Server.Kestrel` for Rust: the server behind
//! `WebApplication`. HTTP/1.1 is parsed by hyper; the limits, addresses,
//! timeouts and shutdown behave like Kestrel's.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `KestrelServer` | [`KestrelServer`] |
//! | `KestrelServerOptions`, `Listen`, `ListenAnyIP`, `ListenLocalhost` | [`KestrelServerOptions`] |
//! | `KestrelServerLimits` | [`KestrelServerLimits`] |
//!
//! ## Differences from Kestrel
//!
//! - HTTPS, HTTP/2, HTTP/3 and Unix sockets are not supported yet.
//! - A client that is too slow to send its headers is disconnected without
//!   a 408 response, and minimum data rates are not enforced.
//! - Request header values that are not UTF-8 are read with replacement
//!   characters instead of being refused.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod address;
mod connection;
mod options;

pub use options::{KestrelServerLimits, KestrelServerOptions};

use connection::Shared;
use parking_lot::Mutex;
use rustnet_aspnetcore_http::{ConnectionInfo, HostingApplication, HttpTask, IServer};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger, log_debug, log_error, log_warning};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken as StopToken;
use tokio_util::task::TaskTracker;

/// `KestrelServer`: an [`IServer`] that listens on TCP. It runs on the
/// Tokio runtime it is started on.
///
/// Dropping it closes its connections.
pub struct KestrelServer {
    options: Arc<KestrelServerOptions>,
    logger: Arc<dyn ILogger>,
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
        Self { options, logger, running: Mutex::new(None), addresses: Mutex::new(Vec::new()) }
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
        Ok(Self::new(options, logger))
    }

    /// `AddressBinder.BindAsync`: endpoints from code, else `urls`, else the
    /// default.
    fn bind(&self, urls: &[String]) -> Result<Vec<TcpListener>> {
        let endpoints = if !self.options.endpoints.is_empty() {
            if !urls.is_empty() {
                log_warning!(
                    self.logger,
                    "Overriding address(es) '{addresses}'. Binding to endpoints defined in code instead.",
                    urls.join(", ")
                );
            }
            self.options.endpoints.clone()
        } else if urls.is_empty() {
            log_debug!(
                self.logger,
                "No listening endpoints were configured. Binding to {address} by default.",
                DEFAULT_URL
            );
            vec![address::parse(DEFAULT_URL)?]
        } else {
            urls.iter().map(|url| address::parse(url)).collect::<Result<_>>()?
        };
        let mut listeners = Vec::new();
        let mut addresses = Vec::new();
        for endpoint in endpoints {
            let (bound, url) = address::bind(endpoint, &*self.logger)?;
            listeners.extend(bound);
            addresses.push(url);
        }
        *self.addresses.lock() = addresses;
        Ok(listeners)
    }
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
            let shared = Arc::new(Shared {
                application,
                limits: self.options.limits.clone(),
                add_server_header: self.options.add_server_header,
                stopping: StopToken::new(),
                abort: StopToken::new(),
            });
            let tasks = TaskTracker::new();
            let connections = Arc::new(AtomicUsize::new(0));
            for listener in listeners {
                tasks.spawn(accept(listener, shared.clone(), tasks.clone(), connections.clone(), self.logger.clone()));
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
    shared: Arc<Shared>,
    tasks: TaskTracker,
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
        };
        let shared = shared.clone();
        tasks.spawn(async move {
            let _guard = guard;
            connection::serve(stream, info, shared).await;
        });
    }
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
