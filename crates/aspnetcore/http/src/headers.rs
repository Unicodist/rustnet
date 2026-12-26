//! `IHeaderDictionary`.

use crate::HttpContext;
use http::header::{HeaderMap, HeaderName, HeaderValue};
use rustnet_system::{Exception, Result};
use std::fmt;

/// `IHeaderDictionary`: the headers of a request or response. Names ignore
/// case.
///
/// This is a view of the live headers: changes apply to the message at once.
/// Changing response headers fails with `InvalidOperationException` once the
/// response has started, because they have been sent.
#[derive(Clone)]
pub struct HeaderDictionary {
    pub(crate) context: HttpContext,
    pub(crate) response: bool,
}

pub(crate) fn decode(value: &HeaderValue) -> String {
    String::from_utf8_lossy(value.as_bytes()).into_owned()
}

/// `StringValues.ToString()`: the lines of one header joined with commas.
pub(crate) fn joined(map: &HeaderMap, name: &str) -> Option<String> {
    let mut lines = map.get_all(name).iter();
    let mut text = decode(lines.next()?);
    for line in lines {
        text.push(',');
        text.push_str(&decode(line));
    }
    Some(text)
}

fn parse_name(name: &str) -> Result<HeaderName> {
    HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| Exception::invalid_operation(format!("Invalid header name: \"{}\"", name.escape_debug())))
}

pub(crate) fn parse_value(value: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(value).map_err(|_| {
        Exception::invalid_operation(format!("Invalid control character in header value: \"{}\"", value.escape_debug()))
    })
}

impl HeaderDictionary {
    /// Reads the headers in place, without copying them. Don't use the
    /// context inside `read`: it is locked.
    pub fn with_map<R>(&self, read: impl FnOnce(&HeaderMap) -> R) -> R {
        if self.response {
            read(&self.context.lock_response().headers)
        } else {
            read(&self.context.lock_request().headers)
        }
    }

    pub(crate) fn change<R>(&self, change: impl FnOnce(&mut HeaderMap) -> R) -> Result<R> {
        if self.response {
            let mut response = self.context.lock_response();
            response.throw_if_started("Headers are read-only, response has already started.")?;
            Ok(change(&mut response.headers))
        } else {
            Ok(change(&mut self.context.lock_request().headers))
        }
    }

    /// `headers[name]`: the value, with repeated headers joined by commas.
    pub fn get(&self, name: &str) -> Option<String> {
        self.with_map(|map| joined(map, name))
    }

    /// The value of each line of the header.
    pub fn get_values(&self, name: &str) -> Vec<String> {
        self.with_map(|map| map.get_all(name).iter().map(decode).collect())
    }

    /// `ContainsKey(name)`
    pub fn contains_key(&self, name: &str) -> bool {
        self.with_map(|map| map.contains_key(name))
    }

    /// `headers[name] = value`: replaces the header. Fails for characters a
    /// header can't hold, such as line breaks.
    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        let (name, value) = (parse_name(name)?, parse_value(value)?);
        self.change(|map| map.insert(name, value)).map(drop)
    }

    /// `Append(name, value)`: adds another line, keeping existing ones.
    pub fn append(&self, name: &str, value: &str) -> Result<()> {
        let (name, value) = (parse_name(name)?, parse_value(value)?);
        self.change(|map| map.append(name, value)).map(drop)
    }

    /// `Remove(name)`: whether the header was there.
    pub fn remove(&self, name: &str) -> Result<bool> {
        self.change(|map| map.remove(name).is_some())
    }

    /// `Clear()`
    pub fn clear(&self) -> Result<()> {
        self.change(HeaderMap::clear)
    }

    /// `ContentLength`
    pub fn content_length(&self) -> Option<u64> {
        self.with_map(content_length)
    }

    /// The names and values, one entry per line.
    pub fn to_vec(&self) -> Vec<(String, String)> {
        self.with_map(|map| map.iter().map(|(name, value)| (name.as_str().to_owned(), decode(value))).collect())
    }
}

pub(crate) fn content_length(map: &HeaderMap) -> Option<u64> {
    map.get(http::header::CONTENT_LENGTH)?.to_str().ok()?.trim().parse().ok()
}

impl fmt::Debug for HeaderDictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Values can hold credentials.
        self.with_map(|map| f.debug_set().entries(map.keys()).finish())
    }
}
