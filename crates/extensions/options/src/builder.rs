//! `OptionsBuilder<TOptions>`.

use crate::{
    ConfigureNamedOptions, IConfigureOptions, IOptionsMonitor, IPostConfigureOptions, IStartupValidator,
    IValidateOptions, OptionsServiceCollectionExtensions, PostConfigureOptions, StartupValidator,
    StartupValidatorOptions, ValidateOptions,
};
use rustnet_extensions_dependency_injection_abstractions::{
    FromServiceProvider, ServiceCollection, ServiceProviderExt,
};
use std::any::TypeId;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

/// The message of a failed [`OptionsBuilder::validate`] without a message.
pub const DEFAULT_VALIDATION_FAILURE_MESSAGE: &str = "A validation error has occurred.";

/// `OptionsBuilder<TOptions>`: configures one named options instance.
/// Returned by [`add_options`](OptionsServiceCollectionExtensions::add_options).
///
/// ```
/// use rustnet_extensions_dependency_injection::*;
/// use rustnet_extensions_options::*;
/// use std::sync::Arc;
///
/// #[derive(Default)]
/// struct SmtpOptions { host: String, port: u16 }
///
/// let mut services = ServiceCollection::new();
/// services
///     .add_options::<SmtpOptions>()
///     .configure(|o| o.host = "smtp.example.com".into())
///     .post_configure(|o| if o.port == 0 { o.port = 587 })
///     .validate_with_message(|o| !o.host.is_empty(), "Host is required.");
///
/// let provider = services.build_service_provider()?;
/// let options = provider.get_required_service::<dyn IOptions<SmtpOptions>>()?.value()?;
/// assert_eq!((options.host.as_str(), options.port), ("smtp.example.com", 587));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct OptionsBuilder<'a, T> {
    services: &'a mut ServiceCollection,
    name: String,
    _options: PhantomData<fn() -> T>,
}

impl<'a, T: Default + Send + Sync + 'static> OptionsBuilder<'a, T> {
    /// `new OptionsBuilder<TOptions>(services, name)`. Prefer
    /// [`add_options`](OptionsServiceCollectionExtensions::add_options),
    /// which also registers the options services.
    pub fn new(services: &'a mut ServiceCollection, name: impl Into<String>) -> Self {
        Self { services, name: name.into(), _options: PhantomData }
    }

    /// `Name`
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `Services`
    pub fn services(&mut self) -> &mut ServiceCollection {
        self.services
    }

    fn named(&self) -> Option<String> {
        Some(self.name.clone())
    }

    /// `Configure(Action<TOptions>)`
    pub fn configure<F>(self, configure: F) -> Self
    where
        F: Fn(&mut T) + Send + Sync + 'static,
    {
        let setup: Arc<dyn IConfigureOptions<T>> = Arc::new(ConfigureNamedOptions::new(self.named(), configure));
        self.services.add_singleton_instance(setup);
        self
    }

    /// `Configure<TDep...>(Action<TOptions, TDep...>)`: configures with
    /// services resolved from the provider. `D` is `Arc<S>`,
    /// `Option<Arc<S>>`, `Vec<Arc<S>>` or a tuple of those:
    ///
    /// ```
    /// # use rustnet_extensions_dependency_injection::*;
    /// # use rustnet_extensions_options::*;
    /// # use std::sync::Arc;
    /// #[derive(Default)]
    /// struct Paths { root: String }
    /// struct Environment { content_root: String }
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_singleton_instance(Arc::new(Environment { content_root: "/srv".into() }));
    /// services
    ///     .add_options::<Paths>()
    ///     .configure_with_services(|o, env: &Arc<Environment>| o.root = env.content_root.clone());
    /// let provider = services.build_service_provider()?;
    /// assert_eq!(provider.get_required_service::<dyn IOptions<Paths>>()?.value()?.root, "/srv");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn configure_with_services<D, F>(self, configure: F) -> Self
    where
        D: FromServiceProvider,
        F: Fn(&mut T, &D) + Send + Sync + 'static,
    {
        let name = self.named();
        let configure = Arc::new(configure);
        self.services.add_transient_factory::<dyn IConfigureOptions<T>, _>(move |sp| {
            let deps = D::from_service_provider(sp)?;
            let configure = configure.clone();
            let setup: Arc<dyn IConfigureOptions<T>> =
                Arc::new(ConfigureNamedOptions::new(name.clone(), move |o: &mut T| configure(o, &deps)));
            Ok(setup)
        });
        self
    }

    /// `PostConfigure(Action<TOptions>)`
    pub fn post_configure<F>(self, configure: F) -> Self
    where
        F: Fn(&mut T) + Send + Sync + 'static,
    {
        let post: Arc<dyn IPostConfigureOptions<T>> = Arc::new(PostConfigureOptions::new(self.named(), configure));
        self.services.add_singleton_instance(post);
        self
    }

    /// `PostConfigure<TDep...>(Action<TOptions, TDep...>)`
    pub fn post_configure_with_services<D, F>(self, configure: F) -> Self
    where
        D: FromServiceProvider,
        F: Fn(&mut T, &D) + Send + Sync + 'static,
    {
        let name = self.named();
        let configure = Arc::new(configure);
        self.services.add_transient_factory::<dyn IPostConfigureOptions<T>, _>(move |sp| {
            let deps = D::from_service_provider(sp)?;
            let configure = configure.clone();
            let post: Arc<dyn IPostConfigureOptions<T>> =
                Arc::new(PostConfigureOptions::new(name.clone(), move |o: &mut T| configure(o, &deps)));
            Ok(post)
        });
        self
    }

    /// `Validate(Func<TOptions, bool>)`: fails with
    /// [`DEFAULT_VALIDATION_FAILURE_MESSAGE`].
    pub fn validate<F>(self, validation: F) -> Self
    where
        F: Fn(&T) -> bool + Send + Sync + 'static,
    {
        self.validate_with_message(validation, DEFAULT_VALIDATION_FAILURE_MESSAGE)
    }

    /// `Validate(Func<TOptions, bool>, failureMessage)`
    pub fn validate_with_message<F>(self, validation: F, failure_message: impl Into<String>) -> Self
    where
        F: Fn(&T) -> bool + Send + Sync + 'static,
    {
        let validate: Arc<dyn IValidateOptions<T>> =
            Arc::new(ValidateOptions::new(self.named(), validation, failure_message));
        self.services.add_singleton_instance(validate);
        self
    }

    /// `Validate<TDep...>(Func<TOptions, TDep..., bool>)`
    pub fn validate_with_services<D, F>(self, validation: F) -> Self
    where
        D: FromServiceProvider,
        F: Fn(&T, &D) -> bool + Send + Sync + 'static,
    {
        self.validate_with_services_and_message(validation, DEFAULT_VALIDATION_FAILURE_MESSAGE)
    }

    /// `Validate<TDep...>(Func<TOptions, TDep..., bool>, failureMessage)`
    pub fn validate_with_services_and_message<D, F>(self, validation: F, failure_message: impl Into<String>) -> Self
    where
        D: FromServiceProvider,
        F: Fn(&T, &D) -> bool + Send + Sync + 'static,
    {
        let name = self.named();
        let validation = Arc::new(validation);
        let failure_message = failure_message.into();
        self.services.add_transient_factory::<dyn IValidateOptions<T>, _>(move |sp| {
            let deps = D::from_service_provider(sp)?;
            let validation = validation.clone();
            let validate: Arc<dyn IValidateOptions<T>> = Arc::new(ValidateOptions::new(
                name.clone(),
                move |o: &T| validation(o, &deps),
                failure_message.clone(),
            ));
            Ok(validate)
        });
        self
    }

    /// `ValidateOnStart()`: validates this instance when the host starts
    /// (through [`IStartupValidator`]) instead of on first use, so bad
    /// configuration stops the app immediately.
    ///
    /// ```
    /// # use rustnet_extensions_dependency_injection::*;
    /// # use rustnet_extensions_options::*;
    /// #[derive(Default)]
    /// struct Limits { max: u32 }
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_options::<Limits>().validate_with_message(|l| l.max > 0, "Max must be positive.").validate_on_start();
    /// let provider = services.build_service_provider()?;
    /// let err = provider.get_required_service::<dyn IStartupValidator>()?.validate().unwrap_err();
    /// assert_eq!(err.message(), "Max must be positive.");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn validate_on_start(self) -> Self {
        self.services.try_add_transient_factory::<dyn IStartupValidator, _>(|sp| {
            let validator: Arc<dyn IStartupValidator> = Arc::new(StartupValidator::new(sp.get_required_service()?));
            Ok(validator)
        });
        let name = self.name.clone();
        self.services.add_options::<StartupValidatorOptions>().configure_with_services(
            move |vo, monitor: &Arc<dyn IOptionsMonitor<T>>| {
                let (monitor, name) = (monitor.clone(), name.clone());
                vo.insert(TypeId::of::<T>(), name.clone(), Arc::new(move || monitor.get(&name).map(|_| ())));
            },
        );
        self
    }
}

impl<T> fmt::Debug for OptionsBuilder<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OptionsBuilder").field("name", &self.name).finish_non_exhaustive()
    }
}
