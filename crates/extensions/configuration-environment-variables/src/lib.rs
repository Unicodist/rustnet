//! # rustnet-extensions-configuration-environment-variables
//!
//! `Microsoft.Extensions.Configuration.EnvironmentVariables` for Rust.
//!
//! - `__` in a variable name becomes the `:` separator
//!   (`Logging__LogLevel__Default` → `Logging:LogLevel:Default`), since `:`
//!   is not allowed in variable names on every platform.
//! - With a prefix (`add_environment_variables_with_prefix("MYAPP_")`) only
//!   matching variables are read, and the prefix is removed. Matching
//!   ignores case.
//! - Azure App Service connection strings are mapped like .NET:
//!   `SQLCONNSTR_Db` becomes `ConnectionStrings:Db` and
//!   `ConnectionStrings:Db_ProviderName` = `System.Data.SqlClient` (also
//!   `SQLAZURECONNSTR_`, `MYSQLCONNSTR_`, `POSTGRESQLCONNSTR_` and
//!   `CUSTOMCONNSTR_`, which has no provider name).
//! - Variables whose name or value is not valid Unicode are skipped.
//!
//! ```
//! use rustnet_extensions_configuration::*;
//! use rustnet_extensions_configuration_environment_variables::*;
//!
//! let source = EnvironmentVariablesConfigurationSource::from_variables(
//!     Some("MYAPP_"),
//!     [("MYAPP_Logging__LogLevel__Default", "Debug"), ("PATH", "/usr/bin")],
//! );
//! let mut builder = ConfigurationBuilder::new();
//! builder.add(source);
//! let config = builder.build()?;
//! assert_eq!(config.get("Logging:LogLevel:Default").as_deref(), Some("Debug"));
//! assert_eq!(config.get("PATH"), None);
//! # Ok::<(), rustnet_system::Exception>(())
//! ```

use rustnet_extensions_configuration::{
    ConfigurationData, ConfigurationProvider, IConfigurationBuilder, IConfigurationProvider, IConfigurationSource,
};
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::Result;
use std::sync::Arc;

const CONNECTION_STRING_PREFIXES: [(&str, Option<&str>); 5] = [
    ("MYSQLCONNSTR_", Some("MySql.Data.MySqlClient")),
    ("SQLAZURECONNSTR_", Some("System.Data.SqlClient")),
    ("SQLCONNSTR_", Some("System.Data.SqlClient")),
    ("POSTGRESQLCONNSTR_", Some("Npgsql")),
    ("CUSTOMCONNSTR_", None),
];

fn normalize(key: &str) -> String {
    key.replace("__", ":")
}

fn strip_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    rustnet_extensions_configuration::eq_ignore_case(head, prefix).then(|| &s[prefix.len()..])
}

/// `EnvironmentVariablesConfigurationSource`
#[derive(Debug, Clone, Default)]
pub struct EnvironmentVariablesConfigurationSource {
    /// `Prefix`: only variables starting with it are read (ignoring case),
    /// with the prefix removed.
    pub prefix: Option<String>,
    /// Variables to read instead of the process environment (for tests and
    /// for reading a captured environment). `None` reads `Environment::get_environment_variables`.
    pub variables: Option<Arc<[(String, String)]>>,
}

impl EnvironmentVariablesConfigurationSource {
    /// A source over the process environment.
    pub fn new(prefix: Option<&str>) -> Self {
        Self { prefix: prefix.map(str::to_owned), variables: None }
    }

    /// A source over the given variables instead of the process environment.
    pub fn from_variables<I, K, V>(prefix: Option<&str>, variables: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let variables: Vec<(String, String)> = variables.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        Self { prefix: prefix.map(str::to_owned), variables: Some(variables.into()) }
    }
}

impl IConfigurationSource for EnvironmentVariablesConfigurationSource {
    fn build(&self, _builder: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>> {
        Ok(Arc::new(EnvironmentVariablesConfigurationProvider {
            base: ConfigurationProvider::new(),
            prefix: self.prefix.clone().unwrap_or_default(),
            variables: self.variables.clone(),
        }))
    }
}

/// `EnvironmentVariablesConfigurationProvider`: reads the environment on
/// every `load` (so `IConfigurationRoot::reload` picks up changes).
#[derive(Debug)]
pub struct EnvironmentVariablesConfigurationProvider {
    base: ConfigurationProvider,
    prefix: String,
    variables: Option<Arc<[(String, String)]>>,
}

impl EnvironmentVariablesConfigurationProvider {
    fn parse<'a>(&self, variables: impl Iterator<Item = (&'a str, &'a str)>) -> ConfigurationData {
        let normalized_prefix = normalize(&self.prefix);
        let mut data = ConfigurationData::new();
        let add_if_matches = |data: &mut ConfigurationData, key: String, value: &str| {
            if let Some(rest) = strip_prefix_ignore_case(&key, &normalized_prefix) {
                data.insert(rest.to_owned(), Some(value.to_owned()));
            }
        };
        for (key, value) in variables {
            let connection = CONNECTION_STRING_PREFIXES
                .iter()
                .find_map(|(p, provider)| strip_prefix_ignore_case(key, p).map(|name| (name, *provider)));
            match connection {
                Some((name, provider)) => {
                    add_if_matches(&mut data, normalize(&format!("ConnectionStrings:{name}")), value);
                    if let Some(provider) = provider {
                        add_if_matches(
                            &mut data,
                            normalize(&format!("ConnectionStrings:{name}_ProviderName")),
                            provider,
                        );
                    }
                }
                None => {
                    // The prefix is matched before normalizing so that a
                    // prefix containing `__` keeps working.
                    if let Some(rest) = strip_prefix_ignore_case(key, &self.prefix) {
                        data.insert(normalize(rest), Some(value.to_owned()));
                    }
                }
            }
        }
        data
    }
}

impl IConfigurationProvider for EnvironmentVariablesConfigurationProvider {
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
        let data = match &self.variables {
            Some(vars) => self.parse(vars.iter().map(|(k, v)| (k.as_str(), v.as_str()))),
            None => {
                // `Environment.GetEnvironmentVariables()`, so variables set
                // with `Environment::set_environment_variable` are seen.
                let vars = rustnet_system::Environment::get_environment_variables();
                self.parse(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            }
        };
        self.base.set_data(data);
        Ok(())
    }
    fn get_child_keys(&self, earlier_keys: Vec<String>, parent_path: Option<&str>) -> Vec<String> {
        self.base.get_child_keys(earlier_keys, parent_path)
    }
    fn display_name(&self) -> String {
        if self.prefix.is_empty() {
            "EnvironmentVariablesConfigurationProvider".to_owned()
        } else {
            format!("EnvironmentVariablesConfigurationProvider Prefix: '{}'", self.prefix)
        }
    }
}

/// `EnvironmentVariablesExtensions`
pub trait EnvironmentVariablesExtensions: IConfigurationBuilder {
    /// `AddEnvironmentVariables()`: every environment variable.
    fn add_environment_variables(&mut self) -> &mut Self {
        self.add_source(Arc::new(EnvironmentVariablesConfigurationSource::new(None)));
        self
    }

    /// `AddEnvironmentVariables(prefix)`: variables starting with `prefix`
    /// (ignoring case), with the prefix removed.
    fn add_environment_variables_with_prefix(&mut self, prefix: &str) -> &mut Self {
        self.add_source(Arc::new(EnvironmentVariablesConfigurationSource::new(Some(prefix))));
        self
    }
}

impl<B: IConfigurationBuilder + ?Sized> EnvironmentVariablesExtensions for B {}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_extensions_configuration::{ConfigurationBuilder, IConfiguration, IConfigurationRoot};

    fn build(prefix: Option<&str>, vars: &[(&str, &str)]) -> Arc<rustnet_extensions_configuration::ConfigurationRoot> {
        let mut b = ConfigurationBuilder::new();
        b.add(EnvironmentVariablesConfigurationSource::from_variables(prefix, vars.iter().copied()));
        b.build().unwrap()
    }

    #[test]
    fn separators_and_prefixes() {
        let c = build(Some("app_"), &[("APP_A__B", "1"), ("app_C", "2"), ("OTHER", "3"), ("APP__X", "4")]);
        assert_eq!(c.get("a:b").as_deref(), Some("1"));
        assert_eq!(c.get("C").as_deref(), Some("2"));
        assert_eq!(c.get("OTHER"), None);
        assert_eq!(c.get("_X").as_deref(), Some("4"), "the prefix is removed before `__` is normalized, as in .NET");
        let c = build(Some("APP__"), &[("APP__X", "4")]);
        assert_eq!(c.get("X").as_deref(), Some("4"));
        let c = build(None, &[("A__B__C", "x")]);
        assert_eq!(c.get_section("A").get_section("B").get("C").as_deref(), Some("x"));
    }

    #[test]
    fn connection_strings() {
        let c = build(
            None,
            &[("SQLCONNSTR_Db", "Server=s"), ("CUSTOMCONNSTR_Cache", "redis"), ("postgresqlconnstr_Pg", "Host=h")],
        );
        assert_eq!(c.get("ConnectionStrings:Db").as_deref(), Some("Server=s"));
        assert_eq!(c.get("ConnectionStrings:Db_ProviderName").as_deref(), Some("System.Data.SqlClient"));
        assert_eq!(c.get("ConnectionStrings:Cache").as_deref(), Some("redis"));
        assert_eq!(c.get("ConnectionStrings:Cache_ProviderName"), None);
        assert_eq!(c.get("ConnectionStrings:Pg_ProviderName").as_deref(), Some("Npgsql"));
        let c = build(Some("ConnectionStrings:"), &[("SQLCONNSTR_Db", "Server=s"), ("Other", "x")]);
        assert_eq!(c.get("Db").as_deref(), Some("Server=s"));
        assert_eq!(c.get("Other"), None);
    }

    #[test]
    fn reads_the_process_environment() {
        rustnet_system::Environment::set_environment_variable("RUSTNET_ENV_TEST__VALUE", Some("42")).unwrap();
        let mut b = ConfigurationBuilder::new();
        b.add_environment_variables_with_prefix("RUSTNET_ENV_TEST__");
        let c = b.build().unwrap();
        assert_eq!(c.get("Value").as_deref(), Some("42"));
        assert_eq!(
            c.providers()[0].display_name(),
            "EnvironmentVariablesConfigurationProvider Prefix: 'RUSTNET_ENV_TEST__'"
        );
    }
}
