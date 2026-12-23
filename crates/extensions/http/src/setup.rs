//! How the builder's calls reach `HttpClientFactoryOptions`.

use std::sync::Arc;

use rustnet_extensions_dependency_injection_abstractions::{ServiceCollection, ServiceProviderExt};
use rustnet_extensions_options::{IConfigureOptions, Options};
use rustnet_system::Result;

use crate::HttpClientFactoryOptions;
use crate::typed::{TypedClientBinding, validate_bindings};

type Action = Box<dyn Fn(&mut HttpClientFactoryOptions) -> Result<()> + Send + Sync>;

/// Configures the clients of one name.
pub(crate) struct ClientSetup {
    name: String,
    action: Action,
}

impl ClientSetup {
    pub(crate) fn register(
        services: &mut ServiceCollection,
        name: String,
        action: impl Fn(&mut HttpClientFactoryOptions) -> Result<()> + Send + Sync + 'static,
    ) {
        let setup = ClientSetup { name, action: Box::new(action) };
        services.add_singleton_instance::<dyn IConfigureOptions<HttpClientFactoryOptions>>(Arc::new(setup));
    }
}

impl IConfigureOptions<HttpClientFactoryOptions> for ClientSetup {
    fn configure(&self, options: &mut HttpClientFactoryOptions) -> Result<()> {
        self.configure_named(Options::DEFAULT_NAME, options)
    }

    fn configure_named(&self, name: &str, options: &mut HttpClientFactoryOptions) -> Result<()> {
        if self.name == name { (self.action)(options) } else { Ok(()) }
    }
}

/// Configures the clients of every name. These are not registered as
/// options setups themselves, since they must run before those of the names
/// even when they are registered later.
pub(crate) struct DefaultsSetup(Action);

impl DefaultsSetup {
    pub(crate) fn register(
        services: &mut ServiceCollection,
        action: impl Fn(&mut HttpClientFactoryOptions) -> Result<()> + Send + Sync + 'static,
    ) {
        services.add_singleton_instance(Arc::new(DefaultsSetup(Box::new(action))));
    }
}

/// Runs the [`DefaultsSetup`]s. Registered with the factory, ahead of any
/// [`ClientSetup`].
struct ApplyDefaults {
    defaults: Vec<Arc<DefaultsSetup>>,
    bindings: Vec<Arc<TypedClientBinding>>,
}

pub(crate) fn register_defaults(services: &mut ServiceCollection) {
    services.add_transient_factory::<dyn IConfigureOptions<HttpClientFactoryOptions>, _>(|services| {
        Ok(Arc::new(ApplyDefaults { defaults: services.get_services()?, bindings: services.get_services()? }))
    });
}

impl IConfigureOptions<HttpClientFactoryOptions> for ApplyDefaults {
    fn configure(&self, options: &mut HttpClientFactoryOptions) -> Result<()> {
        self.configure_named(Options::DEFAULT_NAME, options)
    }

    fn configure_named(&self, name: &str, options: &mut HttpClientFactoryOptions) -> Result<()> {
        validate_bindings(&self.bindings, name)?;
        self.defaults.iter().try_for_each(|setup| (setup.0)(options))
    }
}
