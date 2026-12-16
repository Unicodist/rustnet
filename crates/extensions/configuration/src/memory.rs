//! The in-memory provider.

use crate::{ConfigurationData, ConfigurationProvider, forward_configuration_provider};
use rustnet_extensions_configuration_abstractions::{
    IConfigurationBuilder, IConfigurationProvider, IConfigurationSource,
};
use rustnet_system::Result;
use std::sync::Arc;

/// `MemoryConfigurationSource`: key/value pairs held in memory.
#[derive(Debug, Clone, Default)]
pub struct MemoryConfigurationSource {
    /// `InitialData`
    pub initial_data: Vec<(String, Option<String>)>,
}

impl IConfigurationSource for MemoryConfigurationSource {
    fn build(&self, _builder: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>> {
        Ok(Arc::new(MemoryConfigurationProvider::new(self)))
    }
}

/// `MemoryConfigurationProvider`: serves the source's data. `load` keeps
/// the current data (including values set since), as in .NET.
#[derive(Debug)]
pub struct MemoryConfigurationProvider {
    base: ConfigurationProvider,
}

impl MemoryConfigurationProvider {
    /// `new MemoryConfigurationProvider(source)`
    pub fn new(source: &MemoryConfigurationSource) -> Self {
        let data: ConfigurationData = source.initial_data.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        Self { base: ConfigurationProvider::with_data(data) }
    }

    /// `Add(key, value)`
    pub fn add(&self, key: &str, value: Option<&str>) {
        self.base.set(key, value);
    }
}

forward_configuration_provider!(MemoryConfigurationProvider, base, |_this| Ok(()));

/// Something that can be a configuration value: `&str`, `String`, or an
/// `Option` of either (`None` is a null value).
pub trait IntoConfigurationValue {
    /// The value as stored by a provider.
    fn into_configuration_value(self) -> Option<String>;
}

impl IntoConfigurationValue for &str {
    fn into_configuration_value(self) -> Option<String> {
        Some(self.to_owned())
    }
}

impl IntoConfigurationValue for String {
    fn into_configuration_value(self) -> Option<String> {
        Some(self)
    }
}

impl IntoConfigurationValue for &String {
    fn into_configuration_value(self) -> Option<String> {
        Some(self.clone())
    }
}

impl<T: IntoConfigurationValue> IntoConfigurationValue for Option<T> {
    fn into_configuration_value(self) -> Option<String> {
        self.and_then(IntoConfigurationValue::into_configuration_value)
    }
}

/// `MemoryConfigurationBuilderExtensions`
pub trait MemoryConfigurationBuilderExtensions: IConfigurationBuilder {
    /// `AddInMemoryCollection(initialData)`: any iterator of `(key, value)`
    /// pairs, such as an array, a `Vec` or a `HashMap`.
    fn add_in_memory_collection<I, K, V>(&mut self, initial_data: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: IntoConfigurationValue,
    {
        let initial_data = initial_data.into_iter().map(|(k, v)| (k.into(), v.into_configuration_value())).collect();
        self.add_source(Arc::new(MemoryConfigurationSource { initial_data }));
        self
    }

    /// `AddInMemoryCollection()`: an empty in-memory provider, to `set`
    /// values into later.
    fn add_in_memory(&mut self) -> &mut Self {
        self.add_source(Arc::new(MemoryConfigurationSource::default()));
        self
    }
}

impl<B: IConfigurationBuilder + ?Sized> MemoryConfigurationBuilderExtensions for B {}
