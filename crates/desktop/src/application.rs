//! `DesktopApplication` and its builder.

use crate::content::{DirectoryContent, IContentProvider};
use crate::dispatcher::Command;
use crate::event_loop::{Desktop, run};
use crate::ipc::{IpcHandlers, IpcInvokeEvent};
use crate::protocol::Protocol;
use crate::window::WindowManager;
use crate::{BrowserWindow, BrowserWindowOptions, DesktopOptions, IWindowManager};
use rustnet_extensions_hosting::logging::log_error;
use rustnet_extensions_hosting::{
    ConfigurationManager, Host, HostApplicationBuilder, HostApplicationBuilderSettings, HostDefaults, IHost,
    IHostApplicationLifetime, IHostEnvironment, ILogger, ILoggerFactory, IOptions, LoggingBuilder,
    MemoryConfigurationBuilderExtensions, OptionsServiceCollectionExtensions, ServiceProvider, ServiceProviderExt,
};
use rustnet_system::{Environment, Exception, Result, SpecialFolder, SpecialFolderOption};
use rustnet_threading::{CancellationToken, Task};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;
use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Settings for [`DesktopApplication::create_builder_with_options`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopApplicationOptions {
    /// The command line arguments, without the program name.
    pub args: Vec<String>,
    /// Overrides every configuration source.
    pub environment_name: Option<String>,
    /// Overrides every configuration source.
    pub application_name: Option<String>,
    /// Where `appsettings.json` and `wwwroot` are. By default the folder of
    /// the executable, because a desktop application can be started from
    /// anywhere; in debug builds and under `cargo run`, the current
    /// directory. `rustnet publish` puts them next to the executable.
    pub content_root_path: Option<PathBuf>,
}

/// Builds a [`DesktopApplication`]. It dereferences to the
/// [`HostApplicationBuilder`] it extends, for `builder.services`,
/// `builder.configuration` and `builder.environment`.
pub struct DesktopApplicationBuilder {
    host: HostApplicationBuilder,
    content: Option<Arc<dyn IContentProvider>>,
}

impl DesktopApplicationBuilder {
    fn new(options: DesktopApplicationOptions) -> Self {
        let DesktopApplicationOptions { args, environment_name, application_name, content_root_path } = options;
        let mut configuration = ConfigurationManager::new();
        if !cfg!(debug_assertions) {
            let executable = std::env::current_exe().and_then(|path| path.canonicalize()).ok();
            if let Some(folder) =
                executable.as_deref().and_then(|path| path.parent()).filter(|folder| !is_run_by_cargo(folder))
            {
                configuration.add_in_memory_collection([(
                    HostDefaults::CONTENT_ROOT_KEY,
                    folder.to_string_lossy().into_owned(),
                )]);
            }
        }
        let mut host = HostApplicationBuilder::with_settings(HostApplicationBuilderSettings {
            args,
            environment_name,
            application_name,
            content_root_path,
            configuration: Some(configuration),
            ..Default::default()
        });
        host.services.add_options::<DesktopOptions>();
        host.services.add_singleton_factory::<WindowManager, _>(|services| {
            let options = services.get_required_service::<dyn IOptions<DesktopOptions>>()?.value()?;
            options.validate()?;
            Ok(Arc::new(WindowManager::new(options.json_serializer_options.clone(), &options.allowed_origins)))
        });
        host.services.add_singleton_factory::<dyn IWindowManager, _>(|services| {
            let manager: Arc<dyn IWindowManager> = services.get_required_service::<WindowManager>()?;
            Ok(manager)
        });
        Self { host, content: None }
    }

    /// The [`LoggingBuilder`] for adding and removing logging providers and
    /// filters.
    pub fn logging(&mut self) -> LoggingBuilder<'_> {
        self.host.logging()
    }

    /// Where the application's pages come from, usually
    /// [`embedded_content!`](crate::embedded_content). By default they are
    /// read from the folder `wwwroot` in the content root.
    pub fn use_content(&mut self, content: impl IContentProvider) -> &mut Self {
        self.content = Some(Arc::new(content));
        self
    }

    /// Builds the application. Fails if a configuration source failed to
    /// load, if the [`DesktopOptions`] are not valid or, in Development, if a
    /// service can't be created.
    pub fn build(self) -> Result<DesktopApplication> {
        let content = self.content;
        let host = self.host.build()?;
        let services = host.services();
        let environment = services.get_required_service::<dyn IHostEnvironment>()?;
        let options = services.get_required_service::<dyn IOptions<DesktopOptions>>()?.value()?;
        let manager = services.get_required_service::<WindowManager>()?;
        let loggers = services.get_required_service::<dyn ILoggerFactory>()?;
        let handlers = Arc::new(IpcHandlers::new(options.json_serializer_options.clone()));
        let logger = loggers.create_logger("Rustnet.Desktop");
        let content = content.unwrap_or_else(|| {
            let folder = environment.content_root_path().join("wwwroot");
            if !folder.is_dir() {
                log_error!(
                    logger,
                    event_id = 30,
                    "The application has no pages, because the folder '{Folder}' doesn't exist. Create it, or put the \
                     pages in the executable with use_content",
                    folder.display().to_string()
                );
            }
            Arc::new(DirectoryContent::new(folder))
        });
        let protocol =
            Arc::new(Protocol::new(&options, content, handlers.clone(), services.get_required_service()?, logger));
        Ok(DesktopApplication {
            manager,
            protocol,
            options,
            handlers,
            lifetime: services.get_required_service()?,
            logger: loggers.create_logger(environment.application_name()),
            environment,
            host,
        })
    }
}

impl Deref for DesktopApplicationBuilder {
    type Target = HostApplicationBuilder;

    fn deref(&self) -> &HostApplicationBuilder {
        &self.host
    }
}

impl DerefMut for DesktopApplicationBuilder {
    fn deref_mut(&mut self) -> &mut HostApplicationBuilder {
        &mut self.host
    }
}

impl fmt::Debug for DesktopApplicationBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopApplicationBuilder")
            .field("services", &self.host.services.count())
            .field("environment", &self.host.environment)
            .finish()
    }
}

/// An application with windows: a host, the functions its pages can call, and
/// the windows. See the [crate's documentation](crate) for an example.
pub struct DesktopApplication {
    manager: Arc<WindowManager>,
    protocol: Arc<Protocol>,
    options: Arc<DesktopOptions>,
    handlers: Arc<IpcHandlers>,
    environment: Arc<dyn IHostEnvironment>,
    lifetime: Arc<dyn IHostApplicationLifetime>,
    logger: Arc<dyn ILogger>,
    host: Host,
}

impl DesktopApplication {
    /// A builder with the defaults.
    pub fn create_builder() -> DesktopApplicationBuilder {
        Self::create_builder_with_options(DesktopApplicationOptions::default())
    }

    /// A builder that also reads configuration from the command line (pass
    /// `std::env::args().skip(1)`).
    pub fn create_builder_with_args<I>(args: I) -> DesktopApplicationBuilder
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        Self::create_builder_with_options(DesktopApplicationOptions {
            args: args.into_iter().map(Into::into).collect(),
            ..Default::default()
        })
    }

    /// A builder with `options`.
    pub fn create_builder_with_options(options: DesktopApplicationOptions) -> DesktopApplicationBuilder {
        DesktopApplicationBuilder::new(options)
    }

    /// The application's services.
    pub fn services(&self) -> &ServiceProvider {
        self.host.services()
    }

    /// The hosting environment.
    pub fn environment(&self) -> &Arc<dyn IHostEnvironment> {
        &self.environment
    }

    /// When the application starts and stops;
    /// `lifetime().stop_application()` closes every window and ends
    /// [`run`](Self::run).
    pub fn lifetime(&self) -> &Arc<dyn IHostApplicationLifetime> {
        &self.lifetime
    }

    /// The default logger, named after the application.
    pub fn logger(&self) -> &Arc<dyn ILogger> {
        &self.logger
    }

    /// Lets pages call `handler` with `await rustnet.invoke(channel, ...)`.
    ///
    /// One argument in JavaScript is the handler's second parameter, several
    /// are a tuple, and none is `()`. If the handler fails, the promise is
    /// rejected with a `RustnetError` that has the exception's message and
    /// .NET type name, so keep secrets out of messages.
    ///
    /// Pages can call only what is registered, but a page can be tricked:
    /// check arguments as in a web API, and don't register functions that do
    /// anything they are told, such as running a command or reading any path.
    ///
    /// Handlers run on the thread pool. Use `Task::run_blocking` for work that
    /// blocks. Fails if `channel` already has a handler.
    ///
    /// ```
    /// use rustnet_desktop::*;
    ///
    /// let app = DesktopApplication::create_builder().build()?;
    /// app.handle("add", |_event, (a, b): (i32, i32)| async move { Ok(a + b) })?;
    /// // In the page: const sum = await rustnet.invoke("add", 1, 2);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn handle<T, R, F, Fut>(&self, channel: impl Into<String>, handler: F) -> Result<()>
    where
        T: DeserializeOwned + Send + 'static,
        R: Serialize + Send + 'static,
        F: Fn(IpcInvokeEvent, T) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R>> + Send + 'static,
    {
        self.handlers.add_json(channel.into(), handler)
    }

    /// Like [`handle`](Self::handle), for large binary data: pages call it
    /// with `await rustnet.invokeBytes(channel, bytes)`, which sends the
    /// bytes as they are and returns an `ArrayBuffer`.
    pub fn handle_bytes<F, Fut>(&self, channel: impl Into<String>, handler: F) -> Result<()>
    where
        F: Fn(IpcInvokeEvent, Vec<u8>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<u8>>> + Send + 'static,
    {
        self.handlers.add_bytes(channel.into(), handler)
    }

    /// Removes the handler of `channel` and returns whether there was one.
    pub fn remove_handler(&self, channel: &str) -> bool {
        self.handlers.remove(channel)
    }

    /// Opens a window. It appears once the application [runs](Self::run).
    /// Services open windows with [`IWindowManager`].
    pub fn create_window(&self, options: BrowserWindowOptions) -> Result<BrowserWindow> {
        self.manager.create_window(options)
    }

    /// Runs the application: starts the hosted services, shows the windows,
    /// and stops the services once the last window has closed or the
    /// application is asked to shut down (Ctrl+C, SIGTERM or
    /// `lifetime().stop_application()`).
    ///
    /// Call it from `main`, not from async code: windows belong to the main
    /// thread, and this holds it until the application ends. Windows open
    /// after the hosted services have started, so `start_async` must not wait
    /// for one.
    pub fn run(self) -> Result<()> {
        let folder = self.user_data_folder()?;
        let Self { manager, protocol, options, lifetime, host, .. } = self;
        let host = Arc::new(host);
        let dispatcher = manager.dispatcher.clone();
        let _stopping = lifetime.application_stopping().register(move || dispatcher.send(Command::Exit));
        let (starting, stopping) = (host.clone(), host);
        run(
            Desktop { manager, protocol, options, user_data_folder: folder },
            move || Task::run(IHost::start_async(&*starting, CancellationToken::none())).result(),
            move || Task::run(IHost::stop_async(&*stopping, CancellationToken::none())).result(),
        )
    }

    fn user_data_folder(&self) -> Result<PathBuf> {
        if let Some(folder) = &self.options.user_data_folder {
            return Ok(folder.clone());
        }
        let local =
            Environment::get_folder_path_with_option(SpecialFolder::LocalApplicationData, SpecialFolderOption::Create)?;
        if local.is_empty() {
            return Err(Exception::invalid_operation(
                "The user has no folder for application data. Set DesktopOptions::user_data_folder.",
            ));
        }
        Ok(PathBuf::from(local).join(folder_name(self.environment.application_name())).join("WebView"))
    }
}

impl fmt::Debug for DesktopApplication {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopApplication")
            .field("environment", &self.environment.environment_name())
            .field("windows", &self.manager.get_all_windows())
            .finish_non_exhaustive()
    }
}

/// `application_name` as the name of one folder.
fn folder_name(application_name: &str) -> String {
    let name: String = application_name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') { c } else { '_' })
        .collect();
    let name = name.trim_matches([' ', '.']);
    if name.is_empty() { "rustnet".to_owned() } else { name.to_owned() }
}

/// Whether `cargo run` started the application, which is in `folder`. The
/// variable alone doesn't say so, as the programs that it starts get it too.
fn is_run_by_cargo(folder: &Path) -> bool {
    let has_content = |folder: &Path| ["wwwroot", "appsettings.json"].iter().any(|name| folder.join(name).exists());
    std::env::var_os("CARGO_MANIFEST_DIR").is_some()
        // Cargo's own folder may have old copies of what is in the project.
        && (!has_content(folder) || (folder.join(".cargo-lock").exists() && has_content(Path::new("."))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_names_are_one_folder() {
        assert_eq!(folder_name("my-app"), "my-app");
        assert_eq!(folder_name("../../etc"), "_.._etc");
        assert_eq!(folder_name(".."), "rustnet");
        assert_eq!(folder_name("a/b\\c:d"), "a_b_c_d");
    }
}
