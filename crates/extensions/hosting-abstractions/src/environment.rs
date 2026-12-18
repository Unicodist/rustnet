//! `IHostEnvironment`, `Environments` and `HostEnvironmentEnvExtensions`.

use std::path::Path;

/// `IHostEnvironment`: information about the hosting environment an
/// application is running in.
///
/// The host registers one as `dyn IHostEnvironment`; inject it with
/// `Arc<dyn IHostEnvironment>`.
pub trait IHostEnvironment: Send + Sync {
    /// `EnvironmentName`: `"Development"`, `"Staging"`, `"Production"` (the
    /// default) or any custom name. Compare it with
    /// [`is_environment`](HostEnvironmentEnvExtensions::is_environment),
    /// which ignores case.
    fn environment_name(&self) -> &str;

    /// `ApplicationName`: the name of the application, by default the name
    /// of the executable.
    fn application_name(&self) -> &str;

    /// `ContentRootPath`: the absolute path of the directory that contains
    /// the application's content files, by default the current directory.
    fn content_root_path(&self) -> &Path;
}

/// `Environments`: the environment names .NET defines.
#[derive(Debug, Clone, Copy)]
pub struct Environments;

impl Environments {
    /// `Environments.Development`
    pub const DEVELOPMENT: &'static str = "Development";
    /// `Environments.Staging`
    pub const STAGING: &'static str = "Staging";
    /// `Environments.Production`
    pub const PRODUCTION: &'static str = "Production";
}

/// `HostEnvironmentEnvExtensions`: environment checks, available on every
/// [`IHostEnvironment`].
///
/// ```
/// use rustnet_extensions_hosting_abstractions::*;
/// # use std::path::Path;
/// # struct Env;
/// # impl IHostEnvironment for Env {
/// #     fn environment_name(&self) -> &str { "development" }
/// #     fn application_name(&self) -> &str { "app" }
/// #     fn content_root_path(&self) -> &Path { Path::new("/") }
/// # }
/// # let env = Env;
/// if env.is_development() {
///     // Enable detailed error pages, verbose logging, ...
/// }
/// assert!(env.is_environment("DEVELOPMENT"));
/// ```
pub trait HostEnvironmentEnvExtensions: IHostEnvironment {
    /// `IsDevelopment()`
    fn is_development(&self) -> bool {
        self.is_environment(Environments::DEVELOPMENT)
    }

    /// `IsStaging()`
    fn is_staging(&self) -> bool {
        self.is_environment(Environments::STAGING)
    }

    /// `IsProduction()`
    fn is_production(&self) -> bool {
        self.is_environment(Environments::PRODUCTION)
    }

    /// `IsEnvironment(environmentName)`: compares ignoring case, like .NET's
    /// `StringComparison.OrdinalIgnoreCase`.
    fn is_environment(&self, environment_name: &str) -> bool {
        self.environment_name().eq_ignore_ascii_case(environment_name)
    }
}

impl<T: IHostEnvironment + ?Sized> HostEnvironmentEnvExtensions for T {}
