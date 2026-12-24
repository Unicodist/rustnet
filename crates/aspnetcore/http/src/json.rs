//! JSON bodies, over `serde_json`.

use bytes::Bytes;
use rustnet_system::{Exception, ExceptionKind, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub(crate) const CONTENT_TYPE: &str = "application/json; charset=utf-8";
pub(crate) const PROBLEM_CONTENT_TYPE: &str = "application/problem+json";

/// `application/json`, `text/json` or a `+json` type, with any parameters.
pub(crate) fn is_json_content_type(content_type: &str) -> bool {
    let media_type = content_type.split(';').next().unwrap_or_default().trim();
    let Some((kind, subtype)) = media_type.split_once('/') else { return false };
    let is_json = subtype.eq_ignore_ascii_case("json");
    is_json && (kind.eq_ignore_ascii_case("application") || kind.eq_ignore_ascii_case("text"))
        || subtype.len() > 5 && subtype.as_bytes()[subtype.len() - 5..].eq_ignore_ascii_case(b"+json")
}

pub(crate) fn serialize<T: Serialize + ?Sized>(value: &T) -> Result<Bytes> {
    let mut json = Vec::with_capacity(128);
    serde_json::to_writer(&mut json, value).map_err(|error| {
        Exception::of_kind(
            ExceptionKind::NotSupportedException,
            format!("'{}' could not be serialized to JSON: {error}", std::any::type_name::<T>()),
        )
    })?;
    Ok(json.into())
}

pub(crate) fn deserialize<T: DeserializeOwned>(json: &[u8]) -> Result<T> {
    // .NET accepts a UTF-8 byte order mark.
    let json = json.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(json);
    serde_json::from_slice(json).map_err(|error| Exception::of_kind(ExceptionKind::JsonException, error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::is_json_content_type;

    #[test]
    fn json_content_types() {
        for json in ["application/json", "APPLICATION/JSON; charset=utf-8", "text/json", "application/problem+json"] {
            assert!(is_json_content_type(json), "{json}");
        }
        for other in ["text/plain", "json", "application/jsonp", "", "application/+json;", "image/json"] {
            assert!(!is_json_content_type(other), "{other}");
        }
    }
}
