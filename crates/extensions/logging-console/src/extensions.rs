//! `ConsoleLoggerExtensions`: `add_console()` and friends on the logging builder.

use crate::formatter::{ConsoleFormatter, ConsoleFormatterNames};
use crate::json::JsonConsoleFormatter;
use crate::options::{
    ConsoleFormatterOptions, ConsoleLoggerOptions, JsonConsoleFormatterOptions, OptionsSource,
    SimpleConsoleFormatterOptions,
};
use crate::provider::ConsoleLoggerProvider;
use crate::simple::SimpleConsoleFormatter;
use crate::systemd::SystemdConsoleFormatter;
use rustnet_extensions_dependency_injection_abstractions::{
    Dependency, DependencyKind, IServiceProvider, Injectable, ServiceCast, ServiceDescriptor, ServiceProviderExt,
    implements,
};
use rustnet_extensions_logging::{ILoggingBuilder, LoggingBuilderExtensions};
use rustnet_extensions_options::{IOptionsMonitor, OptionsServiceCollectionExtensions};
use rustnet_system::Result;

macro_rules! injectable_formatter {
    ($formatter:ty, $options:ty) => {
        implements!($formatter: dyn ConsoleFormatter);
        impl Injectable for $formatter {
            fn create(services: &dyn IServiceProvider) -> Result<Self> {
                let monitor = services.get_required_service::<dyn IOptionsMonitor<$options>>()?;
                Ok(<$formatter>::new(OptionsSource::monitor(&*monitor)?))
            }
            fn dependencies() -> Vec<Dependency> {
                vec![Dependency::of::<dyn IOptionsMonitor<$options>>(DependencyKind::Required, None)]
            }
        }
    };
}

injectable_formatter!(SimpleConsoleFormatter, SimpleConsoleFormatterOptions);
injectable_formatter!(SystemdConsoleFormatter, ConsoleFormatterOptions);
injectable_formatter!(JsonConsoleFormatter, JsonConsoleFormatterOptions);

/// `ConsoleLoggerExtensions`
pub trait ConsoleLoggerExtensions: ILoggingBuilder {
    /// `AddConsole()`: adds the console provider and the built-in formatters.
    fn add_console(&mut self) -> &mut Self {
        let services = self.services();
        services.add_options::<ConsoleLoggerOptions>();
        services.add_options::<SimpleConsoleFormatterOptions>();
        services.add_options::<ConsoleFormatterOptions>();
        services.add_options::<JsonConsoleFormatterOptions>();
        for descriptor in [
            ServiceDescriptor::singleton::<dyn ConsoleFormatter, SimpleConsoleFormatter>(),
            ServiceDescriptor::singleton::<dyn ConsoleFormatter, SystemdConsoleFormatter>(),
            ServiceDescriptor::singleton::<dyn ConsoleFormatter, JsonConsoleFormatter>(),
        ] {
            services.try_add_enumerable(descriptor).expect("type descriptors");
        }
        self.add_provider::<ConsoleLoggerProvider>()
    }

    /// `AddConsole(options => ...)`
    fn add_console_with(&mut self, configure: impl Fn(&mut ConsoleLoggerOptions) + Send + Sync + 'static) -> &mut Self {
        self.add_console();
        self.services().configure::<ConsoleLoggerOptions>(configure);
        self
    }

    /// `AddSimpleConsole(options => ...)`: the default format, configured.
    fn add_simple_console(
        &mut self,
        configure: impl Fn(&mut SimpleConsoleFormatterOptions) + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_formatter_with::<SimpleConsoleFormatterOptions>(ConsoleFormatterNames::SIMPLE, configure)
    }

    /// `AddJsonConsole(options => ...)`
    fn add_json_console(
        &mut self,
        configure: impl Fn(&mut JsonConsoleFormatterOptions) + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_formatter_with::<JsonConsoleFormatterOptions>(ConsoleFormatterNames::JSON, configure)
    }

    /// `AddSystemdConsole(options => ...)`
    fn add_systemd_console(
        &mut self,
        configure: impl Fn(&mut ConsoleFormatterOptions) + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_formatter_with::<ConsoleFormatterOptions>(ConsoleFormatterNames::SYSTEMD, configure)
    }

    /// `AddConsoleFormatter<TFormatter, TOptions>(options => ...)`: registers
    /// a custom formatter (select it with `formatter_name`) and configures
    /// its options type.
    fn add_console_formatter<F, O>(&mut self, configure: impl Fn(&mut O) + Send + Sync + 'static) -> &mut Self
    where
        F: Injectable + ServiceCast<dyn ConsoleFormatter>,
        O: Default + Send + Sync + 'static,
    {
        self.add_console();
        let services = self.services();
        services
            .try_add_enumerable(ServiceDescriptor::singleton::<dyn ConsoleFormatter, F>())
            .expect("type descriptors");
        services.add_options::<O>();
        services.configure::<O>(configure);
        self
    }

    #[doc(hidden)]
    fn add_formatter_with<O: Default + Send + Sync + 'static>(
        &mut self,
        name: &'static str,
        configure: impl Fn(&mut O) + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_console_with(move |o| o.formatter_name = Some(name.to_owned()));
        self.services().configure::<O>(configure);
        self
    }
}

impl<B: ILoggingBuilder + ?Sized> ConsoleLoggerExtensions for B {}
