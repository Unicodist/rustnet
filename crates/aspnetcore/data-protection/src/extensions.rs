//! `AddDataProtection()`, and providers without a container.

use crate::key_manager::{Clock, braced};
use crate::key_ring::KeyRingProvider;
use crate::protector::KeyRingBasedDataProtectionProvider;
use crate::repository::EphemeralXmlRepository;
use crate::{
    AuthenticatedEncryptorConfiguration, FileSystemXmlRepository, IDataProtectionProvider, IDataProtector,
    IXmlRepository, KeyManagementOptions, XmlKeyManager,
};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceCollection, ServiceProviderExt};
use rustnet_extensions_hosting_abstractions::{
    HostingFuture, IHostEnvironment, IHostedService, ServiceCollectionHostedServiceExtensions,
};
use rustnet_extensions_logging_abstractions::{
    ILogger, ILoggerFactory, NullLoggerFactory, log_error, log_information, log_warning,
};
use rustnet_extensions_options::{IOptions, OptionsServiceCollectionExtensions};
use rustnet_system::{DateTimeOffset, Exception, Result, TimeSpan};
use rustnet_threading::CancellationToken;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

const CATEGORY: &str = "Microsoft.AspNetCore.DataProtection";

/// `DataProtectionOptions`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataProtectionOptions {
    /// `ApplicationDiscriminator`: keeps the data of applications apart that
    /// share keys. By default the content root path. See
    /// [`DataProtectionBuilder::set_application_name`].
    pub application_discriminator: Option<String>,
}

/// `DataProtectionServiceCollectionExtensions`
pub trait DataProtectionServiceCollectionExtensions {
    /// `AddDataProtection()`: registers
    /// [`dyn IDataProtectionProvider`](IDataProtectionProvider) and
    /// [`XmlKeyManager`].
    fn add_data_protection(&mut self) -> DataProtectionBuilder<'_>;

    /// `AddDataProtection(options => ...)`
    fn add_data_protection_with(
        &mut self,
        configure: impl Fn(&mut DataProtectionOptions) + Send + Sync + 'static,
    ) -> DataProtectionBuilder<'_>;
}

impl DataProtectionServiceCollectionExtensions for ServiceCollection {
    fn add_data_protection(&mut self) -> DataProtectionBuilder<'_> {
        if !self.contains::<XmlKeyManager>() {
            self.add_options::<DataProtectionOptions>();
            self.add_options::<KeyManagementOptions>();
            self.add_singleton_factory::<XmlKeyManager, _>(|services| {
                let options = services.get_required_service::<dyn IOptions<KeyManagementOptions>>()?.value()?;
                Ok(Arc::new(key_manager(&options, &*loggers(services)?, system_clock())?))
            });
            self.add_singleton_factory::<KeyRingProvider, _>(|services| {
                let options = services.get_required_service::<dyn IOptions<KeyManagementOptions>>()?.value()?;
                let manager = services.get_required_service::<XmlKeyManager>()?;
                Ok(Arc::new(key_ring(manager, &options, &*loggers(services)?, system_clock())))
            });
            self.try_add_singleton_factory::<dyn IDataProtectionProvider, _>(|services| {
                let options = services.get_required_service::<dyn IOptions<DataProtectionOptions>>()?.value()?;
                let application = match &options.application_discriminator {
                    Some(name) => Some(name.clone()),
                    None => services
                        .get_service::<dyn IHostEnvironment>()?
                        .map(|environment| environment.content_root_path().to_string_lossy().into_owned()),
                };
                let keys = services.get_required_service::<KeyRingProvider>()?;
                Ok(Arc::new(provider(keys, &*loggers(services)?, application.as_deref())))
            });
            self.add_hosted_service_factory::<DataProtectionHostedService, _>(|services| {
                Ok(Arc::new(DataProtectionHostedService {
                    // Not for a provider that has other keys.
                    keys: services.get_service::<KeyRingProvider>()?,
                    logger: loggers(services)?
                        .create_logger(&format!("{CATEGORY}.Internal.DataProtectionHostedService")),
                }))
            });
        }
        DataProtectionBuilder { services: self }
    }

    fn add_data_protection_with(
        &mut self,
        configure: impl Fn(&mut DataProtectionOptions) + Send + Sync + 'static,
    ) -> DataProtectionBuilder<'_> {
        self.add_data_protection();
        self.configure::<DataProtectionOptions>(configure);
        DataProtectionBuilder { services: self }
    }
}

fn system_clock() -> Clock {
    Arc::new(DateTimeOffset::utc_now)
}

fn loggers(services: &dyn IServiceProvider) -> Result<Arc<dyn ILoggerFactory>> {
    Ok(services.get_service::<dyn ILoggerFactory>()?.unwrap_or_else(|| Arc::new(NullLoggerFactory)))
}

fn key_manager(options: &KeyManagementOptions, loggers: &dyn ILoggerFactory, clock: Clock) -> Result<XmlKeyManager> {
    options.check()?;
    let logger = loggers.create_logger(&format!("{CATEGORY}.KeyManagement.XmlKeyManager"));
    let repository = match &options.xml_repository {
        Some(repository) => repository.clone(),
        None => default_repository(&*logger, loggers),
    };
    Ok(XmlKeyManager::new(repository, options.authenticated_encryptor_configuration, logger, clock))
}

fn default_repository(logger: &dyn ILogger, loggers: &dyn ILoggerFactory) -> Arc<dyn IXmlRepository> {
    let repository = FileSystemXmlRepository::default_key_storage_directory()
        .map(|directory| file_repository(directory, loggers))
        // A service may run as a user without a real home.
        .filter(FileSystemXmlRepository::is_usable);
    let Some(repository) = repository else {
        log_warning!(
            logger,
            event_id = 59,
            "The user has no profile that can be written to. Using an ephemeral key repository. Protected data will be \
             unavailable when application exits."
        );
        return Arc::new(EphemeralXmlRepository::default());
    };
    log_information!(
        logger,
        event_id = 63,
        "User profile is available. Using '{FullName}' as key repository; keys will not be encrypted at rest.",
        repository.directory().display().to_string()
    );
    Arc::new(repository)
}

/// For keys in the user's directory, which must work.
fn user_repository(directory: Option<PathBuf>) -> Result<FileSystemXmlRepository> {
    directory.map(FileSystemXmlRepository::new).filter(FileSystemXmlRepository::is_usable).ok_or_else(|| {
        Exception::invalid_operation(
            "The user has no profile that can be written to. Choose where to keep keys, for example with \
             DataProtectionProvider::create_in.",
        )
    })
}

fn file_repository(directory: PathBuf, loggers: &dyn ILoggerFactory) -> FileSystemXmlRepository {
    let logger = loggers.create_logger(&format!("{CATEGORY}.Repositories.FileSystemXmlRepository"));
    FileSystemXmlRepository::with_logger(directory, logger)
}

fn key_ring(
    manager: Arc<XmlKeyManager>,
    options: &KeyManagementOptions,
    loggers: &dyn ILoggerFactory,
    clock: Clock,
) -> KeyRingProvider {
    let logger = loggers.create_logger(&format!("{CATEGORY}.KeyManagement.KeyRingProvider"));
    KeyRingProvider::new(manager, options.auto_generate_keys, options.new_key_lifetime, logger, clock)
}

fn provider(
    keys: Arc<KeyRingProvider>,
    loggers: &dyn ILoggerFactory,
    application: Option<&str>,
) -> KeyRingBasedDataProtectionProvider {
    let logger = loggers.create_logger(&format!("{CATEGORY}.KeyManagement.KeyRingBasedDataProtector"));
    KeyRingBasedDataProtectionProvider::new(keys, logger, application)
}

/// `IDataProtectionBuilder`
///
/// ```
/// use rustnet_aspnetcore_data_protection::*;
/// use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
/// use rustnet_system::TimeSpan;
///
/// fn configure(services: &mut ServiceCollection) {
///     services
///         .add_data_protection()
///         .set_application_name("shop")
///         .persist_keys_to_file_system("/var/lib/shop/keys")
///         .set_default_key_lifetime(TimeSpan::from_dhms(30, 0, 0, 0));
/// }
/// ```
pub struct DataProtectionBuilder<'a> {
    services: &'a mut ServiceCollection,
}

impl DataProtectionBuilder<'_> {
    /// `Services`
    pub fn services(&mut self) -> &mut ServiceCollection {
        self.services
    }

    /// `AddKeyManagementOptions(options => ...)`
    pub fn add_key_management_options(
        self,
        configure: impl Fn(&mut KeyManagementOptions) + Send + Sync + 'static,
    ) -> Self {
        self.services.configure::<KeyManagementOptions>(configure);
        self
    }

    /// `SetApplicationName(applicationName)`: applications with one name and
    /// the same keys can read each other's data. Without it, two copies of an
    /// application in different directories can't.
    pub fn set_application_name(self, application_name: impl Into<String>) -> Self {
        let name = application_name.into();
        self.services
            .configure::<DataProtectionOptions>(move |options| options.application_discriminator = Some(name.clone()));
        self
    }

    /// `PersistKeysToFileSystem(directory)`: keeps keys as files, in a
    /// directory that all servers of the application share.
    pub fn persist_keys_to_file_system(self, directory: impl Into<PathBuf>) -> Self {
        let directory = directory.into();
        self.services.add_options::<KeyManagementOptions>().configure_with_services(
            move |options, loggers: &Option<Arc<dyn ILoggerFactory>>| {
                let repository = match loggers {
                    Some(loggers) => file_repository(directory.clone(), &**loggers),
                    None => FileSystemXmlRepository::new(directory.clone()),
                };
                options.xml_repository = Some(Arc::new(repository));
            },
        );
        self
    }

    /// Keeps keys in `repository`: `AddKeyManagementOptions(options =>
    /// options.XmlRepository = repository)`.
    pub fn persist_keys_to(self, repository: Arc<dyn IXmlRepository>) -> Self {
        self.add_key_management_options(move |options| options.xml_repository = Some(repository.clone()))
    }

    /// `SetDefaultKeyLifetime(lifetime)`: how long new keys are used. At
    /// least a week, or the application fails to protect.
    pub fn set_default_key_lifetime(self, lifetime: TimeSpan) -> Self {
        self.add_key_management_options(move |options| options.new_key_lifetime = lifetime)
    }

    /// `DisableAutomaticKeyGeneration()`: on servers that only use the keys
    /// another one makes.
    pub fn disable_automatic_key_generation(self) -> Self {
        self.add_key_management_options(|options| options.auto_generate_keys = false)
    }

    /// `UseCryptographicAlgorithms(configuration)`: for new keys. Existing
    /// ones keep their algorithms.
    pub fn use_cryptographic_algorithms(self, configuration: AuthenticatedEncryptorConfiguration) -> Self {
        self.add_key_management_options(move |options| options.authenticated_encryptor_configuration = configuration)
    }

    /// `UseEphemeralDataProtectionProvider()`: keeps keys in memory only.
    /// Protected data is lost when the application ends.
    pub fn use_ephemeral_data_protection_provider(self) -> Self {
        self.persist_keys_to(Arc::new(EphemeralXmlRepository::default()))
    }
}

impl fmt::Debug for DataProtectionBuilder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DataProtectionBuilder")
    }
}

/// `DataProtectionHostedService`: reads the keys when the application
/// starts, so that the first request doesn't wait for it.
struct DataProtectionHostedService {
    keys: Option<Arc<KeyRingProvider>>,
    logger: Arc<dyn ILogger>,
}

impl IHostedService for DataProtectionHostedService {
    fn start_async(self: Arc<Self>, _cancellation_token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async move {
            match self.keys.as_ref().map(|keys| keys.current().and_then(|ring| Ok(ring.default_key()?.0))) {
                Some(Ok(id)) => log_information!(
                    self.logger,
                    event_id = 65,
                    "Key ring with default key {KeyId} was loaded during application startup.",
                    braced(&id)
                ),
                // Requests that need no keys still work.
                Some(Err(error)) => log_error!(
                    self.logger,
                    event_id = 66,
                    exception = &error,
                    "Key ring failed to load during application startup."
                ),
                None => {}
            }
            Ok(())
        })
    }

    fn stop_async(self: Arc<Self>, _cancellation_token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Ok(()) })
    }
}

/// `DataProtectionProvider`: providers for programs without a service
/// container.
#[derive(Debug, Clone, Copy)]
pub struct DataProtectionProvider;

impl DataProtectionProvider {
    /// `DataProtectionProvider.Create(applicationName)`: with keys in the
    /// user's directory. Fails if that can't be used: there is no log to
    /// warn in that keys would be lost.
    pub fn create(application_name: &str) -> Result<Arc<dyn IDataProtectionProvider>> {
        Self::create_with(KeyManagementOptions::default(), Some(application_name))
    }

    /// `DataProtectionProvider.Create(keyDirectory)`
    pub fn create_in(key_directory: impl Into<PathBuf>) -> Result<Arc<dyn IDataProtectionProvider>> {
        let repository = Arc::new(FileSystemXmlRepository::new(key_directory));
        Self::create_with(KeyManagementOptions { xml_repository: Some(repository), ..Default::default() }, None)
    }

    /// `DataProtectionProvider.Create(keyDirectory, setupAction)`: with other
    /// options. Providers with one `application_name` and the same keys can
    /// read each other's data.
    pub fn create_with(
        mut options: KeyManagementOptions,
        application_name: Option<&str>,
    ) -> Result<Arc<dyn IDataProtectionProvider>> {
        if options.xml_repository.is_none() {
            let directory = FileSystemXmlRepository::default_key_storage_directory();
            options.xml_repository = Some(Arc::new(user_repository(directory)?));
        }
        let manager = Arc::new(key_manager(&options, &NullLoggerFactory, system_clock())?);
        let keys = Arc::new(key_ring(manager, &options, &NullLoggerFactory, system_clock()));
        Ok(Arc::new(provider(keys, &NullLoggerFactory, application_name)))
    }
}

/// `EphemeralDataProtectionProvider`: keeps its key in memory, so nothing
/// else can read what it protected. For tests, and data that a process only
/// needs back itself.
pub struct EphemeralDataProtectionProvider {
    inner: Arc<dyn IDataProtectionProvider>,
}

impl EphemeralDataProtectionProvider {
    /// `new EphemeralDataProtectionProvider()`
    pub fn new() -> Result<Self> {
        let repository = Arc::new(EphemeralXmlRepository::default());
        let options = KeyManagementOptions { xml_repository: Some(repository), ..Default::default() };
        Ok(Self { inner: DataProtectionProvider::create_with(options, None)? })
    }
}

impl IDataProtectionProvider for EphemeralDataProtectionProvider {
    fn create_protector(&self, purpose: &str) -> Arc<dyn IDataProtector> {
        self.inner.create_protector(purpose)
    }
}

impl fmt::Debug for EphemeralDataProtectionProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EphemeralDataProtectionProvider")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_without_a_log_never_loses_keys_silently() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("file");
        std::fs::write(&file, "").unwrap();
        for unusable in [None, Some(file.join("keys"))] {
            assert!(user_repository(unusable).err().unwrap().message().contains("create_in"));
        }
        assert!(user_repository(Some(directory.path().join("keys"))).is_ok());
    }
}
