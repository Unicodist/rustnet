//! `IHttpClientFactory`, `IHttpMessageHandlerFactory` and their default
//! implementation.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, OnceLock, Weak};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use rustnet_extensions_dependency_injection_abstractions::{
    IServiceProvider, IServiceScope, IServiceScopeFactory, ServiceIdentifier, ServiceInstance, ServiceProviderExt,
};
use rustnet_extensions_logging::{EventId, ILogger, ILoggerFactory, log_debug};
use rustnet_extensions_options::IOptionsMonitor;
use rustnet_net_http::{HttpClient, HttpMessageHandler};
use rustnet_system::{Exception, Result, TimeSpan};
use rustnet_threading::{Timeout, Timer};

use crate::{HttpClientFactoryOptions, HttpMessageHandlerBuilder, IHttpMessageHandlerBuilderFilter};

const HANDLER_EXPIRED: EventId = EventId::new(103, "HandlerExpired");
const LOG_CATEGORY: &str = "Microsoft.Extensions.Http.DefaultHttpClientFactory";

/// `IHttpClientFactory`: creates [`HttpClient`]s configured by name.
/// Registered by [`add_http_client`](crate::HttpClientFactoryServiceCollectionExtensions::add_http_client).
///
/// Clients are cheap: create one per use and drop it. The clients of one
/// name share a handler pipeline, and with it the connection pool, which
/// the factory replaces after its lifetime (two minutes by default).
pub trait IHttpClientFactory: Send + Sync {
    /// `CreateClient(name)`: a new client with the configuration of `name`.
    /// A name nobody configured gives a client with the defaults.
    ///
    /// Fails when the client's configuration does, or one of its handlers
    /// can't be created. Such failures aren't remembered: the next call
    /// tries again.
    fn create_client(&self, name: &str) -> Result<HttpClient>;
}

/// `HttpClientFactoryExtensions`
pub trait HttpClientFactoryExtensions: IHttpClientFactory {
    /// `CreateClient()`: a client with the default configuration (the one
    /// of the empty name).
    fn create_default_client(&self) -> Result<HttpClient> {
        self.create_client("")
    }
}

impl<T: IHttpClientFactory + ?Sized> HttpClientFactoryExtensions for T {}

/// `IHttpMessageHandlerFactory`: gives out the handler pipelines behind
/// [`IHttpClientFactory`], for libraries that bring their own client.
pub trait IHttpMessageHandlerFactory: Send + Sync {
    /// `CreateHandler(name)`: the current pipeline of `name`. Drop it soon
    /// and ask again, so that connections follow DNS changes.
    fn create_handler(&self, name: &str) -> Result<Arc<dyn HttpMessageHandler>>;
}

/// `HttpMessageHandlerFactoryExtensions`
pub trait HttpMessageHandlerFactoryExtensions: IHttpMessageHandlerFactory {
    /// `CreateHandler()`: the pipeline of the default client.
    fn create_default_handler(&self) -> Result<Arc<dyn HttpMessageHandler>> {
        self.create_handler("")
    }
}

impl<T: IHttpMessageHandlerFactory + ?Sized> HttpMessageHandlerFactoryExtensions for T {}

/// A handler pipeline that is given to new clients until it expires.
struct ActiveHandler {
    handler: Arc<dyn HttpMessageHandler>,
    created: Instant,
    lifetime: Option<Duration>,
    logger: Arc<dyn ILogger>,
}

impl ActiveHandler {
    fn is_expired(&self) -> bool {
        self.lifetime.is_some_and(|lifetime| self.created.elapsed() >= lifetime)
    }
}

/// The place of one name's current pipeline: built once, by one thread.
#[derive(Default)]
struct Slot {
    active: OnceLock<ActiveHandler>,
    init: Mutex<()>,
    /// The thread building the pipeline, to report recursion instead of
    /// deadlocking on `init`.
    building: Mutex<Option<ThreadId>>,
    /// Releases an expired pipeline that nobody asks for again.
    timer: Mutex<Option<Timer>>,
}

struct Building<'a>(&'a Slot);

impl Drop for Building<'_> {
    fn drop(&mut self) {
        *self.0.building.lock() = None;
    }
}

type Slots = RwLock<HashMap<String, Arc<Slot>>>;

/// `DefaultHttpClientFactory`: the singleton behind [`IHttpClientFactory`]
/// and [`IHttpMessageHandlerFactory`].
pub(crate) struct DefaultHttpClientFactory {
    scope_factory: Arc<dyn IServiceScopeFactory>,
    options: Arc<dyn IOptionsMonitor<HttpClientFactoryOptions>>,
    filters: Vec<Arc<dyn IHttpMessageHandlerBuilderFilter>>,
    slots: Arc<Slots>,
}

impl DefaultHttpClientFactory {
    pub(crate) fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
        Ok(DefaultHttpClientFactory {
            scope_factory: services.get_required_service()?,
            options: services.get_required_service()?,
            filters: services.get_services()?,
            slots: Arc::default(),
        })
    }

    fn active_handler(&self, name: &str) -> Result<Arc<dyn HttpMessageHandler>> {
        loop {
            // Usually the pipeline exists, and this lock is all it takes.
            let slot = {
                let slots = self.slots.read();
                match slots.get(name) {
                    Some(slot) => match slot.active.get() {
                        Some(active) if !active.is_expired() => return Ok(active.handler.clone()),
                        _ => Some(slot.clone()),
                    },
                    None => None,
                }
            };
            let slot = slot.unwrap_or_else(|| self.slots.write().entry(name.to_owned()).or_default().clone());
            let active = self.get_or_build(name, &slot)?;
            if !active.is_expired() {
                return Ok(active.handler.clone());
            }
            expire(&self.slots, name, &slot);
        }
    }

    fn get_or_build<'s>(&self, name: &str, slot: &'s Arc<Slot>) -> Result<&'s ActiveHandler> {
        if let Some(active) = slot.active.get() {
            return Ok(active);
        }
        if *slot.building.lock() == Some(thread::current().id()) {
            return Err(Exception::invalid_operation(format!(
                "A circular dependency was detected: building the handlers of the HttpClient '{name}' needs the client itself."
            )));
        }
        let _init = slot.init.lock();
        if let Some(active) = slot.active.get() {
            return Ok(active);
        }
        *slot.building.lock() = Some(thread::current().id());
        let building = Building(slot);
        let active = self.build(name)?;
        drop(building);
        let lifetime = active.lifetime;
        let active = slot.active.get_or_init(|| active);
        if let Some(lifetime) = lifetime {
            *slot.timer.lock() = expiry_timer(&self.slots, name, slot, lifetime);
        }
        Ok(active)
    }

    /// Builds the pipeline of `name` in a scope of its own. The scope can end
    /// with the building: handlers hold on to what they resolved from it.
    fn build(&self, name: &str) -> Result<ActiveHandler> {
        let options = self.options.get(name)?;
        let scope = self.scope_factory.create_scope()?;
        let services = scope.service_provider();
        let mut builder = HttpMessageHandlerBuilder::new(name, services, options.handler_lifetime())?;
        configure(&self.filters, &options, &mut builder)?;
        // Resolved here and not with the factory, because a logger provider
        // may itself need the factory.
        let logger = services.get_required_service::<dyn ILoggerFactory>()?.create_logger(LOG_CATEGORY);
        let lifetime = options.handler_lifetime();
        let lifetime = if lifetime == Timeout::INFINITE_TIME_SPAN { None } else { Some(Duration::try_from(lifetime)?) };
        Ok(ActiveHandler { handler: builder.build(), created: Instant::now(), lifetime, logger })
    }
}

/// Runs the first filter around the rest of them, and the client's own
/// actions innermost.
fn configure(
    filters: &[Arc<dyn IHttpMessageHandlerBuilderFilter>],
    options: &HttpClientFactoryOptions,
    builder: &mut HttpMessageHandlerBuilder<'_>,
) -> Result<()> {
    match filters.split_first() {
        Some((filter, rest)) => filter.configure(builder, &|builder| configure(rest, options, builder)),
        None => {
            let actions = options.http_message_handler_builder_actions.iter();
            actions.chain(&options.logging_builder_actions).try_for_each(|action| action(builder))
        }
    }
}

/// Stops giving out the pipeline in `slot`. It goes away with the last
/// client that uses it.
fn expire(slots: &Slots, name: &str, slot: &Arc<Slot>) {
    let removed = {
        let mut slots = slots.write();
        match slots.get(name) {
            Some(current) if Arc::ptr_eq(current, slot) => slots.remove(name),
            _ => None,
        }
    };
    let Some(active) = removed.as_ref().and_then(|slot| slot.active.get()) else { return };
    let lifetime = TimeSpan::from(active.lifetime.unwrap_or_default()).total_milliseconds();
    log_debug!(
        active.logger,
        event_id = HANDLER_EXPIRED,
        "HttpMessageHandler expired after {HandlerLifetime}ms for client '{ClientName}'",
        lifetime,
        name
    );
}

/// `None` for a lifetime longer than a timer can wait (49 days); the check
/// in `active_handler` covers those, as it does when the runtime that the
/// timer runs on has ended.
fn expiry_timer(slots: &Arc<Slots>, name: &str, slot: &Arc<Slot>, lifetime: Duration) -> Option<Timer> {
    let (slots, slot, name): (Weak<Slots>, Weak<Slot>, _) =
        (Arc::downgrade(slots), Arc::downgrade(slot), name.to_owned());
    Timer::new(
        move || {
            if let (Some(slots), Some(slot)) = (slots.upgrade(), slot.upgrade()) {
                expire(&slots, &name, &slot);
            }
        },
        lifetime,
        Timeout::INFINITE_TIME_SPAN,
    )
    .ok()
}

impl IHttpMessageHandlerFactory for DefaultHttpClientFactory {
    fn create_handler(&self, name: &str) -> Result<Arc<dyn HttpMessageHandler>> {
        self.active_handler(name)
    }
}

impl IHttpClientFactory for DefaultHttpClientFactory {
    fn create_client(&self, name: &str) -> Result<HttpClient> {
        let mut client = HttpClient::with_shared_handler(self.active_handler(name)?);
        let options = self.options.get(name)?;
        if !options.http_client_actions.is_empty() {
            let services = LazyScope { factory: &*self.scope_factory, scope: OnceLock::new() };
            for action in &options.http_client_actions {
                action(&services, &mut client)?;
            }
        }
        Ok(client)
    }
}

impl fmt::Debug for DefaultHttpClientFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefaultHttpClientFactory")
            .field("active_handlers", &self.slots.read().len())
            .finish_non_exhaustive()
    }
}

/// A scope that is only created when something is resolved from it: most
/// clients are configured without services.
struct LazyScope<'a> {
    factory: &'a dyn IServiceScopeFactory,
    scope: OnceLock<Box<dyn IServiceScope>>,
}

impl LazyScope<'_> {
    fn provider(&self) -> Result<&dyn IServiceProvider> {
        if self.scope.get().is_none() {
            let scope = self.factory.create_scope()?;
            let _ = self.scope.set(scope);
        }
        Ok(self.scope.get().expect("just set").service_provider())
    }
}

impl IServiceProvider for LazyScope<'_> {
    fn resolve(&self, id: &ServiceIdentifier) -> Result<Option<Cow<'_, ServiceInstance>>> {
        self.provider()?.resolve(id)
    }

    fn resolve_all(&self, id: &ServiceIdentifier) -> Result<Vec<ServiceInstance>> {
        self.provider()?.resolve_all(id)
    }

    fn is_service(&self, id: &ServiceIdentifier) -> bool {
        self.provider().is_ok_and(|provider| provider.is_service(id))
    }
}
