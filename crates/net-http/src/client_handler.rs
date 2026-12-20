//! `HttpClientHandler`.

use std::ops::{Deref, DerefMut};

use rustnet_threading::CancellationToken;

use crate::{
    HttpFuture, HttpMessageHandler, HttpRequestMessage, RemoteCertificateValidationCallback, SocketsHttpHandler,
    SslClientAuthenticationOptions,
};

/// `HttpClientHandler`: the classic handler API, over a
/// [`SocketsHttpHandler`] (which it dereferences to, so its settings such
/// as `set_allow_auto_redirect` are available here too).
#[derive(Debug, Default)]
pub struct HttpClientHandler(SocketsHttpHandler);

impl HttpClientHandler {
    /// `new HttpClientHandler()`
    pub fn new() -> Self {
        HttpClientHandler(SocketsHttpHandler::new())
    }

    /// `HttpClientHandler.DangerousAcceptAnyServerCertificateValidator`
    pub fn dangerous_accept_any_server_certificate_validator() -> RemoteCertificateValidationCallback {
        SslClientAuthenticationOptions::dangerous_accept_any_server_certificate_validator()
    }

    /// `ServerCertificateCustomValidationCallback = value`
    pub fn set_server_certificate_custom_validation_callback(
        &mut self,
        callback: Option<RemoteCertificateValidationCallback>,
    ) {
        self.0.ssl_options().remote_certificate_validation_callback = callback;
    }

    /// The `SocketsHttpHandler` underneath.
    pub fn into_inner(self) -> SocketsHttpHandler {
        self.0
    }
}

impl Deref for HttpClientHandler {
    type Target = SocketsHttpHandler;
    fn deref(&self) -> &SocketsHttpHandler {
        &self.0
    }
}

impl DerefMut for HttpClientHandler {
    fn deref_mut(&mut self) -> &mut SocketsHttpHandler {
        &mut self.0
    }
}

impl HttpMessageHandler for HttpClientHandler {
    fn send_async(&self, request: HttpRequestMessage, cancellation_token: CancellationToken) -> HttpFuture<'_> {
        self.0.send_async(request, cancellation_token)
    }
}
