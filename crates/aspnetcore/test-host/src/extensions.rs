//! `WebHostBuilderExtensions` and `HostBuilderTestServerExtensions`.

use crate::{TestServer, TestServerOptions};
use rustnet_aspnetcore::ConfigureWebHostBuilder;
use rustnet_aspnetcore_http::IServer;
use rustnet_extensions_dependency_injection_abstractions::ServiceProviderExt;
use rustnet_extensions_hosting_abstractions::{HostingFuture, IHost, IHostLifetime};
use rustnet_net_http::HttpClient;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use std::sync::Arc;

/// `WebHostBuilderExtensions`: runs an application on a [`TestServer`].
pub trait WebHostBuilderExtensions: Sized {
    /// `UseTestServer()`: replaces Kestrel with a [`TestServer`], and the
    /// console lifetime with one that ignores Ctrl+C, which is for the test
    /// runner. The application must still be started.
    fn use_test_server(self) -> Self {
        self.use_test_server_with(TestServerOptions::default())
    }

    /// `UseTestServer(options => ...)`
    fn use_test_server_with(self, options: TestServerOptions) -> Self;
}

impl WebHostBuilderExtensions for ConfigureWebHostBuilder<'_> {
    fn use_test_server_with(self, options: TestServerOptions) -> Self {
        self.configure_services(|services| {
            // The container owns it, so that it is disposed with the application.
            services
                .add_singleton_factory::<TestServer, _>(move |_| {
                    Ok(Arc::new(TestServer::with_options(options.clone())))
                })
                .add_singleton_factory::<dyn IServer, _>(|sp| Ok(sp.get_required_service::<TestServer>()? as _))
                .add_singleton_factory::<dyn IHostLifetime, _>(|_| Ok(Arc::new(NoopHostLifetime)));
        })
    }
}

/// `HostBuilderTestServerExtensions`: finds the [`TestServer`] of an
/// application.
pub trait HostBuilderTestServerExtensions: IHost {
    /// `GetTestServer()`. Fails with `InvalidOperationException` unless
    /// `use_test_server` was called.
    fn get_test_server(&self) -> Result<Arc<TestServer>> {
        self.services().get_service::<TestServer>()?.ok_or_else(|| {
            Exception::invalid_operation(
                "The application doesn't run on a TestServer. Call `builder.web_host().use_test_server()`.",
            )
        })
    }

    /// `GetTestClient()`: a client for the application, as
    /// [`TestServer::create_client`] makes it.
    fn get_test_client(&self) -> Result<HttpClient> {
        Ok(self.get_test_server()?.create_client())
    }
}

impl<H: IHost + ?Sized> HostBuilderTestServerExtensions for H {}

/// `NoopHostLifetime`: ignores Ctrl+C.
#[doc(hidden)]
pub struct NoopHostLifetime;

impl IHostLifetime for NoopHostLifetime {
    fn wait_for_start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(std::future::ready(Ok(())))
    }
}
