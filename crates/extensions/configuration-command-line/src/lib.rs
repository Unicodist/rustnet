//! # rustnet-extensions-configuration-command-line
//!
//! `Microsoft.Extensions.Configuration.CommandLine` for Rust.
//!
//! | Argument | Result |
//! |---|---|
//! | `Key=value` | `Key` = `value` |
//! | `--Key=value`, `/Key=value` | `Key` = `value` |
//! | `--Key value`, `/Key value` | `Key` = `value` |
//! | `-k value`, `-k=value`, `--alias value` | the mapped key, with switch mappings |
//! | `Logging:LogLevel:Default=Debug` | hierarchical keys work as usual |
//!
//! Arguments that match none of these (a bare word, or a `-k` without a
//! mapping and without `=`) are ignored, so the arguments of other tools
//! can share the command line. A `-k=value` with no mapping is an error.
//!
//! ```
//! use rustnet_extensions_configuration::*;
//! use rustnet_extensions_configuration_command_line::CommandLineConfigurationExtensions;
//!
//! let args = ["--Port=8080", "/Environment", "Staging", "-v", "detailed", "run"];
//! let config = ConfigurationBuilder::new()
//!     .add_command_line_with_mappings(args, [("-v", "Logging:Verbosity")])
//!     .build()?;
//! assert_eq!(config.get("Port").as_deref(), Some("8080"));
//! assert_eq!(config.get("Environment").as_deref(), Some("Staging"));
//! assert_eq!(config.get("Logging:Verbosity").as_deref(), Some("detailed"));
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! Pass `std::env::args().skip(1)` for the process arguments.

use rustnet_extensions_configuration::{
    ConfigurationData, ConfigurationProvider, IConfigurationBuilder, IConfigurationProvider, IConfigurationSource,
    eq_ignore_case,
};
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::{Exception, Result};
use std::sync::Arc;

/// `CommandLineConfigurationSource`
#[derive(Debug, Clone, Default)]
pub struct CommandLineConfigurationSource {
    /// `Args`
    pub args: Vec<String>,
    /// `SwitchMappings`: `-k`/`--alias` → configuration key.
    pub switch_mappings: Vec<(String, String)>,
}

impl IConfigurationSource for CommandLineConfigurationSource {
    fn build(&self, _builder: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>> {
        Ok(Arc::new(CommandLineConfigurationProvider::new(self.args.clone(), self.switch_mappings.clone())?))
    }
}

/// `CommandLineConfigurationProvider`
#[derive(Debug)]
pub struct CommandLineConfigurationProvider {
    base: ConfigurationProvider,
    args: Vec<String>,
    switch_mappings: Vec<(String, String)>,
}

impl CommandLineConfigurationProvider {
    /// `new CommandLineConfigurationProvider(args, switchMappings)`: fails
    /// with `ArgumentException` when a mapping does not start with `-` or
    /// `--`, or two mappings differ only by case.
    pub fn new(args: Vec<String>, switch_mappings: Vec<(String, String)>) -> Result<Self> {
        for (i, (switch, _)) in switch_mappings.iter().enumerate() {
            if !switch.starts_with('-') {
                return Err(Exception::argument(
                    "switchMappings",
                    format!("The switch mappings contain an invalid switch '{switch}'."),
                ));
            }
            if switch_mappings[..i].iter().any(|(s, _)| eq_ignore_case(s, switch)) {
                return Err(Exception::argument(
                    "switchMappings",
                    format!("Keys in switch mappings are case-insensitive. A duplicated key '{switch}' was found."),
                ));
            }
        }
        Ok(Self { base: ConfigurationProvider::new(), args, switch_mappings })
    }

    /// `Args`
    pub fn args(&self) -> &[String] {
        &self.args
    }

    fn mapped(&self, switch: &str) -> Option<&str> {
        self.switch_mappings.iter().find(|(s, _)| eq_ignore_case(s, switch)).map(|(_, k)| k.as_str())
    }

    fn parse(&self) -> Result<ConfigurationData> {
        let mut data = ConfigurationData::new();
        let mut args = self.args.iter();
        while let Some(arg) = args.next() {
            // `/key` is treated as `--key`.
            let converted;
            let (current, key_start) = if arg.starts_with("--") {
                (arg.as_str(), 2)
            } else if arg.starts_with('-') {
                (arg.as_str(), 1)
            } else if let Some(rest) = arg.strip_prefix('/') {
                converted = format!("--{rest}");
                (converted.as_str(), 2)
            } else {
                (arg.as_str(), 0)
            };
            let (key, value) = match current.find('=') {
                None => {
                    if key_start == 0 {
                        continue;
                    }
                    let key = match self.mapped(current) {
                        Some(mapped) => mapped.to_owned(),
                        None if key_start == 1 => continue,
                        None => current[key_start..].to_owned(),
                    };
                    let Some(value) = args.next() else { continue };
                    (key, value.clone())
                }
                Some(separator) => {
                    let segment = &current[..separator];
                    let key = match self.mapped(segment) {
                        Some(mapped) => mapped.to_owned(),
                        None if key_start == 1 => {
                            return Err(Exception::format(format!(
                                "The short switch '{current}' is not defined in the switch mappings."
                            )));
                        }
                        None => current[key_start..separator].to_owned(),
                    };
                    (key, current[separator + 1..].to_owned())
                }
            };
            data.insert(key, Some(value));
        }
        Ok(data)
    }
}

impl IConfigurationProvider for CommandLineConfigurationProvider {
    fn try_get(&self, key: &str) -> Option<Option<String>> {
        self.base.try_get(key)
    }
    fn set(&self, key: &str, value: Option<&str>) {
        self.base.set(key, value)
    }
    fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        self.base.get_reload_token()
    }
    fn load(&self) -> Result<()> {
        self.base.set_data(self.parse()?);
        Ok(())
    }
    fn get_child_keys(&self, earlier_keys: Vec<String>, parent_path: Option<&str>) -> Vec<String> {
        self.base.get_child_keys(earlier_keys, parent_path)
    }
    fn display_name(&self) -> String {
        "CommandLineConfigurationProvider".to_owned()
    }
}

/// `CommandLineConfigurationExtensions`
pub trait CommandLineConfigurationExtensions: IConfigurationBuilder {
    /// `AddCommandLine(args)`
    fn add_command_line<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.add_command_line_with_mappings(args, std::iter::empty::<(String, String)>())
    }

    /// `AddCommandLine(args, switchMappings)`. Invalid mappings fail when
    /// the configuration is built.
    fn add_command_line_with_mappings<I, S, M, K, V>(&mut self, args: I, switch_mappings: M) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
        M: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.add_source(Arc::new(CommandLineConfigurationSource {
            args: args.into_iter().map(Into::into).collect(),
            switch_mappings: switch_mappings.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
        }));
        self
    }
}

impl<B: IConfigurationBuilder + ?Sized> CommandLineConfigurationExtensions for B {}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_extensions_configuration::{ConfigurationBuilder, IConfiguration};
    use rustnet_system::ExceptionKind;

    fn parse(args: &[&str], mappings: &[(&str, &str)]) -> Result<Vec<(String, String)>> {
        let p = CommandLineConfigurationProvider::new(
            args.iter().map(|s| s.to_string()).collect(),
            mappings.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        )?;
        p.load()?;
        let mut v: Vec<_> = p.base.data().iter().map(|(k, v)| (k.to_owned(), v.unwrap().to_owned())).collect();
        v.sort();
        Ok(v)
    }

    fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn forms() {
        assert_eq!(
            parse(&["a=1", "--b=2", "/c=3", "--d", "4", "/e", "5", "f:g=6", "--h=x=y"], &[]).unwrap(),
            kv(&[("a", "1"), ("b", "2"), ("c", "3"), ("d", "4"), ("e", "5"), ("f:g", "6"), ("h", "x=y")])
        );
    }

    #[test]
    fn ignored_arguments() {
        assert_eq!(parse(&["run", "-x", "value", "--trailing"], &[]).unwrap(), kv(&[]));
        assert_eq!(parse(&["--a=1", "--A=2"], &[]).unwrap(), kv(&[("a", "2")]));
    }

    #[test]
    fn switch_mappings() {
        assert_eq!(
            parse(&["-p", "80", "--ALIAS=x", "/alias", "y", "-P=81"], &[("-p", "Port"), ("--alias", "Name")]).unwrap(),
            kv(&[("Name", "y"), ("Port", "81")])
        );
        let err = parse(&["-q=1"], &[]).unwrap_err();
        assert!(err.is(&ExceptionKind::FormatException));
        assert_eq!(err.message(), "The short switch '-q=1' is not defined in the switch mappings.");
        let err = parse(&[], &[("p", "Port")]).unwrap_err();
        assert!(err.is(&ExceptionKind::ArgumentException));
        let err = parse(&[], &[("-p", "A"), ("-P", "B")]).unwrap_err();
        assert!(err.message().contains("duplicated key '-P'"));
    }

    #[test]
    fn through_the_builder() {
        let c = ConfigurationBuilder::new().add_command_line(["--Name=x"]).build().unwrap();
        assert_eq!(c.get("name").as_deref(), Some("x"));
        assert!(ConfigurationBuilder::new().add_command_line_with_mappings(["x"], [("bad", "y")]).build().is_err());
    }
}
