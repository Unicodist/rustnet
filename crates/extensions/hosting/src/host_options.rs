//! `HostOptions`, `ConsoleLifetimeOptions`, `HostDefaults` and `HostingEnvironment`.

use rustnet_extensions_configuration::IConfiguration;
use rustnet_extensions_hosting_abstractions::{Environments, IHostEnvironment};
use rustnet_system::TimeSpan;
use rustnet_threading::Timeout;
use std::path::{Path, PathBuf};

/// `HostDefaults`: the host configuration keys.
#[derive(Debug, Clone, Copy)]
pub struct HostDefaults;

impl HostDefaults {
    /// `HostDefaults.ApplicationKey`: the application name.
    pub const APPLICATION_KEY: &'static str = "applicationName";
    /// `HostDefaults.EnvironmentKey`: the environment name.
    pub const ENVIRONMENT_KEY: &'static str = "environment";
    /// `HostDefaults.ContentRootKey`: the content root path.
    pub const CONTENT_ROOT_KEY: &'static str = "contentRoot";
}

/// `BackgroundServiceExceptionBehavior`: what the host does when a
/// `BackgroundService` fails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BackgroundServiceExceptionBehavior {
    /// Stop the host: the failure is logged, `StopApplication` is called,
    /// and the host's `StopAsync` (and so `run`) fails with the exception.
    #[default]
    StopHost,
    /// Log the failure and keep the host running.
    Ignore,
}

/// `HostOptions`: options for the generic host. Change them with
/// `services.configure::<HostOptions>(|o| ...)`, or from the host
/// configuration keys `shutdownTimeoutSeconds`, `startupTimeoutSeconds`,
/// `servicesStartConcurrently` and `servicesStopConcurrently` (for example
/// `DOTNET_SHUTDOWNTIMEOUTSECONDS=60`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostOptions {
    /// `ShutdownTimeout`: how long `StopAsync` lets hosted services stop
    /// gracefully before canceling their stop token. Default: 30 seconds.
    /// `Timeout::INFINITE_TIME_SPAN` waits forever.
    pub shutdown_timeout: TimeSpan,
    /// `StartupTimeout`: how long `StartAsync` lets hosted services start
    /// before canceling their start token. Default:
    /// `Timeout::INFINITE_TIME_SPAN`.
    pub startup_timeout: TimeSpan,
    /// `ServicesStartConcurrently`: start hosted services concurrently
    /// instead of one after another. Default: `false`.
    pub services_start_concurrently: bool,
    /// `ServicesStopConcurrently`: stop hosted services concurrently
    /// instead of one after another. Default: `false`.
    pub services_stop_concurrently: bool,
    /// `BackgroundServiceExceptionBehavior`. Default: `StopHost`.
    pub background_service_exception_behavior: BackgroundServiceExceptionBehavior,
}

impl Default for HostOptions {
    fn default() -> Self {
        Self {
            shutdown_timeout: TimeSpan::from_ticks(30 * TimeSpan::TICKS_PER_SECOND),
            startup_timeout: Timeout::INFINITE_TIME_SPAN,
            services_start_concurrently: false,
            services_stop_concurrently: false,
            background_service_exception_behavior: BackgroundServiceExceptionBehavior::StopHost,
        }
    }
}

impl HostOptions {
    /// `HostOptions.Initialize(configuration)`: applies the host
    /// configuration keys. Invalid values are ignored, as in .NET.
    pub(crate) fn initialize(&mut self, configuration: &dyn IConfiguration) {
        // `int.TryParse(value, NumberStyles.None, ...)`: digits only, no
        // sign or whitespace, so a negative timeout is ignored.
        let seconds = |key: &str| {
            let value = configuration.get(key)?;
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let value: i32 = value.parse().ok()?;
            Some(TimeSpan::from_ticks(i64::from(value) * TimeSpan::TICKS_PER_SECOND))
        };
        let flag = |key: &str| configuration.get(key)?.trim().to_ascii_lowercase().parse::<bool>().ok();
        if let Some(timeout) = seconds("shutdownTimeoutSeconds") {
            self.shutdown_timeout = timeout;
        }
        if let Some(timeout) = seconds("startupTimeoutSeconds") {
            self.startup_timeout = timeout;
        }
        if let Some(concurrently) = flag("servicesStartConcurrently") {
            self.services_start_concurrently = concurrently;
        }
        if let Some(concurrently) = flag("servicesStopConcurrently") {
            self.services_stop_concurrently = concurrently;
        }
    }
}

/// `ConsoleLifetimeOptions`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConsoleLifetimeOptions {
    /// `SuppressStatusMessages`: don't log "Application started. Press
    /// Ctrl+C to shut down.", the environment, the content root and
    /// "Application is shutting down...".
    pub suppress_status_messages: bool,
}

/// `HostingEnvironment`: the host's [`IHostEnvironment`], registered as
/// `dyn IHostEnvironment`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostingEnvironment {
    /// `EnvironmentName`
    pub environment_name: String,
    /// `ApplicationName`
    pub application_name: String,
    /// `ContentRootPath`
    pub content_root_path: PathBuf,
}

impl Default for HostingEnvironment {
    /// `Production`, an empty application name and the current directory.
    fn default() -> Self {
        Self {
            environment_name: Environments::PRODUCTION.to_owned(),
            application_name: String::new(),
            content_root_path: std::env::current_dir().unwrap_or_default(),
        }
    }
}

impl IHostEnvironment for HostingEnvironment {
    fn environment_name(&self) -> &str {
        &self.environment_name
    }

    fn application_name(&self) -> &str {
        &self.application_name
    }

    fn content_root_path(&self) -> &Path {
        &self.content_root_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_extensions_configuration::{ConfigurationManager, MemoryConfigurationBuilderExtensions};

    #[test]
    fn initialize_reads_the_host_configuration() {
        let mut config = ConfigurationManager::new();
        config.add_in_memory_collection([
            ("shutdownTimeoutSeconds", "60"),
            ("startupTimeoutSeconds", "x"),
            ("servicesStartConcurrently", "True"),
            ("servicesStopConcurrently", "false"),
        ]);
        let mut options = HostOptions::default();
        options.initialize(&*config.as_configuration());
        assert_eq!(options.shutdown_timeout, TimeSpan::from_ticks(60 * TimeSpan::TICKS_PER_SECOND));
        assert_eq!(options.startup_timeout, Timeout::INFINITE_TIME_SPAN);
        assert!(options.services_start_concurrently);
        assert!(!options.services_stop_concurrently);

        // Like `int.TryParse(..., NumberStyles.None)`: no sign, no spaces.
        for invalid in ["-5", " 5", "+5", "", "99999999999"] {
            let mut config = ConfigurationManager::new();
            config.add_in_memory_collection([("shutdownTimeoutSeconds", invalid)]);
            let mut options = HostOptions::default();
            options.initialize(&*config.as_configuration());
            assert_eq!(options.shutdown_timeout, HostOptions::default().shutdown_timeout, "{invalid:?}");
        }
    }
}
