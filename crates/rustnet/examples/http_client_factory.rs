//! `IHttpClientFactory`: a typed client with a delegating handler.
//!
//! ```csharp
//! var services = new ServiceCollection();
//! services.AddLogging(logging => logging.AddConsole());
//! services.AddTransient<UserAgentHandler>();
//! services.AddHttpClient<GitHubClient>(client => client.BaseAddress = new Uri("https://api.github.com/"))
//!     .AddHttpMessageHandler<UserAgentHandler>();
//! ```
//!
//! Run with `cargo run --example http_client_factory --features http-client-factory,logging-console`.

use rustnet::microsoft::extensions::dependency_injection::Injectable;
use rustnet::prelude::*;
use rustnet::system::net::http::{DelegatingHandler, HttpClient, HttpFuture, HttpMessageHandler, HttpRequestMessage};
use std::sync::Arc;

/// `class GitHubClient(HttpClient http)`
#[derive(Injectable)]
struct GitHubClient {
    http: Arc<HttpClient>,
}

impl GitHubClient {
    async fn zen(&self) -> Result<String> {
        self.http.get_string_async("zen").await
    }
}

/// `class UserAgentHandler : DelegatingHandler`
#[derive(Injectable)]
struct UserAgentHandler;

impl DelegatingHandler for UserAgentHandler {
    fn send_async<'a>(
        &'a self,
        mut request: HttpRequestMessage,
        cancellation_token: CancellationToken,
        inner_handler: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            request.headers.add("User-Agent", "rustnet-example")?;
            inner_handler.send_async(request, cancellation_token).await
        })
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut services = ServiceCollection::new();
    services
        .add_logging(|logging| logging.add_console())
        .add_transient::<UserAgentHandler, UserAgentHandler>()
        .add_http_client_typed_with::<GitHubClient>(|client| {
            client.set_base_address(Some("https://api.github.com/".parse()?))
        })
        .add_http_message_handler::<UserAgentHandler>();
    let provider = services.build_service_provider()?;

    let github = provider.get_required_service::<GitHubClient>()?;
    println!("{}", github.zen().await?);
    Ok(())
}
