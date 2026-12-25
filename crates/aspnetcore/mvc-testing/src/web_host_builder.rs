//! `IWebHostBuilder`, as tests see it.

use rustnet_aspnetcore::{ConfigurationManager, LoggingBuilder, ServiceCollection, WebApplicationBuilder};
use rustnet_system::Result;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

type Configure = Arc<dyn Fn(&mut WebApplicationBuilder) -> Result<()> + Send + Sync>;

/// `IWebHostBuilder`: what a test changes about the application. From
/// [`WebApplicationFactory::with_web_host_builder`](crate::WebApplicationFactory::with_web_host_builder).
///
/// Settings, the environment and the content root apply from the moment the
/// application creates its builder. The `configure_*` callbacks run when it
/// calls `build`, after its own registrations, which they can replace. Each
/// factory made from this one runs them again.
#[derive(Clone, Default)]
#[must_use = "return the builder from the `with_web_host_builder` callback"]
pub struct WebHostBuilder {
    settings: Vec<(String, String)>,
    configure: Vec<Configure>,
}

impl WebHostBuilder {
    /// `UseSetting(key, value)`: a configuration value that overrides those
    /// of `appsettings.json` and environment variables.
    pub fn use_setting(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.settings.push((key.into(), value.into()));
        self
    }

    /// `UseEnvironment(environment)`: `Development` by default.
    pub fn use_environment(self, environment: impl Into<String>) -> Self {
        self.use_setting("environment", environment)
    }

    /// `UseContentRoot(contentRoot)`: where `appsettings.json` is; by
    /// default the current directory, which for tests that Cargo runs is
    /// their package's.
    ///
    /// For an application in the package next to the tests' own:
    /// `use_content_root(concat!(env!("CARGO_MANIFEST_DIR"), "/../shop"))`.
    pub fn use_content_root(self, content_root: impl AsRef<Path>) -> Self {
        self.use_setting("contentRoot", content_root.as_ref().to_string_lossy())
    }

    /// `ConfigureServices(services => ...)`
    pub fn configure_services(self, configure: impl Fn(&mut ServiceCollection) + Send + Sync + 'static) -> Self {
        self.configure_application(move |builder| {
            configure(&mut builder.services);
            Ok(())
        })
    }

    /// `ConfigureTestServices(services => ...)`: the same as
    /// [`configure_services`](Self::configure_services), which here always
    /// runs after the application's own registrations.
    pub fn configure_test_services(self, configure: impl Fn(&mut ServiceCollection) + Send + Sync + 'static) -> Self {
        self.configure_services(configure)
    }

    /// `ConfigureAppConfiguration(configuration => ...)`: adds sources over
    /// the application's own. As in .NET, what the application reads before
    /// it calls `build` doesn't have them; use
    /// [`use_setting`](Self::use_setting) for that.
    pub fn configure_app_configuration(
        self,
        configure: impl Fn(&mut ConfigurationManager) + Send + Sync + 'static,
    ) -> Self {
        self.configure_application(move |builder| {
            configure(&mut builder.configuration);
            Ok(())
        })
    }

    /// `ConfigureLogging(logging => ...)`
    pub fn configure_logging(self, configure: impl Fn(&mut LoggingBuilder<'_>) + Send + Sync + 'static) -> Self {
        self.configure_application(move |builder| {
            configure(&mut builder.logging());
            Ok(())
        })
    }

    /// Changes anything else about the application's builder just before it
    /// is built. A failure makes the application's `build` fail.
    pub fn configure_application(
        mut self,
        configure: impl Fn(&mut WebApplicationBuilder) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.configure.push(Arc::new(configure));
        self
    }

    /// The settings as command line arguments, of which the last one counts.
    pub(crate) fn args(&self) -> Vec<String> {
        self.settings.iter().map(|(key, value)| format!("--{key}={value}")).collect()
    }

    pub(crate) fn apply(&self, builder: &mut WebApplicationBuilder) -> Result<()> {
        self.configure.iter().try_for_each(|configure| configure(builder))
    }
}

impl fmt::Debug for WebHostBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Only the names: settings may be secrets.
        let settings: Vec<&str> = self.settings.iter().map(|(key, _)| key.as_str()).collect();
        f.debug_struct("WebHostBuilder").field("settings", &settings).field("callbacks", &self.configure.len()).finish()
    }
}
