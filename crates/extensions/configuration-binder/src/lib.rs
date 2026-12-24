//! # rustnet-extensions-configuration-binder
//!
//! `Microsoft.Extensions.Configuration.Binder` for Rust: turn a
//! configuration section into a typed value with serde.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `config.Get<T>()` | [`get_as::<T>()`](ConfigurationBinder::get_as) (`get` is the indexer) |
//! | `config.Bind(instance)` | [`bind(&mut instance)`](ConfigurationBinder::bind) |
//! | `config.Bind(key, instance)` | [`bind_section(key, &mut instance)`](ConfigurationBinder::bind_section) |
//! | `config.GetValue<T>(key)` / `GetValue<T>(key, default)` | [`get_value`](ConfigurationBinder::get_value) / [`get_value_or`](ConfigurationBinder::get_value_or) |
//! | `BinderOptions.ErrorOnUnknownConfiguration` | [`BinderOptions`] |
//!
//! ```
//! use rustnet_extensions_configuration::*;
//! use rustnet_extensions_configuration_binder::ConfigurationBinder;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Default, Serialize, Deserialize)]
//! struct SmtpOptions {
//!     host: String,
//!     port: u16,
//!     use_ssl: bool,
//!     recipients: Vec<String>,
//! }
//!
//! let config = ConfigurationBuilder::new()
//!     .add_in_memory_collection([
//!         ("Smtp:Host", "smtp.example.com"),
//!         ("Smtp:Port", "587"),
//!         ("Smtp:UseSsl", "True"),
//!         ("Smtp:Recipients:0", "ops@example.com"),
//!     ])
//!     .build()?;
//!
//! let smtp: SmtpOptions = config.get_section("Smtp").get_as()?.unwrap();
//! assert_eq!((smtp.host.as_str(), smtp.port, smtp.use_ssl), ("smtp.example.com", 587, true));
//! assert_eq!(smtp.recipients, ["ops@example.com"]);
//! assert_eq!(config.get_value::<u16>("Smtp:Port")?, Some(587));
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! ## Binding rules
//!
//! - **Field names** match configuration keys ignoring case, `_` and
//!   `-`: a `use_ssl` field binds from `UseSsl`, `useSsl` or `use-ssl`.
//!   `#[serde(rename = "...")]` works as usual.
//! - **Missing keys keep the current value.** [`get_as`](ConfigurationBinder::get_as)
//!   starts from `T::default()` and [`bind`](ConfigurationBinder::bind) from
//!   the instance, so both need `Serialize` (to read the starting values) as
//!   well as `Deserialize`. Use [`deserialize`](ConfigurationBinder::deserialize)
//!   for types without `Default` or `Serialize`; then missing keys follow
//!   serde's rules (`Option` fields become `None`, `#[serde(default)]` applies).
//! - **New nested values** (an `Option<Endpoint>` that is `None`, a new
//!   map entry, an appended list item) have no starting instance, so their
//!   missing keys follow serde's rules: put `#[serde(default)]` on such
//!   structs to let partial configuration create them, the way .NET creates
//!   the object and binds what is there.
//! - **Collections append**, as in .NET: binding `Vec` items from
//!   configuration adds them after the instance's existing items. Maps
//!   merge by key. Fixed-length tuples and arrays cannot grow, so the
//!   element at `Key:2` replaces element 2.
//! - **`#[serde(alias)]`** works with [`deserialize`](ConfigurationBinder::deserialize)
//!   only: when merging, the starting value already holds the field under
//!   its real name, so configuring the alias too is a duplicate field.
//! - **Scalars** parse from strings with surrounding whitespace ignored;
//!   `bool` accepts `true`/`false` in any case, and enum variants match
//!   ignoring case. A value that does not parse fails with
//!   `InvalidOperationException` ("Failed to convert configuration value at
//!   'Smtp:Port' to type 'u16'.") whose inner `FormatException` has the
//!   parse error (the value itself is left out, in case it is a secret).
//! - **.NET's value types** (`TimeSpan`, `DateTime`, `Decimal`, `Guid`, `Uri`,
//!   ...) read what their `Parse` accepts: `"Timeout": "00:00:30"`. A `DateTime`
//!   that ends in `Z` stays UTC, where .NET converts it to local time.
//! - **Empty values** make an `Option` `None` when its content cannot be
//!   empty, like `Nullable<T>` in .NET: `"Timeout": ""` (or an environment
//!   variable `Timeout=`) sets an `Option<u64>` to `None`, also when the
//!   instance had a value. That includes structs, which .NET leaves as they
//!   are. An `Option<String>` becomes `Some("")`, and an `Option` of a `Vec`
//!   or a map keeps its items (serde treats a struct with
//!   `#[serde(flatten)]` as a map). The value is only empty if no source
//!   sets keys below it: with `"Timeout:Secs"` in `appsettings.json`,
//!   `Timeout=` in the environment has no effect, as in .NET. Without the `Option`, an empty number
//!   is an error.

mod de;
mod error;
mod node;

use de::{NodeDe, ScalarDe, Src, deserialize_root};
use node::{BaseNode, ConfigNode};
use rustnet_extensions_configuration_abstractions::IConfiguration;
use rustnet_system::Result;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// `BinderOptions`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BinderOptions {
    /// `ErrorOnUnknownConfiguration`: fail when the configuration has keys
    /// that match no field of the struct being bound.
    pub error_on_unknown_configuration: bool,
}

impl BinderOptions {
    /// The defaults: unknown keys are ignored.
    pub const fn new() -> Self {
        Self { error_on_unknown_configuration: false }
    }

    /// Sets `ErrorOnUnknownConfiguration`.
    pub const fn error_on_unknown_configuration(mut self, value: bool) -> Self {
        self.error_on_unknown_configuration = value;
        self
    }
}

fn path_of(config: &dyn IConfiguration) -> String {
    config.as_section().map(|s| s.path().to_owned()).unwrap_or_default()
}

fn bind_into<T: Serialize + DeserializeOwned>(
    config: &dyn IConfiguration,
    instance: &mut T,
    options: &BinderOptions,
) -> Result<bool> {
    let tree = ConfigNode::snapshot(config);
    if !tree.exists() {
        return Ok(false);
    }
    let path = path_of(config);
    let base = BaseNode::of(instance).map_err(|e| e.at(&path).into_exception())?;
    *instance = deserialize_root(|nulls| {
        let src = Src { base: Some(&base), config: Some(&tree), options, nulls };
        T::deserialize(NodeDe::new(src, path.clone()))
    })
    .map_err(|e| e.at(&path).into_exception())?;
    Ok(true)
}

/// `ConfigurationBinder`: binding methods for every [`IConfiguration`]
/// (roots and sections).
pub trait ConfigurationBinder: IConfiguration {
    /// `Get<T>()`: a `T::default()` with the configured values bound into
    /// it, or `None` when this section has no value and no children.
    ///
    /// Named `get_as` because `get(key)` is the configuration indexer.
    fn get_as<T: Default + Serialize + DeserializeOwned>(&self) -> Result<Option<T>> {
        self.get_as_with(BinderOptions::default())
    }

    /// `Get<T>(configureOptions)`
    fn get_as_with<T: Default + Serialize + DeserializeOwned>(&self, options: BinderOptions) -> Result<Option<T>> {
        let mut value = T::default();
        Ok(bind_into(self.upcast_configuration(), &mut value, &options)?.then_some(value))
    }

    /// Deserializes this section into `T` without a starting instance:
    /// for types that are not `Default` or `Serialize`. Missing keys follow
    /// serde's rules.
    fn deserialize<T: DeserializeOwned>(&self) -> Result<T> {
        let config = self.upcast_configuration();
        let tree = ConfigNode::snapshot(config);
        let path = path_of(config);
        let options = BinderOptions::default();
        deserialize_root(|nulls| {
            let src = Src { base: None, config: Some(&tree), options: &options, nulls };
            T::deserialize(NodeDe::new(src, path.clone()))
        })
        .map_err(|e| e.at(&path).into_exception())
    }

    /// `Bind(instance)`: sets the configured values on `instance`, leaving
    /// the rest as they are. Does nothing when the section does not exist.
    fn bind<T: Serialize + DeserializeOwned>(&self, instance: &mut T) -> Result<()> {
        bind_into(self.upcast_configuration(), instance, &BinderOptions::default()).map(|_| ())
    }

    /// `Bind(instance, configureOptions)`
    fn bind_with<T: Serialize + DeserializeOwned>(&self, instance: &mut T, options: BinderOptions) -> Result<()> {
        bind_into(self.upcast_configuration(), instance, &options).map(|_| ())
    }

    /// `Bind(key, instance)`: binds the section at `key`.
    fn bind_section<T: Serialize + DeserializeOwned>(&self, key: &str, instance: &mut T) -> Result<()> {
        let section = self.get_section(key);
        bind_into(section.upcast_configuration(), instance, &BinderOptions::default()).map(|_| ())
    }

    /// `GetValue<T>(key)`: the value at `key` converted to `T`, or `None`
    /// when there is no value.
    fn get_value<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let Some(value) = IConfiguration::get(self.upcast_configuration(), key) else { return Ok(None) };
        let path = match self.as_section() {
            Some(s) => format!("{}:{key}", s.path()),
            None => key.to_owned(),
        };
        deserialize_root(|nulls| T::deserialize(ScalarDe { value: &value, path: &path, nulls }))
            .map(Some)
            .map_err(|e| e.at(&path).into_exception())
    }

    /// `GetValue<T>(key, defaultValue)`
    fn get_value_or<T: DeserializeOwned>(&self, key: &str, default_value: T) -> Result<T> {
        Ok(self.get_value(key)?.unwrap_or(default_value))
    }
}

impl<C: IConfiguration + ?Sized> ConfigurationBinder for C {}
