//! `WebApplicationFactory`

use crate::handlers::{CookieContainerHandler, RedirectHandler};
use crate::host::{Entry, RunningHost};
use crate::{EntryPoint, WebHostBuilder};
use parking_lot::Mutex;
use rustnet_aspnetcore::{Environments, ServiceProvider};
use rustnet_aspnetcore_test_host::TestServer;
use rustnet_net_http::{DelegatingHandler, HttpClient, HttpClientFactory, HttpMessageHandler, SocketsHttpHandler};
use rustnet_system::{Exception, Result};
use rustnet_uri::Uri;
use std::fmt;
use std::sync::{Arc, OnceLock};

const DEFAULT_BASE_ADDRESS: &str = "http://localhost/";

/// `WebApplicationFactoryClientOptions`: how
/// [`WebApplicationFactory::create_client`] sets up clients.
///
/// ```
/// use rustnet_aspnetcore_mvc_testing::WebApplicationFactoryClientOptions;
///
/// let options = WebApplicationFactoryClientOptions { allow_auto_redirect: false, ..Default::default() };
/// assert_eq!(options.base_address.to_string(), "http://localhost/");
/// ```
#[derive(Debug, Clone)]
pub struct WebApplicationFactoryClientOptions {
    /// `BaseAddress`: `http://localhost/`. With `https://localhost/`,
    /// requests look as if they arrived over HTTPS. With
    /// [`use_kestrel`](WebApplicationFactory::use_kestrel), the default
    /// stands for the server's address.
    pub base_address: Uri,
    /// `AllowAutoRedirect`: whether to follow redirects (true).
    pub allow_auto_redirect: bool,
    /// `MaxAutomaticRedirections`: how many in a row (7).
    pub max_automatic_redirections: u32,
    /// `HandleCookies`: whether to send back cookies (true).
    pub handle_cookies: bool,
}

impl Default for WebApplicationFactoryClientOptions {
    fn default() -> Self {
        Self {
            base_address: default_base_address(),
            allow_auto_redirect: true,
            max_automatic_redirections: 7,
            handle_cookies: true,
        }
    }
}

fn default_base_address() -> Uri {
    Uri::new(DEFAULT_BASE_ADDRESS).expect("a valid URI")
}

/// `WebApplicationFactory<TEntryPoint>`: starts a web application in memory
/// from the function that normally runs it, for integration tests. See the
/// [crate documentation](crate) for how to use it.
///
/// The application starts when it is first needed, by
/// [`create_client`](Self::create_client), [`services`](Self::services) or
/// [`server`](Self::server). These block until it has started; if it needs
/// something that runs on the test's own single-threaded runtime to start,
/// call [`start_server_async`](Self::start_server_async) first.
///
/// Dropping the factory stops the application, waiting for the requests in
/// progress and for its services to be released.
pub struct WebApplicationFactory {
    /// `ClientOptions`: what [`create_client`](Self::create_client) uses.
    pub client_options: WebApplicationFactoryClientOptions,
    inner: Arc<Inner>,
}

struct Inner {
    entry: Entry,
    web_host: WebHostBuilder,
    /// The port for Kestrel, unless the server is a `TestServer`.
    kestrel: Option<u16>,
    host: OnceLock<RunningHost>,
    /// Held while the application starts.
    starting: Mutex<()>,
}

impl Inner {
    fn host(&self) -> Result<&RunningHost> {
        if let Some(host) = self.host.get() {
            return Ok(host);
        }
        let _starting = self.starting.lock();
        if let Some(host) = self.host.get() {
            return Ok(host);
        }
        let host = RunningHost::start(self.entry.clone(), self.web_host.clone(), self.kestrel)?;
        Ok(self.host.get_or_init(|| host))
    }

    fn stop(&mut self) -> Result<()> {
        self.host.take().map_or(Ok(()), RunningHost::stop)
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl WebApplicationFactory {
    /// `new WebApplicationFactory<Program>()`: a factory for the application
    /// that `entry_point` runs, such as `main`.
    pub fn new<Marker>(entry_point: impl EntryPoint<Marker>) -> Self {
        let web_host = WebHostBuilder::default().use_environment(Environments::DEVELOPMENT);
        Self::create(WebApplicationFactoryClientOptions::default(), Arc::new(move || entry_point.run()), web_host, None)
    }

    fn create(
        client_options: WebApplicationFactoryClientOptions,
        entry: Entry,
        web_host: WebHostBuilder,
        kestrel: Option<u16>,
    ) -> Self {
        let inner = Inner { entry, web_host, kestrel, host: OnceLock::new(), starting: Mutex::new(()) };
        Self { client_options, inner: Arc::new(inner) }
    }

    /// `WithWebHostBuilder(builder => ...)`: a new factory, for an
    /// application of its own, that adds `configure` to what this one does.
    ///
    /// ```no_run
    /// # use rustnet_aspnetcore_mvc_testing::WebApplicationFactory;
    /// # fn demo(factory: &WebApplicationFactory) -> rustnet_system::Result<()> {
    /// let staging = factory.with_web_host_builder(|builder| builder.use_environment("Staging"));
    /// let client = staging.create_client()?;
    /// # Ok(()) }
    /// ```
    pub fn with_web_host_builder(&self, configure: impl FnOnce(WebHostBuilder) -> WebHostBuilder) -> Self {
        let Inner { entry, web_host, kestrel, .. } = &*self.inner;
        Self::create(self.client_options.clone(), entry.clone(), configure(web_host.clone()), *kestrel)
    }

    /// `UseKestrel()`: a factory like this one, for an application on a real
    /// server at a free port of `127.0.0.1`, such as for tests that drive a
    /// browser. [`client_options`](Self::client_options) has its address
    /// once it has started, as does [`create_client`](Self::create_client).
    pub fn use_kestrel(self) -> Self {
        self.use_kestrel_with_port(0)
    }

    /// `UseKestrel(port)`
    pub fn use_kestrel_with_port(self, port: u16) -> Self {
        let Inner { entry, web_host, .. } = &*self.inner;
        Self::create(self.client_options.clone(), entry.clone(), web_host.clone(), Some(port))
    }

    /// `StartServer()`: starts the application, unless it has started. Fails
    /// with what its entry point failed with.
    pub fn start_server(&self) -> Result<()> {
        self.inner.host().map(drop)
    }

    /// `StartServer()` without blocking this thread.
    pub async fn start_server_async(&self) -> Result<()> {
        let inner = self.inner.clone();
        run_blocking(move || inner.host().map(drop)).await
    }

    /// `Services`: the application's services. Scoped ones need a scope:
    /// `factory.services()?.create_scope()`.
    pub fn services(&self) -> Result<&ServiceProvider> {
        Ok(&self.inner.host()?.services)
    }

    /// `Server`. Fails with `NotSupportedException` after
    /// [`use_kestrel`](Self::use_kestrel).
    pub fn server(&self) -> Result<&Arc<TestServer>> {
        self.inner.host()?.test_server.as_ref().ok_or_else(|| {
            Exception::not_supported("Accessing the `Server` property isn't supported when using Kestrel server.")
        })
    }

    /// Where the application is: `http://127.0.0.1:{port}/` after
    /// [`use_kestrel`](Self::use_kestrel), else `http://localhost/`.
    pub fn base_address(&self) -> Result<Uri> {
        let host = self.inner.host()?;
        if host.test_server.is_some() {
            return Ok(default_base_address());
        }
        // The application may have endpoints of its own; ours came last.
        let ours = host.addresses.iter().rev().find(|address| address.starts_with("http://127.0.0.1:"));
        match ours.or(host.addresses.first()) {
            Some(address) => Uri::new(address),
            None => Err(Exception::invalid_operation("The server doesn't listen on any address.")),
        }
    }

    /// `CreateClient()`: a client for the application, set up as
    /// [`client_options`](Self::client_options) says: it follows redirects
    /// and keeps cookies. Each client has its own cookies.
    pub fn create_client(&self) -> Result<HttpClient> {
        self.create_client_with_options(&self.client_options)
    }

    /// `CreateClient(options)`
    pub fn create_client_with_options(&self, options: &WebApplicationFactoryClientOptions) -> Result<HttpClient> {
        let mut handlers: Vec<Arc<dyn DelegatingHandler>> = Vec::new();
        if options.allow_auto_redirect {
            handlers.push(Arc::new(RedirectHandler::with_max_redirects(options.max_automatic_redirections)));
        }
        if options.handle_cookies {
            handlers.push(Arc::new(CookieContainerHandler::new()));
        }
        let mut client = self.create_default_client(handlers)?;
        if options.base_address != default_base_address() {
            client.set_base_address(Some(options.base_address.clone()))?;
        }
        Ok(client)
    }

    /// `CreateDefaultClient(handlers)`: a client whose requests go through
    /// `handlers` and nothing else on their way to the application.
    pub fn create_default_client(
        &self,
        handlers: impl IntoIterator<Item = Arc<dyn DelegatingHandler>, IntoIter: DoubleEndedIterator>,
    ) -> Result<HttpClient> {
        let inner: Arc<dyn HttpMessageHandler> = match &self.inner.host()?.test_server {
            Some(server) => Arc::new(server.create_handler()),
            None => {
                let mut handler = SocketsHttpHandler::new();
                handler.set_use_proxy(false);
                handler.set_use_cookies(false);
                handler.set_allow_auto_redirect(false);
                Arc::new(handler)
            }
        };
        let mut client = HttpClient::with_shared_handler(HttpClientFactory::create_pipeline(inner, handlers));
        client.set_base_address(Some(self.base_address()?))?;
        Ok(client)
    }

    /// `DisposeAsync()`: stops the application without blocking this thread,
    /// and fails if its entry point does.
    pub async fn dispose_async(self) -> Result<()> {
        let Some(mut inner) = Arc::into_inner(self.inner) else { return Ok(()) };
        run_blocking(move || inner.stop()).await
    }
}

/// Runs `work` where it can block.
async fn run_blocking(work: impl FnOnce() -> Result<()> + Send + 'static) -> Result<()> {
    tokio::task::spawn_blocking(work).await.map_err(|error| Exception::new(error.to_string()))?
}

impl fmt::Debug for WebApplicationFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebApplicationFactory")
            .field("client_options", &self.client_options)
            .field("web_host", &self.inner.web_host)
            .field("started", &self.inner.host.get().is_some())
            .finish()
    }
}
