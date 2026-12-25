//! `AddHealthChecks` and `IHealthChecksBuilder`.

use crate::publisher::HealthCheckPublisherHostedService;
use crate::service::DefaultHealthCheckService;
use crate::{
    HealthCheckPublisherOptions, HealthCheckRegistration, HealthCheckResult, HealthCheckService,
    HealthCheckServiceOptions, IHealthCheck,
};
use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection};
use rustnet_extensions_hosting_abstractions::ServiceCollectionHostedServiceExtensions;
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_system::Result;
use rustnet_threading::CancellationToken;
use std::fmt;
use std::future::Future;
use std::sync::Arc;

/// `HealthCheckServiceCollectionExtensions`
pub trait HealthCheckServiceCollectionExtensions {
    /// `AddHealthChecks()`: registers the [`HealthCheckService`] and
    /// returns a builder for adding checks. Can be called again to add more.
    fn add_health_checks(&mut self) -> HealthChecksBuilder<'_>;
}

/// Marks a collection that has the options, whose validation must not repeat.
struct Added;

impl HealthCheckServiceCollectionExtensions for ServiceCollection {
    fn add_health_checks(&mut self) -> HealthChecksBuilder<'_> {
        if !self.contains::<Added>() {
            self.add_singleton_instance(Arc::new(Added));
            self.add_options::<HealthCheckServiceOptions>();
            self.add_options::<HealthCheckPublisherOptions>()
                .validate_with_message(
                    HealthCheckPublisherOptions::is_valid,
                    "The delay of HealthCheckPublisherOptions must not be negative, its period must be at least one \
                     second, its timeout must be greater than zero, and none may be over 49 days.",
                )
                .validate_on_start();
        }
        self.try_add_singleton_factory::<dyn HealthCheckService, _>(|services| {
            Ok(Arc::new(DefaultHealthCheckService::from_services(services)?))
        });
        self.add_hosted_service::<HealthCheckPublisherHostedService>();
        HealthChecksBuilder { services: self }
    }
}

/// `IHealthChecksBuilder`: adds checks. Their names must differ, ignoring
/// case.
pub struct HealthChecksBuilder<'a> {
    services: &'a mut ServiceCollection,
}

impl HealthChecksBuilder<'_> {
    /// `Services`
    pub fn services(&mut self) -> &mut ServiceCollection {
        self.services
    }

    /// `Add(registration)`: adds a check with tags, a timeout or a failure
    /// status of its own.
    #[allow(clippy::should_implement_trait)] // .NET's name; not an addition
    pub fn add(self, registration: HealthCheckRegistration) -> Self {
        let registration = Arc::new(registration);
        self.services.configure::<HealthCheckServiceOptions>(move |options| {
            options.registrations.push(registration.clone());
        });
        self
    }

    /// `AddCheck(name, () => ...)`
    pub fn add_check<F>(self, name: impl Into<String>, check: F) -> Self
    where
        F: Fn() -> HealthCheckResult + Send + Sync + 'static,
    {
        self.add(HealthCheckRegistration::with_function(name, check))
    }

    /// `AddAsyncCheck(name, async cancellationToken => ...)`
    pub fn add_async_check<F, Fut>(self, name: impl Into<String>, check: F) -> Self
    where
        F: Fn(CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HealthCheckResult>> + Send + 'static,
    {
        self.add(HealthCheckRegistration::with_async_function(name, check))
    }

    /// `AddCheck<T>(name)`: a check with its dependencies injected.
    pub fn add_check_typed<T: IHealthCheck + Injectable>(self, name: impl Into<String>) -> Self {
        self.add(HealthCheckRegistration::new::<T>(name))
    }

    /// `AddCheck(name, instance)`
    pub fn add_check_instance<T: IHealthCheck>(self, name: impl Into<String>, instance: Arc<T>) -> Self {
        self.add(HealthCheckRegistration::with_instance(name, instance))
    }
}

impl fmt::Debug for HealthChecksBuilder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HealthChecksBuilder")
    }
}
