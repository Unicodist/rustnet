//! `KestrelServerOptions` and `KestrelServerLimits`.

use crate::configuration::ConfigurationReader;
use crate::https::{HttpsConnectionAdapterOptions, HttpsDefaults};
use crate::listen::{EndPoint, ListenOptions};
use rustnet_extensions_configuration_abstractions::{IConfiguration, IntoConfiguration};
use rustnet_system::{Exception, Result};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

type ConfigureListen = dyn Fn(&mut ListenOptions) + Send + Sync;

/// `KestrelServerOptions`: configure it with
/// `builder.web_host().configure_kestrel(|options| ...)`.
///
/// ```
/// use rustnet_aspnetcore_server_kestrel::{HttpProtocols, KestrelServerOptions};
/// use std::net::Ipv4Addr;
///
/// let mut options = KestrelServerOptions::default();
/// options.listen_localhost(5000);
/// options.listen_with(Ipv4Addr::UNSPECIFIED, 443, |listen| {
///     listen.use_https_with_file("site.pfx", Some("password"));
/// });
/// options.listen_any_ip_with(8081, |listen| listen.protocols = HttpProtocols::HTTP2);
/// ```
#[derive(Clone)]
pub struct KestrelServerOptions {
    /// `AddServerHeader`: whether responses say `Server: Kestrel`.
    pub add_server_header: bool,
    /// `AllowAlternateSchemes`: accepts HTTP/2 requests whose `:scheme`
    /// differs from the connection's, such as `https` from a proxy that
    /// connects without TLS. The request then has the scheme it names.
    pub allow_alternate_schemes: bool,
    /// `Limits`
    pub limits: KestrelServerLimits,
    pub(crate) endpoints: Vec<ListenOptions>,
    configuration: Option<Arc<dyn IConfiguration>>,
    endpoint_defaults: Option<Arc<ConfigureListen>>,
    https_defaults: Option<HttpsDefaults>,
}

impl Default for KestrelServerOptions {
    fn default() -> Self {
        Self {
            add_server_header: true,
            allow_alternate_schemes: false,
            limits: KestrelServerLimits::default(),
            endpoints: Vec::new(),
            configuration: None,
            endpoint_defaults: None,
            https_defaults: None,
        }
    }
}

impl KestrelServerOptions {
    /// `Listen(address, port)`. Endpoints chosen in code replace the
    /// configured URLs. Port 0 picks a free port.
    pub fn listen(&mut self, address: impl Into<IpAddr>, port: u16) -> &mut Self {
        self.listen_with(address, port, |_| {})
    }

    /// `Listen(address, port, listenOptions => ...)`
    pub fn listen_with(
        &mut self,
        address: impl Into<IpAddr>,
        port: u16,
        configure: impl FnOnce(&mut ListenOptions),
    ) -> &mut Self {
        self.add(EndPoint::Address(SocketAddr::new(address.into(), port)), configure)
    }

    /// `ListenAnyIP(port)`: on every IPv4 and IPv6 address.
    pub fn listen_any_ip(&mut self, port: u16) -> &mut Self {
        self.listen_any_ip_with(port, |_| {})
    }

    /// `ListenAnyIP(port, listenOptions => ...)`
    pub fn listen_any_ip_with(&mut self, port: u16, configure: impl FnOnce(&mut ListenOptions)) -> &mut Self {
        self.add(EndPoint::AnyIp(port), configure)
    }

    /// `ListenLocalhost(port)`: on `127.0.0.1` and `::1`.
    pub fn listen_localhost(&mut self, port: u16) -> &mut Self {
        self.listen_localhost_with(port, |_| {})
    }

    /// `ListenLocalhost(port, listenOptions => ...)`
    pub fn listen_localhost_with(&mut self, port: u16, configure: impl FnOnce(&mut ListenOptions)) -> &mut Self {
        self.add(EndPoint::Localhost(port), configure)
    }

    fn add(&mut self, endpoint: EndPoint, configure: impl FnOnce(&mut ListenOptions)) -> &mut Self {
        let mut options = self.listen_options(endpoint);
        configure(&mut options);
        self.endpoints.push(options);
        self
    }

    /// `ConfigureEndpointDefaults(listenOptions => ...)`: applied to every
    /// endpoint before its own settings. Endpoints already added with
    /// `listen` keep what they have, and calling this again replaces the
    /// earlier defaults.
    pub fn configure_endpoint_defaults(
        &mut self,
        configure: impl Fn(&mut ListenOptions) + Send + Sync + 'static,
    ) -> &mut Self {
        self.endpoint_defaults = Some(Arc::new(configure));
        self
    }

    /// `ConfigureHttpsDefaults(httpsOptions => ...)`: applied by every
    /// `use_https` and `https://` address before their own settings.
    /// Endpoints already added keep what they have, and calling this again
    /// replaces the earlier defaults.
    pub fn configure_https_defaults(
        &mut self,
        configure: impl Fn(&mut HttpsConnectionAdapterOptions) + Send + Sync + 'static,
    ) -> &mut Self {
        self.https_defaults = Some(Arc::new(configure));
        self
    }

    /// `Configure(config)`: reads endpoints and certificates from
    /// configuration when the server starts. `WebApplication` passes the
    /// `Kestrel` section.
    ///
    /// ```json
    /// {
    ///   "Kestrel": {
    ///     "Endpoints": {
    ///       "Http": { "Url": "http://localhost:5000" },
    ///       "Https": {
    ///         "Url": "https://*:5001",
    ///         "Protocols": "Http1AndHttp2",
    ///         "SslProtocols": ["Tls12", "Tls13"],
    ///         "Certificate": { "Path": "site.pem", "KeyPath": "site.key" }
    ///       },
    ///       "ByHostName": {
    ///         "Url": "https://*:5002",
    ///         "Sni": {
    ///           "a.example.org": { "Certificate": { "Path": "a.pfx", "Password": "..." } },
    ///           "*.example.org": { "Protocols": "Http1" },
    ///           "*": {}
    ///         }
    ///       }
    ///     },
    ///     "EndpointDefaults": { "Protocols": "Http1AndHttp2" },
    ///     "Certificates": { "Default": { "Path": "default.pfx", "Password": "..." } }
    ///   }
    /// }
    /// ```
    pub fn configure(&mut self, configuration: impl IntoConfiguration) -> &mut Self {
        self.configuration = Some(configuration.into_configuration());
        self
    }

    pub(crate) fn reader(&self) -> Option<ConfigurationReader> {
        self.configuration.clone().map(ConfigurationReader::new)
    }

    /// The options of an endpoint, with the defaults applied.
    pub(crate) fn listen_options(&self, endpoint: EndPoint) -> ListenOptions {
        let mut options = ListenOptions::new(endpoint, self.https_defaults.clone());
        if let Some(reader) = self.reader() {
            match reader.endpoint_defaults() {
                Ok(defaults) => {
                    options.protocols = defaults.protocols.unwrap_or(options.protocols);
                    options.default_ssl_protocols = defaults.ssl_protocols;
                }
                Err(error) => options.error = Some(error),
            }
        }
        if let Some(configure) = &self.endpoint_defaults {
            configure(&mut options);
        }
        options
    }
}

impl fmt::Debug for KestrelServerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KestrelServerOptions")
            .field("add_server_header", &self.add_server_header)
            .field("allow_alternate_schemes", &self.allow_alternate_schemes)
            .field("limits", &self.limits)
            .field("endpoints", &self.endpoints)
            .finish_non_exhaustive()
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
    /// whose client takes nothing of a waiting response for that long (over
    /// HTTP/2, a client may first take the time that 240 bytes per second
    /// need).
    pub keep_alive_timeout: Duration,
    /// `RequestHeadersTimeout`: closes a connection that takes over 30
    /// seconds to send the headers of a request. HTTP/2 connections have
    /// `keep_alive_timeout` for that.
    pub request_headers_timeout: Duration,
    /// `Http2`: limits of HTTP/2 connections.
    pub http2: Http2Limits,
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
            http2: Http2Limits::default(),
        }
    }
}

/// `Http2Limits`, with .NET's defaults. A value out of range fails the
/// start of the server.
#[derive(Debug, Clone)]
pub struct Http2Limits {
    /// `MaxStreamsPerConnection`: how many requests a connection may have in
    /// progress, 100.
    pub max_streams_per_connection: u32,
    /// `HeaderTableSize`: the header compression table, 4 KiB.
    pub header_table_size: u32,
    /// `MaxFrameSize`: the largest frame to accept, 16 KiB. At most
    /// 16,777,215.
    pub max_frame_size: u32,
    /// `InitialConnectionWindowSize`: how much request data a connection may
    /// send ahead of the application, 1 MiB. At least 65,535.
    pub initial_connection_window_size: u32,
    /// `InitialStreamWindowSize`: the same for one request, 768 KiB. At
    /// least 65,535.
    pub initial_stream_window_size: u32,
    /// `KeepAlivePingDelay`: pings the client after receiving nothing for
    /// this long. Off by default (`Duration::MAX`); at least a second.
    pub keep_alive_ping_delay: Duration,
    /// `KeepAlivePingTimeout`: closes the connection when a ping isn't
    /// answered within 20 seconds.
    pub keep_alive_ping_timeout: Duration,
}

impl Default for Http2Limits {
    fn default() -> Self {
        Self {
            max_streams_per_connection: 100,
            header_table_size: 4096,
            max_frame_size: 16 * 1024,
            initial_connection_window_size: 1024 * 1024,
            initial_stream_window_size: 768 * 1024,
            keep_alive_ping_delay: Duration::MAX,
            keep_alive_ping_timeout: Duration::from_secs(20),
        }
    }
}

impl Http2Limits {
    /// What the setters check in .NET.
    pub(crate) fn validate(&self) -> Result<()> {
        const MAX_WINDOW: u32 = i32::MAX as u32;
        let check = |name: &str, valid: bool, message: &str| {
            if valid { Ok(()) } else { Err(Exception::argument_out_of_range(name, message)) }
        };
        check("max_streams_per_connection", self.max_streams_per_connection > 0, "Value must be greater than zero.")?;
        check(
            "max_frame_size",
            (16 * 1024..=16 * 1024 * 1024 - 1).contains(&self.max_frame_size),
            "A value between 16384 and 16777215 is required.",
        )?;
        for (name, size) in [
            ("initial_connection_window_size", self.initial_connection_window_size),
            ("initial_stream_window_size", self.initial_stream_window_size),
        ] {
            check(name, (65535..=MAX_WINDOW).contains(&size), "A value between 65535 and 2147483647 is required.")?;
        }
        let second = Duration::from_secs(1);
        check("keep_alive_ping_delay", self.keep_alive_ping_delay >= second, "Value must be at least one second.")?;
        check("keep_alive_ping_timeout", self.keep_alive_ping_timeout >= second, "Value must be at least one second.")
    }
}
