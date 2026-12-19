//! # rustnet-extensions-configuration-json
//!
//! `Microsoft.Extensions.Configuration.Json` for Rust: `appsettings.json`
//! and friends.
//!
//! ```
//! use rustnet_extensions_configuration::*;
//! use rustnet_extensions_configuration_file_extensions::FileConfigurationExtensions;
//! use rustnet_extensions_configuration_json::JsonConfigurationExtensions;
//!
//! let dir = std::env::temp_dir().join(format!("rustnet-json-doc-{}", std::process::id()));
//! std::fs::create_dir_all(&dir).unwrap();
//! std::fs::write(dir.join("appsettings.json"), r#"{
//!     // Comments and trailing commas are allowed.
//!     "Logging": { "LogLevel": { "Default": "Information", } },
//!     "Hosts": ["a.example", "b.example"],
//! }"#).unwrap();
//!
//! let config = ConfigurationBuilder::new()
//!     .set_base_path(&dir)
//!     .add_json_file("appsettings.json")
//!     .add_json_file_with("appsettings.Development.json", true, false) // optional, missing
//!     .build()?;
//!
//! assert_eq!(config.get("Logging:LogLevel:Default").as_deref(), Some("Information"));
//! assert_eq!(config.get("Hosts:1").as_deref(), Some("b.example"));
//! # std::fs::remove_dir_all(&dir).ok();
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! | JSON | configuration value |
//! |---|---|
//! | `"text"` | `text` |
//! | `1.50`, `-2e3` | the number as written |
//! | `true` / `false` | `True` / `False` (as .NET writes them) |
//! | `null` | no value |
//! | `{}` | the key with no value |
//! | `[]` | the key with an empty value |
//! | `[a, b]` | keys `0`, `1` |
//!
//! Keys that differ only by case are duplicates and fail to load, like in .NET.

mod parser;

pub use parser::parse as parse_json;

use rustnet_extensions_configuration::{
    ConfigurationData, ConfigurationProvider, IConfigurationBuilder, IConfigurationProvider, IConfigurationSource,
    forward_configuration_provider,
};
use rustnet_extensions_configuration_file_extensions::{FileConfigurationParser, FileConfigurationSource};
use rustnet_system::{Exception, Result};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

/// The JSON [`FileConfigurationParser`].
#[derive(Debug, Clone, Copy, Default)]
pub struct JsonConfigurationFileParser;

impl FileConfigurationParser for JsonConfigurationFileParser {
    fn provider_name(&self) -> &'static str {
        "JsonConfigurationProvider"
    }

    fn parse(&self, content: &[u8]) -> Result<ConfigurationData> {
        parser::parse(content)
    }
}

/// `JsonConfigurationSource`: a JSON file.
#[derive(Clone, Debug)]
pub struct JsonConfigurationSource {
    /// The file settings: path, optional, reload on change.
    pub file: FileConfigurationSource,
}

impl IConfigurationSource for JsonConfigurationSource {
    fn build(&self, builder: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>> {
        self.file.build_provider(builder, JsonConfigurationFileParser)
    }
}

/// `JsonStreamConfigurationSource`: JSON content already in memory.
#[derive(Clone)]
pub struct JsonStreamConfigurationSource {
    content: Arc<[u8]>,
}

impl JsonStreamConfigurationSource {
    /// A source over `content`.
    pub fn new(content: impl Into<Arc<[u8]>>) -> Self {
        Self { content: content.into() }
    }
}

impl fmt::Debug for JsonStreamConfigurationSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonStreamConfigurationSource").field("len", &self.content.len()).finish()
    }
}

impl IConfigurationSource for JsonStreamConfigurationSource {
    fn build(&self, _builder: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>> {
        Ok(Arc::new(JsonStreamConfigurationProvider {
            base: ConfigurationProvider::new(),
            content: self.content.clone(),
        }))
    }
}

/// `JsonStreamConfigurationProvider`
pub struct JsonStreamConfigurationProvider {
    base: ConfigurationProvider,
    content: Arc<[u8]>,
}

forward_configuration_provider!(JsonStreamConfigurationProvider, base, |this| {
    this.base.set_data(parser::parse(&this.content)?);
    Ok(())
});

/// `JsonConfigurationExtensions`
pub trait JsonConfigurationExtensions: IConfigurationBuilder {
    /// `AddJsonFile(path)`: a required file that does not reload.
    fn add_json_file(&mut self, path: impl Into<PathBuf>) -> &mut Self {
        self.add_json_file_with(path, false, false)
    }

    /// `AddJsonFile(path, optional, reloadOnChange)`
    fn add_json_file_with(&mut self, path: impl Into<PathBuf>, optional: bool, reload_on_change: bool) -> &mut Self {
        let mut file = FileConfigurationSource::new(path);
        file.optional = optional;
        file.reload_on_change = reload_on_change;
        self.add_json_source(file)
    }

    /// `AddJsonFile(configureSource)`: full control over the file settings
    /// (reload delay, `on_load_exception`).
    fn add_json_source(&mut self, file: FileConfigurationSource) -> &mut Self {
        self.add_source(Arc::new(JsonConfigurationSource { file }));
        self
    }

    /// `AddJsonStream(stream)`: JSON content read from `reader` now.
    fn add_json_stream(&mut self, mut reader: impl std::io::Read) -> Result<&mut Self> {
        let mut content = Vec::new();
        reader
            .read_to_end(&mut content)
            .map_err(|e| Exception::of_kind(rustnet_system::ExceptionKind::IOException, e.to_string()))?;
        self.add_source(Arc::new(JsonStreamConfigurationSource::new(content)));
        Ok(self)
    }
}

impl<B: IConfigurationBuilder + ?Sized> JsonConfigurationExtensions for B {}
