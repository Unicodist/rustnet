//! `SqliteConnectionStringBuilder`

use std::fmt;
use std::str::FromStr;

use rustnet_entity_framework_core_relational::{append_connection_string, parse_connection_string};
use rustnet_system::{Exception, Result};

/// `SqliteOpenMode`: how a database is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SqliteOpenMode {
    /// Reads and writes, and creates the database if it doesn't exist.
    #[default]
    ReadWriteCreate,
    /// Reads and writes. The database must exist.
    ReadWrite,
    /// Only reads. The database must exist.
    ReadOnly,
    /// A database in memory. With [`SqliteCacheMode::Shared`], connections
    /// with the same data source share it.
    Memory,
}

/// `SqliteCacheMode`: whether connections of the process share a cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SqliteCacheMode {
    /// The default of the SQLite library.
    #[default]
    Default,
    /// Every connection has its own cache.
    Private,
    /// Connections share a cache, which changes how they lock tables. Don't
    /// combine it with write-ahead logging.
    Shared,
}

/// `SqliteConnectionStringBuilder`: the parts of a connection string.
///
/// ```
/// use rustnet_entity_framework_core_sqlite::{SqliteConnectionStringBuilder, SqliteOpenMode};
///
/// let mut builder: SqliteConnectionStringBuilder = "Data Source=blogs.db".parse()?;
/// builder.mode = SqliteOpenMode::ReadOnly;
/// assert_eq!(builder.to_string(), "Data Source=blogs.db;Mode=ReadOnly");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SqliteConnectionStringBuilder {
    /// `Data Source`, also `DataSource` or `Filename`: the path of the file,
    /// a `file:` URI, or `:memory:`. Empty for a temporary file.
    pub data_source: String,
    /// `Mode`
    pub mode: SqliteOpenMode,
    /// `Cache`
    pub cache: SqliteCacheMode,
    /// `Foreign Keys`: whether foreign keys are enforced. `None` is the
    /// default, which is yes.
    pub foreign_keys: Option<bool>,
    /// `Recursive Triggers`
    pub recursive_triggers: bool,
    /// `Default Timeout`, also `Command Timeout`: how many seconds a statement
    /// waits for another connection that has locked the database; 0 for no
    /// limit.
    pub default_timeout: u32,
    /// `Pooling`: whether closed connections are kept for the next one.
    pub pooling: bool,
    /// `Vfs`: the virtual file system.
    pub vfs: Option<String>,
}

impl Default for SqliteConnectionStringBuilder {
    fn default() -> Self {
        Self {
            data_source: String::new(),
            mode: SqliteOpenMode::default(),
            cache: SqliteCacheMode::default(),
            foreign_keys: None,
            recursive_triggers: false,
            default_timeout: 30,
            pooling: true,
            vfs: None,
        }
    }
}

impl SqliteConnectionStringBuilder {
    /// `new SqliteConnectionStringBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the database ends with its last connection.
    pub(crate) fn is_in_memory(&self) -> bool {
        let is_memory_uri = || {
            let uri = self.data_source.to_ascii_lowercase();
            uri.starts_with("file:") && (uri.contains(":memory:") || uri.contains("mode=memory"))
        };
        self.mode == SqliteOpenMode::Memory || self.data_source == ":memory:" || is_memory_uri()
    }

    /// Whether closed connections are kept. Not those of a database that
    /// would live on with them.
    pub(crate) fn is_pooled(&self) -> bool {
        self.pooling && !self.is_in_memory() && !self.data_source.is_empty()
    }
}

fn invalid_value(keyword: &str, value: &str) -> Exception {
    Exception::argument(
        "connection_string",
        format!("Invalid value '{value}' for the connection string keyword '{keyword}'."),
    )
}

fn parse_bool(keyword: &str, value: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(invalid_value(keyword, value)),
    }
}

/// `new SqliteConnectionStringBuilder(connectionString)`
impl FromStr for SqliteConnectionStringBuilder {
    type Err = Exception;

    fn from_str(connection_string: &str) -> Result<Self> {
        let mut builder = Self::default();
        for (keyword, value) in parse_connection_string(connection_string)? {
            match keyword.to_ascii_lowercase().as_str() {
                "data source" | "datasource" | "filename" => builder.data_source = value,
                "mode" => {
                    builder.mode = match value.to_ascii_lowercase().as_str() {
                        "readwritecreate" => SqliteOpenMode::ReadWriteCreate,
                        "readwrite" => SqliteOpenMode::ReadWrite,
                        "readonly" => SqliteOpenMode::ReadOnly,
                        "memory" => SqliteOpenMode::Memory,
                        _ => return Err(invalid_value(&keyword, &value)),
                    }
                }
                "cache" => {
                    builder.cache = match value.to_ascii_lowercase().as_str() {
                        "default" => SqliteCacheMode::Default,
                        "private" => SqliteCacheMode::Private,
                        "shared" => SqliteCacheMode::Shared,
                        _ => return Err(invalid_value(&keyword, &value)),
                    }
                }
                "foreign keys" => builder.foreign_keys = Some(parse_bool(&keyword, &value)?),
                "recursive triggers" => builder.recursive_triggers = parse_bool(&keyword, &value)?,
                "default timeout" | "command timeout" => {
                    builder.default_timeout = value.parse().map_err(|_| invalid_value(&keyword, &value))?;
                }
                "pooling" => builder.pooling = parse_bool(&keyword, &value)?,
                "vfs" => builder.vfs = Some(value).filter(|v| !v.is_empty()),
                // Opening the database without the password would create one
                // that isn't encrypted.
                "password" if value.is_empty() => {}
                "password" => {
                    return Err(Exception::not_supported(
                        "You specified a password in the connection string, but the native SQLite library doesn't \
                         support encryption.",
                    ));
                }
                _ => {
                    return Err(Exception::argument(
                        "connection_string",
                        format!(
                            "Connection string keyword '{}' is not supported. For a possible alternative, see \
                             https://go.microsoft.com/fwlink/?linkid=2142181.",
                            keyword.to_ascii_lowercase()
                        ),
                    ));
                }
            }
        }
        Ok(builder)
    }
}

/// `ConnectionString`: the keywords that don't have their default.
impl fmt::Display for SqliteConnectionStringBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let default = Self::default();
        let name = |value: bool| if value { "True" } else { "False" };
        let mut text = String::new();
        if self.data_source != default.data_source {
            append_connection_string(&mut text, "Data Source", &self.data_source);
        }
        if self.mode != default.mode {
            append_connection_string(&mut text, "Mode", &format!("{:?}", self.mode));
        }
        if self.cache != default.cache {
            append_connection_string(&mut text, "Cache", &format!("{:?}", self.cache));
        }
        if let Some(foreign_keys) = self.foreign_keys {
            append_connection_string(&mut text, "Foreign Keys", name(foreign_keys));
        }
        if self.recursive_triggers {
            append_connection_string(&mut text, "Recursive Triggers", name(true));
        }
        if self.default_timeout != default.default_timeout {
            append_connection_string(&mut text, "Default Timeout", &self.default_timeout.to_string());
        }
        if !self.pooling {
            append_connection_string(&mut text, "Pooling", name(false));
        }
        if let Some(vfs) = &self.vfs {
            append_connection_string(&mut text, "Vfs", vfs);
        }
        f.write_str(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let text = "Data Source=\"a;b.db\";Mode=Memory;Cache=Shared;Foreign Keys=False;Recursive Triggers=True;Default \
                    Timeout=5;Pooling=False;Vfs=unix";
        let builder: SqliteConnectionStringBuilder = text.parse().unwrap();
        assert_eq!(builder.data_source, "a;b.db");
        assert_eq!((builder.mode, builder.cache), (SqliteOpenMode::Memory, SqliteCacheMode::Shared));
        assert_eq!((builder.foreign_keys, builder.default_timeout), (Some(false), 5));
        assert_eq!(builder.to_string(), text);
        assert_eq!("filename=x".parse::<SqliteConnectionStringBuilder>().unwrap().to_string(), "Data Source=x");
        assert_eq!(SqliteConnectionStringBuilder::new().to_string(), "");
    }

    #[test]
    fn databases_that_end_with_their_connection_are_not_pooled() {
        let is_pooled = |text: &str| text.parse::<SqliteConnectionStringBuilder>().unwrap().is_pooled();
        assert!(is_pooled("Data Source=a.db") && is_pooled("Data Source=file:a.db?cache=private"));
        for text in [
            "",
            "Data Source=:memory:",
            "Data Source=a;Mode=Memory;Cache=Shared",
            "Data Source=file::memory:",
            "Data Source=file:a?mode=memory&cache=shared",
            "Data Source=a.db;Pooling=False",
        ] {
            assert!(!is_pooled(text), "{text}");
        }
    }

    #[test]
    fn mistakes() {
        for (text, message) in [
            ("Server=x", "keyword 'server' is not supported"),
            ("Mode=Fast", "Invalid value 'Fast' for the connection string keyword 'Mode'"),
            ("Pooling=maybe", "Invalid value 'maybe'"),
            ("Default Timeout=-1", "Invalid value '-1'"),
            ("Data Source=x;Password=secret", "doesn't support encryption"),
            ("blogs.db", "does not conform"),
        ] {
            let error = text.parse::<SqliteConnectionStringBuilder>().unwrap_err();
            assert!(error.message().contains(message), "{text}: {error}");
            assert!(!error.message().contains("secret"));
        }
    }
}
