//! `IHostedService`, `IHostedLifecycleService` and `AddHostedService`.

use crate::BackgroundServiceBase;
use rustnet_extensions_dependency_injection_abstractions::{
    IServiceProvider, Injectable, ServiceCollection, ServiceDescriptor, ServiceLifetime,
};
use rustnet_system::Result;
use rustnet_threading::CancellationToken;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// The `Task` returned by the async hosting methods: a boxed `Send` future
/// that completes with `Ok(())` or the exception the operation threw.
///
/// Hosted services and host lifetimes return `HostingFuture<'static>`;
/// extension methods that borrow the host return `HostingFuture<'_>`.
pub type HostingFuture<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

/// `IHostedService`: an object whose start and stop the host manages.
///
/// The host starts hosted services in registration order when it starts,
/// and stops them in reverse order when it stops. Register them with
/// [`add_hosted_service`](ServiceCollectionHostedServiceExtensions::add_hosted_service).
///
/// For a long-running loop, implement [`BackgroundService`](crate::BackgroundService)
/// instead, which provides this trait.
pub trait IHostedService: Send + Sync + 'static {
    /// `StartAsync(cancellationToken)`: triggered when the host is ready to
    /// start the service. `cancellation_token` is canceled if startup is
    /// aborted (the host is stopped or its `StartupTimeout` elapses).
    fn start_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static>;

    /// `StopAsync(cancellationToken)`: triggered when the host is
    /// performing a graceful shutdown. `cancellation_token` is canceled when
    /// the shutdown should no longer be graceful (`HostOptions.ShutdownTimeout`).
    fn stop_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static>;

    /// The `service as IHostedLifecycleService` check the host performs.
    /// Implementers of [`IHostedLifecycleService`] override it to return
    /// `Some(self)`; everything else keeps the default `None`.
    fn as_lifecycle_service(self: Arc<Self>) -> Option<Arc<dyn IHostedLifecycleService>> {
        None
    }

    /// The `service as BackgroundService` check the host performs to watch
    /// `ExecuteTask` for failures. Provided for [`BackgroundService`](crate::BackgroundService)
    /// types; leave the default `None` everywhere else.
    fn as_background_service(&self) -> Option<&BackgroundServiceBase> {
        None
    }
}

/// `IHostedLifecycleService`: a hosted service that also wants to run code
/// just before and after the host starts and stops it.
///
/// Implement it alongside [`IHostedService`] and override
/// [`IHostedService::as_lifecycle_service`] to return `Some(self)`, which is
/// how the host discovers it (the Rust form of `service is IHostedLifecycleService`):
///
/// ```
/// use rustnet_extensions_hosting_abstractions::*;
/// use rustnet_threading::CancellationToken;
/// use std::sync::Arc;
///
/// struct Migrator;
///
/// impl IHostedService for Migrator {
///     fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> { Box::pin(async { Ok(()) }) }
///     fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> { Box::pin(async { Ok(()) }) }
///     fn as_lifecycle_service(self: Arc<Self>) -> Option<Arc<dyn IHostedLifecycleService>> { Some(self) }
/// }
///
/// impl IHostedLifecycleService for Migrator {
///     fn starting_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
///         Box::pin(async { /* migrate the database before anything starts */ Ok(()) })
///     }
/// }
/// ```
///
/// Every method defaults to doing nothing, so implement only the ones you need.
pub trait IHostedLifecycleService: IHostedService {
    /// `StartingAsync`: runs before any hosted service's `StartAsync`.
    fn starting_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        let _ = cancellation_token;
        Box::pin(std::future::ready(Ok(())))
    }

    /// `StartedAsync`: runs after every hosted service's `StartAsync`, before
    /// `ApplicationStarted` fires.
    fn started_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        let _ = cancellation_token;
        Box::pin(std::future::ready(Ok(())))
    }

    /// `StoppingAsync`: runs before any hosted service's `StopAsync`.
    fn stopping_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        let _ = cancellation_token;
        Box::pin(std::future::ready(Ok(())))
    }

    /// `StoppedAsync`: runs after every hosted service's `StopAsync`, before
    /// `ApplicationStopped` fires.
    fn stopped_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        let _ = cancellation_token;
        Box::pin(std::future::ready(Ok(())))
    }
}

/// `ServiceCollectionHostedServiceExtensions`: `services.AddHostedService<T>()`.
pub trait ServiceCollectionHostedServiceExtensions {
    /// `AddHostedService<THostedService>()`: registers `T` as a singleton
    /// `dyn IHostedService`, constructed through [`Injectable`]
    /// (`#[derive(Injectable)]`). Adding the same type twice registers it
    /// once, like .NET's `TryAddEnumerable`.
    fn add_hosted_service<T: IHostedService + Injectable>(&mut self) -> &mut Self;

    /// `AddHostedService<THostedService>(sp => ...)`: registers a hosted
    /// service built by `factory`, for example one that is also registered
    /// as a singleton under its own type:
    ///
    /// ```
    /// use rustnet_extensions_dependency_injection_abstractions::*;
    /// use rustnet_extensions_hosting_abstractions::*;
    /// # use rustnet_threading::CancellationToken;
    /// # use std::sync::Arc;
    /// #[derive(Injectable)]
    /// struct Poller;
    /// # impl IHostedService for Poller {
    /// #     fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> { Box::pin(async { Ok(()) }) }
    /// #     fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> { Box::pin(async { Ok(()) }) }
    /// # }
    ///
    /// let mut services = ServiceCollection::new();
    /// services
    ///     .add_singleton::<Poller, Poller>()
    ///     .add_hosted_service_factory(|sp| sp.get_required_service::<Poller>());
    /// ```
    ///
    /// Unlike the type form, every call adds a registration: a factory's
    /// implementation type is not known, so duplicates cannot be detected.
    fn add_hosted_service_factory<T, F>(&mut self, factory: F) -> &mut Self
    where
        T: IHostedService,
        F: Fn(&dyn IServiceProvider) -> Result<Arc<T>> + Send + Sync + 'static;
}

fn as_hosted_service<T: IHostedService>(service: Arc<T>) -> Arc<dyn IHostedService> {
    service
}

impl ServiceCollectionHostedServiceExtensions for ServiceCollection {
    fn add_hosted_service<T: IHostedService + Injectable>(&mut self) -> &mut Self {
        let descriptor = ServiceDescriptor::describe_with_cast::<dyn IHostedService, T>(
            ServiceLifetime::Singleton,
            None,
            as_hosted_service::<T>,
        );
        self.try_add_enumerable(descriptor).expect("type registrations always have an implementation type")
    }

    fn add_hosted_service_factory<T, F>(&mut self, factory: F) -> &mut Self
    where
        T: IHostedService,
        F: Fn(&dyn IServiceProvider) -> Result<Arc<T>> + Send + Sync + 'static,
    {
        self.add_singleton_factory::<dyn IHostedService, _>(move |sp| Ok(as_hosted_service(factory(sp)?)))
    }
}
