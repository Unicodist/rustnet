//! `KestrelServerOptions` and `KestrelServerLimits`.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// `KestrelServerOptions`: configure it with
/// `builder.web_host().configure_kestrel(|options| ...)`.
#[derive(Debug, Clone)]
pub struct KestrelServerOptions {
    /// `AddServerHeader`: whether responses say `Server: Kestrel`.
    pub add_server_header: bool,
    /// `Limits`
    pub limits: KestrelServerLimits,
    pub(crate) endpoints: Vec<ListenOptions>,
}

/// Where to listen, when chosen in code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListenOptions {
    Address(SocketAddr),
    AnyIp(u16),
    Localhost(u16),
}

impl Default for KestrelServerOptions {
    fn default() -> Self {
        Self { add_server_header: true, limits: KestrelServerLimits::default(), endpoints: Vec::new() }
    }
}

impl KestrelServerOptions {
    /// `Listen(address, port)`. Endpoints chosen in code replace the
    /// configured URLs. Port 0 picks a free port.
    pub fn listen(&mut self, address: impl Into<IpAddr>, port: u16) -> &mut Self {
        self.endpoints.push(ListenOptions::Address(SocketAddr::new(address.into(), port)));
        self
    }

    /// `ListenAnyIP(port)`: on every IPv4 and IPv6 address.
    pub fn listen_any_ip(&mut self, port: u16) -> &mut Self {
        self.endpoints.push(ListenOptions::AnyIp(port));
        self
    }

    /// `ListenLocalhost(port)`: on `127.0.0.1` and `::1`.
    pub fn listen_localhost(&mut self, port: u16) -> &mut Self {
        self.endpoints.push(ListenOptions::Localhost(port));
        self
    }
}

/// `KestrelServerLimits`, with .NET's defaults. `Duration::MAX` turns a
/// timeout off.
#[derive(Debug, Clone)]
pub struct KestrelServerLimits {
    /// `MaxRequestBodySize`: 30,000,000 bytes. Reading a larger body fails
    /// with a 413 response. `None` is no limit;
    /// `HttpRequest::set_max_request_body_size` changes it for a request.
    pub max_request_body_size: Option<u64>,
    /// `MaxRequestHeaderCount`: 100.
    pub max_request_header_count: usize,
    /// `MaxRequestHeadersTotalSize`: 32 KiB.
    pub max_request_headers_total_size: usize,
    /// `MaxRequestLineSize`: 8 KiB. Counted together with
    /// `max_request_headers_total_size`: a request may use the sum of both.
    pub max_request_line_size: usize,
    /// `MaxConcurrentConnections`: no limit. Connections above it are closed.
    pub max_concurrent_connections: Option<usize>,
    /// `KeepAliveTimeout`: closes a connection idle for 130 seconds, or
    /// whose client takes nothing of a waiting response for that long.
    pub keep_alive_timeout: Duration,
    /// `RequestHeadersTimeout`: closes a connection that takes over 30
    /// seconds to send the headers of a request.
    pub request_headers_timeout: Duration,
}

impl Default for KestrelServerLimits {
    fn default() -> Self {
        Self {
            max_request_body_size: Some(30_000_000),
            max_request_header_count: 100,
            max_request_headers_total_size: 32 * 1024,
            max_request_line_size: 8 * 1024,
            max_concurrent_connections: None,
            keep_alive_timeout: Duration::from_secs(130),
            request_headers_timeout: Duration::from_secs(30),
        }
    }
}
