//! `System.Net` cookies: `Cookie`, `CookieCollection`, `CookieContainer`.
//! A port of .NET's `Cookie.cs`, `CookieCollection.cs`, `CookieContainer.cs`
//! and `CookieParser.cs`.

mod collection;
mod container;
mod cookie;
mod date;
mod parser;

pub use collection::CookieCollection;
pub use container::CookieContainer;
pub use cookie::Cookie;

use rustnet_system::{Exception, ExceptionKind};

fn cookie_exception(message: impl Into<String>) -> Exception {
    Exception::of_kind(ExceptionKind::CookieException, message)
}

/// The exception for one bad part of a cookie.
fn invalid_attribute(name: &str, value: &str) -> Exception {
    cookie_exception(format!("The '{name}'='{value}' part of the cookie is invalid."))
}

/// Removes one pair of surrounding quotes, if there is one.
fn check_quoted(value: &str) -> &str {
    value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value)
}

#[cfg(test)]
mod tests;
