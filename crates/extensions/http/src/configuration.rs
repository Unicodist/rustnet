//! `SocketsHttpHandlerConfiguration`: handler settings from `IConfiguration`.

use rustnet_extensions_configuration_abstractions::IConfiguration;
use rustnet_net_http::{DecompressionMethods, SocketsHttpHandler};
use rustnet_system::{Exception, ExceptionKind, IParsable, Result, TimeSpan};

pub(crate) fn configure_handler(handler: &mut SocketsHttpHandler, configuration: &dyn IConfiguration) -> Result<()> {
    if let Some(value) = read(configuration, "AllowAutoRedirect", parse_bool)? {
        handler.set_allow_auto_redirect(value);
    }
    if let Some(value) = read(configuration, "AutomaticDecompression", parse_decompression)? {
        handler.set_automatic_decompression(value);
    }
    if let Some(value) = read(configuration, "ConnectTimeout", TimeSpan::parse)? {
        handler.set_connect_timeout(value)?;
    }
    if let Some(value) = read(configuration, "MaxAutomaticRedirections", parse_count)? {
        handler.set_max_automatic_redirections(value)?;
    }
    if let Some(value) = read(configuration, "MaxConnectionsPerServer", parse_count)? {
        handler.set_max_connections_per_server(value as usize)?;
    }
    if let Some(value) = read(configuration, "MaxResponseHeadersLength", parse_count)? {
        handler.set_max_response_headers_length(value as usize)?;
    }
    if let Some(value) = read(configuration, "PooledConnectionIdleTimeout", TimeSpan::parse)? {
        handler.set_pooled_connection_idle_timeout(value)?;
    }
    if let Some(value) = read(configuration, "PooledConnectionLifetime", TimeSpan::parse)? {
        handler.set_pooled_connection_lifetime(value)?;
    }
    if let Some(value) = read(configuration, "UseCookies", parse_bool)? {
        handler.set_use_cookies(value);
    }
    if let Some(value) = read(configuration, "UseProxy", parse_bool)? {
        handler.set_use_proxy(value);
    }
    Ok(())
}

/// The parsed value of `key`; its error says which key is wrong.
fn read<T>(configuration: &dyn IConfiguration, key: &str, parse: impl Fn(&str) -> Result<T>) -> Result<Option<T>> {
    let Some(value) = configuration.get(key) else { return Ok(None) };
    parse(value.trim()).map(Some).map_err(|error| {
        Exception::invalid_operation(format!(
            "The value '{value}' of the SocketsHttpHandler setting '{key}' is invalid."
        ))
        .with_inner(error)
    })
}

fn parse_count(value: &str) -> Result<u32> {
    u32::parse_provider(value, None)
}

fn parse_bool(value: &str) -> Result<bool> {
    match value {
        _ if value.eq_ignore_ascii_case("true") => Ok(true),
        _ if value.eq_ignore_ascii_case("false") => Ok(false),
        _ => Err(Exception::of_kind(
            ExceptionKind::FormatException,
            format!("String '{value}' was not recognized as a valid Boolean."),
        )),
    }
}

/// `Enum.Parse<DecompressionMethods>(value, ignoreCase: true)`
fn parse_decompression(value: &str) -> Result<DecompressionMethods> {
    value.split(',').map(str::trim).try_fold(DecompressionMethods::NONE, |methods, name| {
        let names = [
            ("None", DecompressionMethods::NONE),
            ("GZip", DecompressionMethods::GZIP),
            ("Deflate", DecompressionMethods::DEFLATE),
            ("Brotli", DecompressionMethods::BROTLI),
            ("All", DecompressionMethods::ALL),
        ];
        match names.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)) {
            Some((_, method)) => Ok(methods | *method),
            None => Err(Exception::argument("value", format!("Requested value '{name}' was not found."))),
        }
    })
}
