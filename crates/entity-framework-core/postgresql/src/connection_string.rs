//! `NpgsqlConnectionStringBuilder`

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use rustnet_entity_framework_core_relational::{append_connection_string, parse_connection_string};
use rustnet_system::{Exception, Result};

/// `SslMode`: whether the connection is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SslMode {
    /// Never. If the server requires it, connecting fails.
    Disable,
    /// Only if the server requires it.
    Allow,
    /// If the server supports it. Somebody on the network between them can
    /// prevent it, so this is no protection.
    #[default]
    Prefer,
    /// Always, but the certificate of the server isn't checked.
    Require,
    /// Always, and the certificate must come from an authority that is
    /// trusted.
    VerifyCA,
    /// Like [`VerifyCA`](Self::VerifyCA), and the certificate must be for the
    /// host. The only mode that is safe on a network that isn't trusted.
    VerifyFull,
}

/// `ChannelBinding`: whether the password also proves that the encrypted
/// connection ends at the server, and not at somebody between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChannelBinding {
    /// Never.
    Disable,
    /// If the server supports it.
    #[default]
    Prefer,
    /// Always. If it isn't possible, connecting fails.
    Require,
}

/// `NpgsqlConnectionStringBuilder`: the parts of a connection string.
///
/// Keywords ignore case and spaces, so `SSL Mode` can also be written
/// `SslMode`.
///
/// ```
/// use rustnet_entity_framework_core_postgresql::{NpgsqlConnectionStringBuilder, SslMode};
///
/// let mut builder: NpgsqlConnectionStringBuilder = "Host=localhost;Database=blogs;Username=app".parse()?;
/// builder.ssl_mode = SslMode::VerifyFull;
/// assert_eq!(builder.to_string(), "Host=localhost;Database=blogs;Username=app;SSL Mode=VerifyFull");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NpgsqlConnectionStringBuilder {
    /// `Host`, also `Server`: the name or address of the server, or the
    /// directory of its Unix domain socket, which starts with `/`.
    pub host: String,
    /// `Port`
    pub port: u16,
    /// `Database`, also `DB`. The default is the user name.
    pub database: Option<String>,
    /// `Username`, also `User Id` or `UID`. The default is the environment
    /// variable `PGUSER`, or else the user of the operating system.
    pub username: Option<String>,
    /// `Password`, also `PWD`. The default is the environment variable
    /// `PGPASSWORD`.
    pub password: Option<String>,
    /// `Application Name`: what the server shows for the connection.
    pub application_name: Option<String>,
    /// `Search Path`: the schemas for names without one.
    pub search_path: Option<String>,
    /// `Timezone`: the time zone of the session.
    pub timezone: Option<String>,
    /// `Options`: command-line options for the session, such as
    /// `-c lock_timeout=1000`.
    pub options: Option<String>,
    /// `SSL Mode`
    pub ssl_mode: SslMode,
    /// `Root Certificate`: a PEM file with the authorities to trust instead of
    /// those of the operating system.
    pub root_certificate: Option<PathBuf>,
    /// `SSL Certificate`: a PEM file with the certificate that identifies the
    /// client.
    pub ssl_certificate: Option<PathBuf>,
    /// `SSL Key`: a PEM file with the key of
    /// [`ssl_certificate`](Self::ssl_certificate), without a password. The
    /// default is that file.
    pub ssl_key: Option<PathBuf>,
    /// `Channel Binding`
    pub channel_binding: ChannelBinding,
    /// `Pooling`: whether closed connections are kept for the next one.
    pub pooling: bool,
    /// `Minimum Pool Size`: how many connections stay open when they aren't
    /// used.
    pub min_pool_size: u32,
    /// `Maximum Pool Size`: how many connections can be used at once.
    pub max_pool_size: u32,
    /// `Connection Idle Lifetime`: after how many seconds a connection that
    /// isn't used is closed.
    pub connection_idle_lifetime: u32,
    /// `Connection Lifetime`: how many seconds old a connection can get before
    /// the pool replaces it; 0 for no limit.
    pub connection_lifetime: u32,
    /// `Timeout`: how many seconds connecting can take, including the wait for
    /// a place in the pool; 0 for no limit.
    pub timeout: u32,
    /// `Command Timeout`: how many seconds a statement can take; 0 for no
    /// limit.
    pub command_timeout: u32,
    /// `Cancellation Timeout`: how many milliseconds the server has to stop a
    /// statement that timed out or was canceled, before the connection is
    /// closed; 0 for no limit, and -1 to close it at once.
    pub cancellation_timeout: i32,
    /// `Max Auto Prepare`: how many statements each connection keeps prepared;
    /// 0 for none. Not for use with a pooler such as PgBouncer that gives
    /// every transaction another connection.
    pub max_auto_prepare: u32,
    /// `Auto Prepare Min Usages`: how often a statement has to run before it
    /// is kept prepared.
    pub auto_prepare_min_usages: u32,
    /// `Include Error Detail`: whether exceptions have the detail that the
    /// server gives, which can contain confidential values.
    pub include_error_detail: bool,
}

impl Default for NpgsqlConnectionStringBuilder {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 5432,
            database: None,
            username: None,
            password: None,
            application_name: None,
            search_path: None,
            timezone: None,
            options: None,
            ssl_mode: SslMode::default(),
            root_certificate: None,
            ssl_certificate: None,
            ssl_key: None,
            channel_binding: ChannelBinding::default(),
            pooling: true,
            min_pool_size: 0,
            max_pool_size: 100,
            connection_idle_lifetime: 300,
            connection_lifetime: 3600,
            timeout: 15,
            command_timeout: 30,
            cancellation_timeout: 2000,
            max_auto_prepare: 0,
            auto_prepare_min_usages: 5,
            include_error_detail: false,
        }
    }
}

impl NpgsqlConnectionStringBuilder {
    /// `new NpgsqlConnectionStringBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    /// Fills in what has a default outside of the connection string, and
    /// checks the rest.
    pub(crate) fn resolve(mut self) -> Result<Self> {
        let is_missing = |value: &Option<String>| value.as_ref().is_none_or(String::is_empty);
        if self.host.is_empty() {
            return Err(Exception::argument("connection_string", "Host can't be null"));
        }
        if self.host.contains(',') {
            return Err(Exception::not_supported("Connecting to one of several hosts isn't supported."));
        }
        if !self.host.starts_with('/') {
            // `[::1]:port`, `host:port`, but not an IPv6 address alone.
            if let Some((host, rest)) = self.host.strip_prefix('[').and_then(|host| host.split_once(']')) {
                if !rest.is_empty() {
                    let port = rest.strip_prefix(':').and_then(|port| port.parse().ok());
                    self.port = port.ok_or_else(|| invalid_value("Host", &self.host))?;
                }
                self.host = host.to_owned();
            } else if let Some((host, port)) = self.host.split_once(':').filter(|(_, port)| !port.contains(':')) {
                self.port = port.parse().map_err(|_| invalid_value("Host", &self.host))?;
                self.host = host.to_owned();
            }
        }
        if is_missing(&self.username) {
            let user = std::env::var("PGUSER").ok().filter(|user| !user.is_empty());
            self.username = Some(user.unwrap_or_else(rustnet_system::Environment::user_name));
        }
        if is_missing(&self.password) {
            self.password = std::env::var("PGPASSWORD").ok().filter(|password| !password.is_empty());
        }
        if is_missing(&self.database) {
            self.database.clone_from(&self.username);
        }
        if self.max_pool_size == 0 || self.min_pool_size > self.max_pool_size {
            return Err(Exception::argument(
                "connection_string",
                format!(
                    "Connection can't have 'Max Pool Size' {} under 'Min Pool Size' {}",
                    self.max_pool_size, self.min_pool_size
                ),
            ));
        }
        for text in [&self.database, &self.username, &self.application_name, &self.search_path, &self.timezone]
            .into_iter()
            .chain([&self.options, &self.password])
            .flatten()
        {
            // It would end the value in the protocol.
            if text.contains('\0') {
                return Err(Exception::argument("connection_string", "A value can't contain a null character."));
            }
        }
        Ok(self)
    }

    pub(crate) fn username(&self) -> &str {
        self.username.as_deref().unwrap_or_default()
    }

    pub(crate) fn database(&self) -> &str {
        self.database.as_deref().unwrap_or_default()
    }

    fn write(&self, with_password: bool) -> String {
        let default = Self::default();
        let mut text = String::new();
        let mut append = |keyword: &str, value: Option<String>| {
            if let Some(value) = value {
                append_connection_string(&mut text, keyword, &value);
            }
        };
        fn changed<T: PartialEq + ToString>(value: &T, default: &T) -> Option<String> {
            (value != default).then(|| value.to_string())
        }
        let path = |path: &Option<PathBuf>| path.as_ref().map(|path| path.to_string_lossy().into_owned());
        let name = |value: bool| if value { "True".to_owned() } else { "False".to_owned() };
        append("Host", changed(&self.host, &default.host));
        append("Port", changed(&self.port, &default.port));
        append("Database", self.database.clone());
        append("Username", self.username.clone());
        append("Password", self.password.clone().filter(|_| with_password));
        append("Application Name", self.application_name.clone());
        append("Search Path", self.search_path.clone());
        append("Timezone", self.timezone.clone());
        append("Options", self.options.clone());
        append("SSL Mode", (self.ssl_mode != default.ssl_mode).then(|| format!("{:?}", self.ssl_mode)));
        append("Root Certificate", path(&self.root_certificate));
        append("SSL Certificate", path(&self.ssl_certificate));
        append("SSL Key", path(&self.ssl_key));
        let is_changed = self.channel_binding != default.channel_binding;
        append("Channel Binding", is_changed.then(|| format!("{:?}", self.channel_binding)));
        append("Pooling", (!self.pooling).then(|| name(false)));
        append("Minimum Pool Size", changed(&self.min_pool_size, &default.min_pool_size));
        append("Maximum Pool Size", changed(&self.max_pool_size, &default.max_pool_size));
        append("Connection Idle Lifetime", changed(&self.connection_idle_lifetime, &default.connection_idle_lifetime));
        append("Connection Lifetime", changed(&self.connection_lifetime, &default.connection_lifetime));
        append("Timeout", changed(&self.timeout, &default.timeout));
        append("Command Timeout", changed(&self.command_timeout, &default.command_timeout));
        append("Cancellation Timeout", changed(&self.cancellation_timeout, &default.cancellation_timeout));
        append("Max Auto Prepare", changed(&self.max_auto_prepare, &default.max_auto_prepare));
        append("Auto Prepare Min Usages", changed(&self.auto_prepare_min_usages, &default.auto_prepare_min_usages));
        append("Include Error Detail", self.include_error_detail.then(|| name(true)));
        text
    }

    /// The connection string without the password, which must not end up in a
    /// log.
    pub(crate) fn without_password(&self) -> String {
        self.write(false)
    }
}

fn invalid_value(keyword: &str, value: &str) -> Exception {
    Exception::argument("connection_string", format!("Couldn't set {keyword} to '{value}'"))
}

fn parse_bool(keyword: &str, value: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" => Ok(true),
        "false" | "no" => Ok(false),
        _ => Err(invalid_value(keyword, value)),
    }
}

fn parse_number<T: FromStr>(keyword: &str, value: &str) -> Result<T> {
    value.trim().parse().map_err(|_| invalid_value(keyword, value))
}

/// `new NpgsqlConnectionStringBuilder(connectionString)`
impl FromStr for NpgsqlConnectionStringBuilder {
    type Err = Exception;

    fn from_str(connection_string: &str) -> Result<Self> {
        let mut builder = Self::default();
        for (keyword, value) in parse_connection_string(connection_string)? {
            let name = keyword.replace(' ', "").to_ascii_lowercase();
            let text = || Some(value.clone()).filter(|v| !v.is_empty());
            let path = || text().map(PathBuf::from);
            match name.as_str() {
                "host" | "server" => builder.host = value,
                "port" => builder.port = parse_number(&keyword, &value)?,
                "database" | "db" => builder.database = text(),
                "username" | "userid" | "uid" => builder.username = text(),
                "password" | "pwd" | "psw" => builder.password = text(),
                "applicationname" => builder.application_name = text(),
                "searchpath" => builder.search_path = text(),
                "timezone" => builder.timezone = text(),
                "options" => builder.options = text(),
                "sslmode" => {
                    builder.ssl_mode = match value.replace('-', "").to_ascii_lowercase().as_str() {
                        "disable" => SslMode::Disable,
                        "allow" => SslMode::Allow,
                        "prefer" => SslMode::Prefer,
                        "require" => SslMode::Require,
                        "verifyca" => SslMode::VerifyCA,
                        "verifyfull" => SslMode::VerifyFull,
                        _ => return Err(invalid_value(&keyword, &value)),
                    }
                }
                "rootcertificate" => builder.root_certificate = path(),
                "sslcertificate" => builder.ssl_certificate = path(),
                "sslkey" => builder.ssl_key = path(),
                "channelbinding" => {
                    builder.channel_binding = match value.to_ascii_lowercase().as_str() {
                        "disable" => ChannelBinding::Disable,
                        "prefer" => ChannelBinding::Prefer,
                        "require" => ChannelBinding::Require,
                        _ => return Err(invalid_value(&keyword, &value)),
                    }
                }
                "pooling" => builder.pooling = parse_bool(&keyword, &value)?,
                "minimumpoolsize" | "minpoolsize" => builder.min_pool_size = parse_number(&keyword, &value)?,
                "maximumpoolsize" | "maxpoolsize" => builder.max_pool_size = parse_number(&keyword, &value)?,
                "connectionidlelifetime" => builder.connection_idle_lifetime = parse_number(&keyword, &value)?,
                "connectionlifetime" | "loadbalancetimeout" => {
                    builder.connection_lifetime = parse_number(&keyword, &value)?;
                }
                "timeout" => builder.timeout = parse_number(&keyword, &value)?,
                "commandtimeout" => builder.command_timeout = parse_number(&keyword, &value)?,
                "cancellationtimeout" => builder.cancellation_timeout = parse_number(&keyword, &value)?,
                "maxautoprepare" => builder.max_auto_prepare = parse_number(&keyword, &value)?,
                "autoprepareminusages" => builder.auto_prepare_min_usages = parse_number(&keyword, &value)?,
                "includeerrordetail" => builder.include_error_detail = parse_bool(&keyword, &value)?,
                // Has had no effect since Npgsql 8, but is in many connection
                // strings.
                "trustservercertificate" => {
                    parse_bool(&keyword, &value)?;
                }
                _ => {
                    return Err(Exception::argument(
                        "connection_string",
                        format!("Couldn't set {}: the keyword is not supported.", keyword.to_ascii_lowercase()),
                    ));
                }
            }
        }
        Ok(builder)
    }
}

/// `ConnectionString`: the keywords that don't have their default, with the
/// password.
impl fmt::Display for NpgsqlConnectionStringBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.write(true))
    }
}

/// Doesn't show the password.
impl fmt::Debug for NpgsqlConnectionStringBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("NpgsqlConnectionStringBuilder").field(&self.without_password()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<NpgsqlConnectionStringBuilder> {
        text.parse()
    }

    #[test]
    fn round_trips() {
        let text = "Host=db;Port=5433;Database=\"a;b\";Username=u;Password=p;Application Name=app;Search \
                    Path=x;Timezone=UTC;Options=-c;SSL Mode=VerifyFull;Root Certificate=ca.pem;SSL \
                    Certificate=c.pem;SSL Key=k.pem;Channel Binding=Require;Pooling=False;Minimum Pool \
                    Size=1;Maximum Pool Size=2;Connection Idle Lifetime=3;Connection \
                    Lifetime=4;Timeout=5;Command Timeout=6;Cancellation Timeout=-1;Max Auto Prepare=8;Auto \
                    Prepare Min Usages=9;Include Error Detail=True";
        let builder = parse(text).unwrap();
        assert_eq!(builder.to_string(), text);
        assert_eq!((builder.port, builder.database()), (5433, "a;b"));
        assert_eq!(parse(&builder.to_string()).unwrap(), builder);
        assert_eq!(NpgsqlConnectionStringBuilder::new().to_string(), "");
        let other = parse("server=h;UID=u;pwd=p;SslMode=verify-full;MaxPoolSize=7;Trust Server Certificate=true");
        assert_eq!(other.unwrap().to_string(), "Host=h;Username=u;Password=p;SSL Mode=VerifyFull;Maximum Pool Size=7");
    }

    #[test]
    fn the_password_is_only_in_the_connection_string() {
        let builder = parse("Host=h;Password=secret").unwrap();
        assert!(builder.to_string().contains("secret"));
        assert!(!format!("{builder:?}").contains("secret") && !builder.without_password().contains("secret"));
    }

    #[test]
    fn mistakes_are_errors() {
        for text in ["Hots=h", "Port=x", "Port=99999", "SSL Mode=On", "Pooling=1", "Timeout=-1", "Host"] {
            assert!(parse(text).is_err(), "{text}");
        }
        for text in ["", "Host=a,b", "Host=a:b", "Host=[::1]x", "Host=a;Max Pool Size=0", "Host=a;Min Pool Size=101"] {
            assert!(parse(text).unwrap().resolve().is_err(), "{text}");
        }
    }

    #[test]
    fn defaults_are_filled_in() {
        let builder = parse("Host=db:5433;Username=u").unwrap().resolve().unwrap();
        assert_eq!((builder.host.as_str(), builder.port, builder.database()), ("db", 5433, "u"));
        let builder = parse("Host=::1;Username=u;Database=d").unwrap().resolve().unwrap();
        assert_eq!((builder.host.as_str(), builder.port, builder.database()), ("::1", 5432, "d"));
        for (text, port) in [("Host=[::1]", 5432), ("Host=[::1]:5433", 5433)] {
            let builder = parse(text).unwrap().resolve().unwrap();
            assert_eq!((builder.host.as_str(), builder.port), ("::1", port));
        }
        let builder = parse("Host=/var/run:x").unwrap().resolve().unwrap();
        assert_eq!((builder.host.as_str(), builder.port), ("/var/run:x", 5432));
        assert!(!builder.username().is_empty());
    }
}
