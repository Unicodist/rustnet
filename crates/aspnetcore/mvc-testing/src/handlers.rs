//! `Microsoft.AspNetCore.Mvc.Testing.Handlers`: what gives the clients of a
//! [`WebApplicationFactory`](crate::WebApplicationFactory) redirects and
//! cookies.

use rustnet_net_http::{
    CookieContainer, DelegatingHandler, HttpFuture, HttpMessageHandler, HttpMethod, HttpRequestMessage,
    HttpResponseMessage,
};
use rustnet_threading::CancellationToken;
use rustnet_uri::Uri;
use std::sync::Arc;

/// `RedirectHandler`: follows redirects.
///
/// After a 301, 302 or 303 response it sends a `GET` request without a body;
/// after 307 and 308, the same request again. The `Authorization` header is
/// not sent again.
#[derive(Debug, Clone)]
pub struct RedirectHandler {
    max_redirects: u32,
}

impl RedirectHandler {
    /// `new RedirectHandler()`: follows up to 7 redirects.
    pub fn new() -> Self {
        Self::with_max_redirects(7)
    }

    /// `new RedirectHandler(maxRedirects)`. The response to the last request
    /// is returned even if it is another redirect.
    pub fn with_max_redirects(max_redirects: u32) -> Self {
        Self { max_redirects }
    }

    /// `MaxRedirects`
    pub fn max_redirects(&self) -> u32 {
        self.max_redirects
    }
}

impl Default for RedirectHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl DelegatingHandler for RedirectHandler {
    fn send_async<'a>(
        &'a self,
        mut request: HttpRequestMessage,
        cancellation_token: CancellationToken,
        inner_handler: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            if self.max_redirects > 0 {
                if let Some(content) = &mut request.content {
                    // It may have to be sent again.
                    content.load_into_buffer_async().await?;
                }
            }
            // As they are before other handlers add theirs, such as cookies.
            let mut headers = request.headers.clone();
            headers.set_authorization(None);
            for _ in 0..self.max_redirects {
                let mut response = inner_handler.send_async(request, cancellation_token.clone()).await?;
                let Some(target) = redirect_target(&response) else { return Ok(response) };
                let Some(previous) = response.request_message.take() else { return Ok(response) };
                request = previous;
                request.request_uri = Some(target);
                if !matches!(response.status_code.value(), 307 | 308) {
                    request.method = HttpMethod::GET;
                    request.content = None;
                    headers.remove("Transfer-Encoding");
                }
                request.headers = headers.clone();
            }
            inner_handler.send_async(request, cancellation_token).await
        })
    }
}

/// Where the response redirects to, if it does.
fn redirect_target(response: &HttpResponseMessage) -> Option<Uri> {
    if !matches!(response.status_code.value(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = response.headers.location()?;
    let current = response.request_message.as_ref()?.request_uri.as_ref()?;
    let target = if location.is_absolute_uri() { location } else { Uri::with_base_uri(current, &location).ok()? };
    let scheme = target.scheme().ok()?;
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")).then_some(target)
}

/// `CookieContainerHandler`: sends back the cookies it receives.
///
/// As in a browser, a `Secure` cookie is only sent to an `https` address:
/// give the client a base address of `https://localhost/` to test one.
#[derive(Debug, Clone, Default)]
pub struct CookieContainerHandler {
    container: Arc<CookieContainer>,
}

impl CookieContainerHandler {
    /// `new CookieContainerHandler()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `new CookieContainerHandler(cookieContainer)`
    pub fn with_container(container: Arc<CookieContainer>) -> Self {
        Self { container }
    }

    /// `Container`: the cookies so far.
    pub fn container(&self) -> &Arc<CookieContainer> {
        &self.container
    }
}

impl DelegatingHandler for CookieContainerHandler {
    fn send_async<'a>(
        &'a self,
        mut request: HttpRequestMessage,
        cancellation_token: CancellationToken,
        inner_handler: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            let uri = request.request_uri.clone().filter(Uri::is_absolute_uri);
            if let Some(uri) = &uri {
                let cookies = self.container.get_cookie_header(uri)?;
                if !cookies.is_empty() {
                    request.headers.try_add_without_validation("Cookie", &cookies);
                }
            }
            let response = inner_handler.send_async(request, cancellation_token).await?;
            if let Some(uri) = &uri {
                for cookie in response.headers.try_get_values("Set-Cookie").unwrap_or_default() {
                    // As browsers do, an invalid cookie is ignored.
                    let _ = self.container.set_received_cookie(uri, &cookie);
                }
            }
            Ok(response)
        })
    }
}
