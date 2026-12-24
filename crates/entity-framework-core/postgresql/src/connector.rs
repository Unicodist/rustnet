//! `NpgsqlConnector`: the network connection to a server, from the first byte
//! to the end of the authentication.

use std::future::poll_fn;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::{Buf, BytesMut};
use fallible_iterator::FallibleIterator;
use postgres_protocol::authentication::md5_hash;
use postgres_protocol::authentication::sasl::{self, ScramSha256};
use postgres_protocol::message::backend::{Header, Message};
use postgres_protocol::message::frontend;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use rustnet_system::{Exception, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_util::io::poll_read_buf;

use crate::connection_string::{ChannelBinding, NpgsqlConnectionStringBuilder, SslMode};
use crate::exception::{npgsql_exception, postgres_exception, protocol_exception, stream_exception, transient};
use crate::tls;
use crate::{PostgresErrorCodes, PostgresExceptionExtensions};

/// How much is read at once.
const READ_SIZE: usize = 16 * 1024;

/// The longest message before the server has proved who it is. libpq has a
/// similar limit.
const MAX_AUTHENTICATION_MESSAGE: i32 = 30_000;

pub(crate) enum Stream {
    Tcp(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    #[cfg(unix)]
    Unix(UnixStream),
}

/// Calls a method of whatever stream it is.
macro_rules! delegate {
    ($self:ident, $method:ident, $($argument:expr),*) => {
        match $self.get_mut() {
            Stream::Tcp(stream) => Pin::new(stream).$method($($argument),*),
            Stream::Tls(stream) => Pin::new(stream).$method($($argument),*),
            #[cfg(unix)]
            Stream::Unix(stream) => Pin::new(stream).$method($($argument),*),
        }
    };
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        delegate!(self, poll_read, cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        delegate!(self, poll_write, cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        delegate!(self, poll_flush, cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        delegate!(self, poll_shutdown, cx)
    }
}

/// What a connection needs to be opened, prepared once for all of a pool.
pub(crate) struct Target {
    pub(crate) settings: Arc<NpgsqlConnectionStringBuilder>,
    /// `None` if connections are never encrypted.
    pub(crate) tls: Option<Arc<ClientConfig>>,
}

impl Target {
    pub(crate) async fn new(settings: Arc<NpgsqlConnectionStringBuilder>) -> Result<Arc<Self>> {
        let is_encrypted = settings.ssl_mode != SslMode::Disable && !settings.host.starts_with('/');
        let tls = if is_encrypted {
            let settings = settings.clone();
            let config = tokio::task::spawn_blocking(move || tls::client_config(&settings)).await;
            Some(config.map_err(|e| Exception::invalid_operation(e.to_string()))??)
        } else {
            None
        };
        Ok(Arc::new(Self { settings, tls }))
    }

    /// `NpgsqlConnection.DataSource`
    pub(crate) fn data_source(settings: &NpgsqlConnectionStringBuilder) -> String {
        match &settings.host {
            host if host.starts_with('/') => format!("{host}/.s.PGSQL.{}", settings.port),
            host => format!("tcp://{host}:{}", settings.port),
        }
    }

    async fn connect_raw(&self) -> Result<Stream> {
        let settings = &self.settings;
        let error = |e: io::Error| {
            let place = Self::data_source(settings);
            let place = place.trim_start_matches("tcp://");
            transient(
                npgsql_exception(format!("Failed to connect to {place}")).with_inner(Exception::io(e.to_string())),
            )
        };
        if settings.host.starts_with('/') {
            #[cfg(unix)]
            return UnixStream::connect(Self::data_source(settings)).await.map(Stream::Unix).map_err(error);
            #[cfg(not(unix))]
            return Err(Exception::not_supported("Unix domain sockets aren't supported on this operating system."));
        }
        let stream = TcpStream::connect((settings.host.as_str(), settings.port)).await.map_err(error)?;
        // Every write is a complete request.
        stream.set_nodelay(true).map_err(error)?;
        Ok(Stream::Tcp(stream))
    }

    /// Connects, and encrypts the connection if `is_encrypted`.
    async fn connect(&self, is_encrypted: bool) -> Result<Stream> {
        let mut stream = self.connect_raw().await?;
        let (Some(config), true, Stream::Tcp(tcp)) = (&self.tls, is_encrypted, &mut stream) else {
            return Ok(stream);
        };
        let mut request = BytesMut::new();
        frontend::ssl_request(&mut request);
        tcp.write_all(&request).await.map_err(|e| stream_exception(&e))?;
        // Only this byte. If somebody has added others to it, they are read as
        // a part of the handshake, which fails.
        let answer = tcp.read_u8().await.map_err(|e| stream_exception(&e))?;
        match answer {
            b'S' => {}
            b'N' if matches!(self.settings.ssl_mode, SslMode::Allow | SslMode::Prefer) => return Ok(stream),
            b'N' => {
                return Err(npgsql_exception(
                    "SSL connection requested. No SSL enabled connection from this host is configured.",
                ));
            }
            answer => return Err(protocol_exception(format!("the answer {answer} to the request for SSL"))),
        }
        let Stream::Tcp(tcp) = stream else { return Ok(stream) };
        let host = self.settings.host.trim_start_matches('[').trim_end_matches(']');
        let name = ServerName::try_from(host.to_owned())
            .map_err(|_| Exception::argument("connection_string", format!("The host name '{host}' is invalid.")))?;
        let stream = TlsConnector::from(config.clone()).connect(name, tcp).await.map_err(|e| {
            npgsql_exception("Exception while performing SSL handshake").with_inner(Exception::io(e.to_string()))
        })?;
        Ok(Stream::Tls(Box::new(stream)))
    }

    /// Opens a connection that is ready for statements.
    pub(crate) async fn open(&self) -> Result<Connector> {
        let first = self.tls.is_some() && self.settings.ssl_mode != SslMode::Allow;
        let result = Connector::open(self, self.connect(first).await?).await;
        // The server can require encryption, or refuse it, for a user.
        match result {
            Err(error)
                if self.tls.is_some()
                    && matches!(self.settings.ssl_mode, SslMode::Allow | SslMode::Prefer)
                    && error.sql_state() == Some(PostgresErrorCodes::INVALID_AUTHORIZATION_SPECIFICATION) =>
            {
                let Ok(stream) = self.connect(!first).await else { return Err(error) };
                // The first error says more if the server has no rule for
                // either.
                Connector::open(self, stream).await.map_err(|second| match second.sql_state() {
                    Some(PostgresErrorCodes::INVALID_AUTHORIZATION_SPECIFICATION) => error,
                    _ => second,
                })
            }
            result => result,
        }
    }

    /// `PgCancel`: asks the server to stop the statement that another
    /// connection runs. Returns when the server has done it.
    pub(crate) async fn cancel(&self, key: (i32, i32), is_encrypted: bool) -> Result<()> {
        let mut stream = self.connect(is_encrypted).await?;
        let mut request = BytesMut::new();
        frontend::cancel_request(key.0, key.1, &mut request);
        let send = async {
            stream.write_all(&request).await?;
            stream.flush().await?;
            // The server closes the connection after it has passed it on.
            stream.read(&mut [0]).await
        };
        send.await.map(drop).map_err(|e| stream_exception(&e))
    }
}

/// An open connection.
pub(crate) struct Connector {
    stream: Stream,
    read: BytesMut,
    /// What is still to be sent.
    pub(crate) write: BytesMut,
    needs_flush: bool,
    /// What a request to cancel a statement must have.
    pub(crate) key: Option<(i32, i32)>,
}

impl Connector {
    pub(crate) fn is_encrypted(&self) -> bool {
        matches!(self.stream, Stream::Tls(_))
    }

    /// Sends what is waiting, and reads at the same time: the server stops
    /// reading while nobody takes its answers. Returns when something was
    /// read. Nothing is lost if the future is dropped.
    pub(crate) async fn fill(&mut self) -> io::Result<()> {
        poll_fn(|cx| {
            let mut failure = None;
            while !self.write.is_empty() {
                match Pin::new(&mut self.stream).poll_write(cx, &self.write) {
                    Poll::Ready(Ok(0)) => failure = Some(io::ErrorKind::WriteZero.into()),
                    Poll::Ready(Ok(count)) => {
                        self.write.advance(count);
                        self.needs_flush = true;
                        continue;
                    }
                    Poll::Ready(Err(error)) => failure = Some(error),
                    Poll::Pending => {}
                }
                break;
            }
            if self.write.is_empty() && self.needs_flush && failure.is_none() {
                match Pin::new(&mut self.stream).poll_flush(cx) {
                    Poll::Ready(Ok(())) => self.needs_flush = false,
                    Poll::Ready(Err(error)) => failure = Some(error),
                    Poll::Pending => {}
                }
            }
            if self.read.capacity() - self.read.len() < READ_SIZE / 4 {
                self.read.reserve(READ_SIZE);
            }
            // Also after a failure: the server may have said why it closes the
            // connection.
            match (poll_read_buf(Pin::new(&mut self.stream), cx, &mut self.read), failure) {
                (Poll::Ready(Ok(count)), _) if count > 0 => Poll::Ready(Ok(())),
                (_, Some(error)) => Poll::Ready(Err(error)),
                (Poll::Ready(Ok(_)), None) => Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into())),
                (Poll::Ready(Err(error)), None) => Poll::Ready(Err(error)),
                (Poll::Pending, None) => Poll::Pending,
            }
        })
        .await
    }

    /// The next message that has arrived completely.
    pub(crate) fn parse(&mut self) -> Result<Option<Message>> {
        Message::parse(&mut self.read).map_err(protocol_exception)
    }

    async fn authentication_message(&mut self, include_detail: bool) -> Result<Message> {
        loop {
            if let Some(header) = Header::parse(&self.read).map_err(protocol_exception)? {
                if header.len() > MAX_AUTHENTICATION_MESSAGE {
                    return Err(protocol_exception("it is too long. Is this a PostgreSQL server?"));
                }
            }
            match self.parse()? {
                Some(Message::ErrorResponse(body)) => return Err(postgres_exception(&body, include_detail)),
                Some(Message::NoticeResponse(_) | Message::ParameterStatus(_)) => {}
                Some(message) => return Ok(message),
                None => self.fill().await.map_err(|e| stream_exception(&e))?,
            }
        }
    }

    async fn open(target: &Target, stream: Stream) -> Result<Self> {
        let settings = &*target.settings;
        let mut connector =
            Self { stream, read: BytesMut::new(), write: BytesMut::new(), needs_flush: false, key: None };
        let parameters = [
            ("user", Some(settings.username())),
            ("client_encoding", Some("UTF8")),
            ("database", Some(settings.database())),
            ("application_name", settings.application_name.as_deref()),
            ("search_path", settings.search_path.as_deref()),
            ("TimeZone", settings.timezone.as_deref()),
            ("options", settings.options.as_deref()),
        ];
        let parameters = parameters.into_iter().filter_map(|(name, value)| Some((name, value?)));
        frontend::startup_message(parameters, &mut connector.write).map_err(protocol_exception)?;
        connector.authenticate(settings).await?;
        loop {
            match connector.authentication_message(settings.include_error_detail).await? {
                Message::BackendKeyData(body) => connector.key = Some((body.process_id(), body.secret_key())),
                Message::ReadyForQuery(_) => return Ok(connector),
                _ => return Err(protocol_exception("something else than the end of the start")),
            }
        }
    }

    async fn authenticate(&mut self, settings: &NpgsqlConnectionStringBuilder) -> Result<()> {
        let include_detail = settings.include_error_detail;
        let password = |method: &str| {
            settings.password.as_deref().ok_or_else(|| {
                npgsql_exception(format!("No password has been provided but the backend requires one (in {method})"))
            })
        };
        let mut is_bound = false;
        loop {
            // Without it, somebody between the two could ask for a method that
            // doesn't show that they are there.
            let check_binding = || match settings.channel_binding {
                ChannelBinding::Require if !is_bound => Err(npgsql_exception(
                    "Channel binding is required, but the server didn't authenticate with SCRAM-SHA-256-PLUS.",
                )),
                _ => Ok(()),
            };
            match self.authentication_message(include_detail).await? {
                Message::AuthenticationOk => return check_binding(),
                Message::AuthenticationCleartextPassword => {
                    check_binding()?;
                    let password = password("cleartext")?;
                    frontend::password_message(password.as_bytes(), &mut self.write).map_err(protocol_exception)?;
                }
                Message::AuthenticationMd5Password(body) => {
                    check_binding()?;
                    let hash = md5_hash(settings.username().as_bytes(), password("MD5")?.as_bytes(), body.salt());
                    frontend::password_message(hash.as_bytes(), &mut self.write).map_err(protocol_exception)?;
                }
                Message::AuthenticationSasl(body) => {
                    let (mut has_scram, mut has_plus) = (false, false);
                    let mut mechanisms = body.mechanisms();
                    while let Some(mechanism) = mechanisms.next().map_err(protocol_exception)? {
                        has_scram |= mechanism == sasl::SCRAM_SHA_256;
                        has_plus |= mechanism == sasl::SCRAM_SHA_256_PLUS;
                    }
                    let end_point = match &self.stream {
                        Stream::Tls(stream) if settings.channel_binding != ChannelBinding::Disable => {
                            let certificates = stream.get_ref().1.peer_certificates();
                            certificates.and_then(<[_]>::first).and_then(|c| tls::server_end_point(c))
                        }
                        _ => None,
                    };
                    is_bound = has_plus && end_point.is_some();
                    if settings.channel_binding == ChannelBinding::Require && !is_bound {
                        return Err(npgsql_exception(
                            "Channel binding is required, but the server or its certificate doesn't support it.",
                        ));
                    }
                    let (mechanism, binding) = match end_point {
                        Some(hash) if has_plus => {
                            (sasl::SCRAM_SHA_256_PLUS, sasl::ChannelBinding::tls_server_end_point(hash))
                        }
                        // The server refuses it if it did offer it, and
                        // somebody has removed that.
                        Some(_) => (sasl::SCRAM_SHA_256, sasl::ChannelBinding::unrequested()),
                        None => (sasl::SCRAM_SHA_256, sasl::ChannelBinding::unsupported()),
                    };
                    if !has_scram && !is_bound {
                        return Err(npgsql_exception("No supported SASL mechanism found (only SCRAM-SHA-256 is)."));
                    }
                    let scram = ScramSha256::new(password(mechanism)?.as_bytes(), binding);
                    self.authenticate_scram(mechanism, scram, include_detail).await?;
                }
                Message::AuthenticationGss | Message::AuthenticationSspi | Message::AuthenticationKerberosV5 => {
                    return Err(Exception::not_supported(
                        "Authentication with GSSAPI, SSPI or Kerberos isn't supported.",
                    ));
                }
                _ => return Err(protocol_exception("something else than a request to authenticate")),
            }
        }
    }

    /// Both sides prove that they know the password, without sending it.
    async fn authenticate_scram(
        &mut self,
        mechanism: &str,
        mut scram: ScramSha256,
        include_detail: bool,
    ) -> Result<()> {
        let failed = |e: io::Error| npgsql_exception(format!("Authentication with {mechanism} failed: {e}"));
        frontend::sasl_initial_response(mechanism, scram.message(), &mut self.write).map_err(failed)?;
        let Message::AuthenticationSaslContinue(body) = self.authentication_message(include_detail).await? else {
            return Err(protocol_exception("something else than the first answer of SCRAM"));
        };
        scram.update(body.data()).map_err(failed)?;
        frontend::sasl_response(scram.message(), &mut self.write).map_err(failed)?;
        let Message::AuthenticationSaslFinal(body) = self.authentication_message(include_detail).await? else {
            return Err(protocol_exception("something else than the last answer of SCRAM"));
        };
        scram.finish(body.data()).map_err(failed)
    }

    /// Says goodbye. The server rolls back what isn't committed.
    pub(crate) async fn close(mut self) {
        frontend::terminate(&mut self.write);
        let send = async {
            let _ = self.stream.write_all(&self.write).await;
            let _ = self.stream.shutdown().await;
        };
        // The server may not read any more.
        let _ = tokio::time::timeout(Duration::from_secs(5), send).await;
    }
}
