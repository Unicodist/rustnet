//! `OptionsServiceCollectionExtensions`.

use crate::{
    ConfigureNamedOptions, IConfigureOptions, IOptions, IOptionsChangeTokenSource, IOptionsFactory, IOptionsMonitor,
    IOptionsMonitorCache, IOptionsSnapshot, IPostConfigureOptions, IValidateOptions, Options, OptionsBuilder,
    OptionsCache, OptionsFactory, OptionsManager, OptionsMonitor, PostConfigureOptions, UnnamedOptionsManager,
};
use rustnet_extensions_dependency_injection_abstractions::{
    Injectable, ServiceCast, ServiceCollection, ServiceProviderExt,
};
use std::sync::Arc;

/// `OptionsServiceCollectionExtensions`: registers options on a
/// [`ServiceCollection`]. Bring the trait into scope to get the methods.
///
/// Every method first registers the options services for `T`
/// (`dyn IOptions<T>` singleton, `dyn IOptionsSnapshot<T>` scoped,
/// `dyn IOptionsMonitor<T>` singleton, `dyn IOptionsFactory<T>` transient,
/// `dyn IOptionsMonitorCache<T>` singleton), each only if not registered
/// yet, as .NET's `AddOptions()` does. Rust has no open generics, so this
/// happens per options type rather than once.
///
/// ```
/// use rustnet_extensions_dependency_injection::*;
/// use rustnet_extensions_options::*;
///
/// #[derive(Default, Debug)]
/// struct CacheOptions { size: usize, sliding: bool }
///
/// let mut services = ServiceCollection::new();
/// services
///     .configure::<CacheOptions>(|o| o.size = 100)
///     .configure_named::<CacheOptions>("hot", |o| o.size = 10)
///     .configure_all::<CacheOptions>(|o| o.sliding = true);
///
/// let provider = services.build_service_provider()?;
/// let scope = provider.create_scope();
/// let snapshot = scope.get_required_service::<dyn IOptionsSnapshot<CacheOptions>>()?;
/// assert_eq!(snapshot.value()?.size, 100);
/// assert_eq!(snapshot.get("hot")?.size, 10);
/// assert!(snapshot.get("hot")?.sliding);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub trait OptionsServiceCollectionExtensions {
    /// `AddOptions<TOptions>()`: registers the options services for `T` and
    /// returns a builder for the default-named instance.
    fn add_options<T: Default + Send + Sync + 'static>(&mut self) -> OptionsBuilder<'_, T>;

    /// `AddOptions<TOptions>(name)`: a builder for a named instance.
    fn add_options_named<T: Default + Send + Sync + 'static>(
        &mut self,
        name: impl Into<String>,
    ) -> OptionsBuilder<'_, T>;

    /// `Configure<TOptions>(Action<TOptions>)`: configures the default instance.
    fn configure<T: Default + Send + Sync + 'static>(
        &mut self,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self;

    /// `Configure<TOptions>(name, Action<TOptions>)`
    fn configure_named<T: Default + Send + Sync + 'static>(
        &mut self,
        name: impl Into<String>,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self;

    /// `ConfigureAll<TOptions>(Action<TOptions>)`: configures every named instance.
    fn configure_all<T: Default + Send + Sync + 'static>(
        &mut self,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self;

    /// `PostConfigure<TOptions>(Action<TOptions>)`
    fn post_configure<T: Default + Send + Sync + 'static>(
        &mut self,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self;

    /// `PostConfigure<TOptions>(name, Action<TOptions>)`
    fn post_configure_named<T: Default + Send + Sync + 'static>(
        &mut self,
        name: impl Into<String>,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self;

    /// `PostConfigureAll<TOptions>(Action<TOptions>)`
    fn post_configure_all<T: Default + Send + Sync + 'static>(
        &mut self,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self;

    /// `ConfigureOptions<TConfigureOptions>()`: registers an injectable
    /// type implementing [`IConfigureOptions<T>`] (as a transient, like .NET).
    /// Declare the cast with `#[injectable(implements(dyn IConfigureOptions<T>))]`.
    fn configure_options<T, C>(&mut self) -> &mut Self
    where
        T: Default + Send + Sync + 'static,
        C: Injectable + ServiceCast<dyn IConfigureOptions<T>>;
}

/// Registers the five options services for `T`, each only if missing.
fn add_options_services<T: Default + Send + Sync + 'static>(services: &mut ServiceCollection) {
    services
        .try_add_singleton_factory::<dyn IOptions<T>, _>(|sp| {
            let options: Arc<dyn IOptions<T>> = Arc::new(UnnamedOptionsManager::new(sp.get_required_service()?));
            Ok(options)
        })
        .try_add_scoped_factory::<dyn IOptionsSnapshot<T>, _>(|sp| {
            let options: Arc<dyn IOptionsSnapshot<T>> = Arc::new(OptionsManager::new(sp.get_required_service()?));
            Ok(options)
        })
        .try_add_singleton_factory::<dyn IOptionsMonitor<T>, _>(|sp| {
            let monitor: Arc<dyn IOptionsMonitor<T>> = Arc::new(OptionsMonitor::new(
                sp.get_required_service()?,
                sp.get_services::<dyn IOptionsChangeTokenSource<T>>()?,
                sp.get_required_service()?,
            ));
            Ok(monitor)
        })
        .try_add_transient_factory::<dyn IOptionsFactory<T>, _>(|sp| {
            let factory: Arc<dyn IOptionsFactory<T>> = Arc::new(OptionsFactory::new(
                sp.get_services::<dyn IConfigureOptions<T>>()?,
                sp.get_services::<dyn IPostConfigureOptions<T>>()?,
                sp.get_services::<dyn IValidateOptions<T>>()?,
            ));
            Ok(factory)
        })
        .try_add_singleton_factory::<dyn IOptionsMonitorCache<T>, _>(|_| {
            let cache: Arc<dyn IOptionsMonitorCache<T>> = Arc::new(OptionsCache::<T>::new());
            Ok(cache)
        });
}

impl OptionsServiceCollectionExtensions for ServiceCollection {
    fn add_options<T: Default + Send + Sync + 'static>(&mut self) -> OptionsBuilder<'_, T> {
        self.add_options_named(Options::DEFAULT_NAME)
    }

    fn add_options_named<T: Default + Send + Sync + 'static>(
        &mut self,
        name: impl Into<String>,
    ) -> OptionsBuilder<'_, T> {
        add_options_services::<T>(self);
        OptionsBuilder::new(self, name)
    }

    fn configure<T: Default + Send + Sync + 'static>(
        &mut self,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self {
        self.configure_named(Options::DEFAULT_NAME, configure)
    }

    fn configure_named<T: Default + Send + Sync + 'static>(
        &mut self,
        name: impl Into<String>,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self {
        add_options_services::<T>(self);
        let setup: Arc<dyn IConfigureOptions<T>> = Arc::new(ConfigureNamedOptions::new(Some(name.into()), configure));
        self.add_singleton_instance(setup)
    }

    fn configure_all<T: Default + Send + Sync + 'static>(
        &mut self,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self {
        add_options_services::<T>(self);
        let setup: Arc<dyn IConfigureOptions<T>> = Arc::new(ConfigureNamedOptions::new(None, configure));
        self.add_singleton_instance(setup)
    }

    fn post_configure<T: Default + Send + Sync + 'static>(
        &mut self,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self {
        self.post_configure_named(Options::DEFAULT_NAME, configure)
    }

    fn post_configure_named<T: Default + Send + Sync + 'static>(
        &mut self,
        name: impl Into<String>,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self {
        add_options_services::<T>(self);
        let post: Arc<dyn IPostConfigureOptions<T>> = Arc::new(PostConfigureOptions::new(Some(name.into()), configure));
        self.add_singleton_instance(post)
    }

    fn post_configure_all<T: Default + Send + Sync + 'static>(
        &mut self,
        configure: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> &mut Self {
        add_options_services::<T>(self);
        let post: Arc<dyn IPostConfigureOptions<T>> = Arc::new(PostConfigureOptions::new(None, configure));
        self.add_singleton_instance(post)
    }

    fn configure_options<T, C>(&mut self) -> &mut Self
    where
        T: Default + Send + Sync + 'static,
        C: Injectable + ServiceCast<dyn IConfigureOptions<T>>,
    {
        add_options_services::<T>(self);
        self.add_transient::<dyn IConfigureOptions<T>, C>()
    }
}
