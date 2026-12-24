//! `BindingAddress`: the URLs a server listens on.

use crate::options::ListenOptions;
use rustnet_extensions_logging_abstractions::{ILogger, log_information};
use rustnet_system::{Exception, ExceptionKind, Result};
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use tokio::net::TcpListener;

/// Parses `http://host:port`. A host that is neither an address nor
/// `localhost` (such as `*`, `+` or a name) means every address, as in .NET.
pub(crate) fn parse(url: &str) -> Result<ListenOptions> {
    let invalid = || Exception::format(format!("Invalid url: '{url}'"));
    let (scheme, rest) = url.trim().split_once("://").ok_or_else(invalid)?;
    if scheme.eq_ignore_ascii_case("https") {
        return Err(Exception::of_kind(
            ExceptionKind::NotSupportedException,
            format!(
                "Cannot listen on '{url}': HTTPS is not supported yet. Use an http:// address, behind a TLS proxy."
            ),
        ));
    }
    if !scheme.eq_ignore_ascii_case("http") {
        return Err(Exception::invalid_operation(format!("Unrecognized scheme in server address '{url}'.")));
    }
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !path.is_empty() {
        return Err(Exception::invalid_operation(
            "A path base can only be configured using IApplicationBuilder::use_path_base().",
        ));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port.parse().map_err(|_| invalid())?),
        _ => (authority, 80),
    };
    if host.is_empty() {
        return Err(invalid());
    }
    if host.eq_ignore_ascii_case("localhost") {
        return Ok(ListenOptions::Localhost(port));
    }
    let address = match host.strip_prefix('[').and_then(|host| host.strip_suffix(']')) {
        Some(v6) => Some(IpAddr::V6(v6.parse().map_err(|_| invalid())?)),
        None => host.parse().ok(),
    };
    Ok(match address {
        Some(address) => ListenOptions::Address(SocketAddr::new(address, port)),
        None => ListenOptions::AnyIp(port),
    })
}

/// Opens the sockets for `endpoint`, and says at which URL they listen.
pub(crate) fn bind(endpoint: ListenOptions, logger: &dyn ILogger) -> Result<(Vec<TcpListener>, String)> {
    let failed = |url: String, error: io::Error| {
        let reason = match error.kind() {
            io::ErrorKind::AddrInUse => "address already in use".to_owned(),
            _ => error.to_string(),
        };
        Exception::io(format!("Failed to bind to address {url}: {reason}.")).with_inner(error.into())
    };
    let bound = |listener: TcpListener, address: SocketAddr| {
        let address = listener.local_addr().unwrap_or(address);
        (vec![listener], format!("http://{address}"))
    };
    match endpoint {
        ListenOptions::Address(address) => match listen(address) {
            Ok(listener) => Ok(bound(listener, address)),
            Err(error) => Err(failed(format!("http://{address}"), error)),
        },
        ListenOptions::AnyIp(port) => {
            let v6 = SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), port);
            let v4 = SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port);
            match listen(v6) {
                Ok(listener) => Ok(bound(listener, v6)),
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => Err(failed(format!("http://{v6}"), error)),
                // This machine has no IPv6.
                Err(_) => match listen(v4) {
                    Ok(listener) => Ok(bound(listener, v4)),
                    Err(error) => Err(failed(format!("http://{v4}"), error)),
                },
            }
        }
        ListenOptions::Localhost(0) => Err(Exception::invalid_operation(
            "Dynamic port binding is not supported when binding to localhost. You must either bind to 127.0.0.1:0 or \
             [::1]:0, or both.",
        )),
        ListenOptions::Localhost(port) => {
            let v4 = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
            let v6 = SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port);
            let mut listeners = Vec::with_capacity(2);
            let mut last_error = None;
            for (address, interface) in [(v4, "IPv4 loopback"), (v6, "IPv6 loopback")] {
                match listen(address) {
                    Ok(listener) => listeners.push(listener),
                    // Another process has the port: requests could go to it.
                    Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                        return Err(failed(format!("http://{address}"), error));
                    }
                    Err(error) => {
                        log_information!(
                            logger,
                            "Unable to bind to {address} on the {interface} interface: '{error}'.",
                            format!("http://localhost:{port}"),
                            interface,
                            error.to_string()
                        );
                        last_error = Some(error);
                    }
                }
            }
            match last_error {
                Some(error) if listeners.is_empty() => Err(failed(format!("http://localhost:{port}"), error)),
                _ => Ok((listeners, format!("http://localhost:{port}"))),
            }
        }
    }
}

fn listen(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(address), Type::STREAM, Some(Protocol::TCP))?;
    if address.ip() == IpAddr::V6(Ipv6Addr::UNSPECIFIED) {
        socket.set_only_v6(false)?;
    }
    // On Unix this only allows reusing a port in TIME_WAIT. On Windows it
    // would let two processes share it.
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    socket.listen(512)?;
    TcpListener::from_std(socket.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let address = |s: &str| ListenOptions::Address(s.parse().unwrap());
        assert_eq!(parse("http://localhost:5000").unwrap(), ListenOptions::Localhost(5000));
        assert_eq!(parse("HTTP://*:81/").unwrap(), ListenOptions::AnyIp(81));
        assert_eq!(parse("http://+").unwrap(), ListenOptions::AnyIp(80));
        assert_eq!(parse("http://example.com:1").unwrap(), ListenOptions::AnyIp(1));
        assert_eq!(parse("http://127.0.0.1:0").unwrap(), address("127.0.0.1:0"));
        assert_eq!(parse("http://[::1]:9").unwrap(), address("[::1]:9"));
        assert_eq!(parse("http://[::1]").unwrap(), address("[::1]:80"));
        for bad in
            ["localhost:5000", "http://", "http://a:x", "http://a:70000", "http://a:1/base", "ftp://a", "https://a"]
        {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
