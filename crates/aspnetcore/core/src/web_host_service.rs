//! `GenericWebHostService`: runs the server as a hosted service.

use crate::ServerAddresses;
use parking_lot::Mutex;
use rustnet_aspnetcore_http::{HostingApplication, IServer, RequestDelegate};
use rustnet_extensions_hosting::logging::{log_information, log_warning};
use rustnet_extensions_hosting::{
    HostingFuture, IConfiguration, IHostedService, ILogger, ILoggerFactory, IServiceProvider, IServiceScopeFactory,
    ServiceProviderExt,
};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use std::sync::Arc;

/// What `WebApplication` hands to the service.
#[derive(Default)]
pub(crate) struct Pipeline {
    pub delegate: Mutex<Option<Result<RequestDelegate>>>,
    pub urls: ServerAddresses,
}

pub(crate) struct GenericWebHostService {
    pipeline: Arc<Pipeline>,
    server: Arc<dyn IServer>,
    configuration: Arc<dyn IConfiguration>,
    scopes: Arc<dyn IServiceScopeFactory>,
    loggers: Arc<dyn ILoggerFactory>,
    lifetime_logger: Arc<dyn ILogger>,
}

impl GenericWebHostService {
    pub fn from_services(services: &dyn IServiceProvider, pipeline: Arc<Pipeline>) -> Result<Self> {
        let loggers = services.get_required_service::<dyn ILoggerFactory>()?;
        Ok(Self {
            pipeline,
            server: services.get_required_service()?,
            configuration: services.get_required_service()?,
            scopes: services.get_required_service()?,
            lifetime_logger: loggers.create_logger("Microsoft.Hosting.Lifetime"),
            loggers,
        })
    }

    /// `app.Urls`, else the `urls` setting, else `http_ports`/`https_ports`.
    fn urls(&self) -> Vec<String> {
        let urls = self.pipeline.urls.to_vec();
        if !urls.is_empty() {
            return urls;
        }
        let setting = |key: &str| self.configuration.get(key).filter(|value| !value.is_empty());
        let split = |list: &str| -> Vec<String> {
            list.split(';').map(str::trim).filter(|item| !item.is_empty()).map(str::to_owned).collect()
        };
        let (http, https) = (setting("http_ports"), setting("https_ports"));
        if let Some(urls) = setting("urls") {
            if http.is_some() || https.is_some() {
                log_warning!(
                    self.loggers.create_logger("Microsoft.AspNetCore.Hosting.Diagnostics"),
                    event_id = 15,
                    "Overriding HTTP_PORTS '{HttpPorts}' and HTTPS_PORTS '{HttpsPorts}'. Binding to values defined by \
                     URLS instead '{Urls}'.",
                    http.unwrap_or_default(),
                    https.unwrap_or_default(),
                    &urls
                );
            }
            return split(&urls);
        }
        let expand = |ports: Option<String>, scheme: &str| -> Vec<String> {
            split(&ports.unwrap_or_default()).iter().map(|port| format!("{scheme}://*:{port}")).collect()
        };
        let mut urls = expand(http, "http");
        urls.extend(expand(https, "https"));
        urls
    }
}

impl IHostedService for GenericWebHostService {
    fn start_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async move {
            let delegate = self.pipeline.delegate.lock().clone().ok_or_else(|| {
                Exception::invalid_operation("The web server starts with WebApplication::start_async().")
            })??;
            let application = HostingApplication::new(delegate, self.scopes.clone(), &*self.loggers);
            self.server.clone().start_async(Arc::new(application), self.urls(), cancellation_token).await?;
            let addresses = self.server.addresses();
            for address in &addresses {
                log_information!(self.lifetime_logger, event_id = 14, "Now listening on: {address}", address);
            }
            self.pipeline.urls.set(addresses);
            Ok(())
        })
    }

    fn stop_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        self.server.clone().stop_async(cancellation_token)
    }
}
