//! `RequestBuilder`

use crate::TestServer;
use rustnet_net_http::{HttpContent, HttpMethod, HttpRequestMessage, HttpResponseMessage};
use rustnet_system::Result;

/// `RequestBuilder`: builds a request step by step. From
/// [`TestServer::create_request`].
///
/// ```no_run
/// # use rustnet_aspnetcore_test_host::TestServer;
/// # async fn demo(server: &TestServer) -> rustnet_system::Result<()> {
/// let response = server.create_request("/orders/7").add_header("X-Api-Key", "secret").send_async("DELETE").await?;
/// response.ensure_success_status_code()?;
/// # Ok(()) }
/// ```
#[derive(Debug)]
#[must_use = "nothing is sent until `send_async`, `get_async` or `post_async`"]
pub struct RequestBuilder<'a> {
    server: &'a TestServer,
    /// An invalid path is reported when the request is sent.
    request: Result<HttpRequestMessage>,
}

impl<'a> RequestBuilder<'a> {
    pub(crate) fn new(server: &'a TestServer, path: &str) -> Self {
        Self { server, request: HttpRequestMessage::with_uri(HttpMethod::GET, path) }
    }

    /// `TestServer`: the server the request is for.
    pub fn test_server(&self) -> &'a TestServer {
        self.server
    }

    /// `And(configure)`: changes the request.
    pub fn and(mut self, configure: impl FnOnce(&mut HttpRequestMessage)) -> Self {
        if let Ok(request) = &mut self.request {
            configure(request);
        }
        self
    }

    /// `AddHeader(name, value)`: adds a header to the request, or to its
    /// content if it is one of those, such as `Content-Type`.
    pub fn add_header(self, name: &str, value: &str) -> Self {
        self.and(|request| {
            if !request.headers.try_add_without_validation(name, value) {
                let content = request.content.get_or_insert_with(HttpContent::empty);
                content.headers.try_add_without_validation(name, value);
            }
        })
    }

    /// `SendAsync(method)`
    pub async fn send_async(self, method: &str) -> Result<HttpResponseMessage> {
        let mut request = self.request?;
        request.method = HttpMethod::new(method)?;
        self.server.create_client().send_async(request).await
    }

    /// `GetAsync()`
    pub async fn get_async(self) -> Result<HttpResponseMessage> {
        self.send_async("GET").await
    }

    /// `PostAsync()`
    pub async fn post_async(self) -> Result<HttpResponseMessage> {
        self.send_async("POST").await
    }
}
