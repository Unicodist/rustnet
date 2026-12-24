//! `serde` support for [`Uri`], as in `System.Text.Json` (`UriConverter.cs`).

use crate::{Uri, UriKind};
use serde::de::{self, Deserialize, Deserializer, Visitor};
use serde::ser::{Serialize, Serializer};
use std::fmt;

/// Writes `OriginalString`, like `System.Text.Json`.
///
/// Needs the `serde` feature.
impl Serialize for Uri {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.original_string())
    }
}

/// Reads an absolute or relative URI, like `System.Text.Json`. Outside JSON
/// an empty string is no URI, so that an empty setting makes an
/// `Option<Uri>` `None`, as in .NET.
///
/// Needs the `serde` feature.
impl<'de> Deserialize<'de> for Uri {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(UriVisitor)
    }
}

struct UriVisitor;

impl Visitor<'_> for UriVisitor {
    type Value = Uri;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a System.Uri string")
    }

    fn visit_str<E: de::Error>(self, s: &str) -> Result<Uri, E> {
        Some(s)
            .filter(|s| !s.is_empty() || rustnet_system::__is_json::<E>())
            .and_then(|s| Uri::try_create(s, UriKind::RelativeOrAbsolute))
            .ok_or_else(|| rustnet_system::__conversion_error("Uri"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::IntoDeserializer;
    use serde::de::value::{Error as TextError, StrDeserializer};

    #[test]
    fn json() {
        for text in ["https://Example.com:443/a/../b?q=\u{e9}#f", "../docs/readme.md", ""] {
            let json = serde_json::to_string(text).unwrap();
            let uri: Uri = serde_json::from_str(&json).unwrap();
            assert_eq!(uri.original_string(), text);
            assert_eq!(serde_json::to_string(&uri).unwrap(), json);
        }
        let error = serde_json::from_str::<Uri>("\"http://a:b:c/\"").unwrap_err().to_string();
        assert!(error.starts_with("The JSON value could not be converted to System.Uri"), "{error}");
        assert!(serde_json::from_str::<Uri>("1").is_err());
    }

    #[test]
    fn text() {
        let read = |text: &'static str| {
            let deserializer: StrDeserializer<'_, TextError> = text.into_deserializer();
            Uri::deserialize(deserializer)
        };
        assert_eq!(read("http://example.com").unwrap(), "http://example.com/");
        assert!(read("").is_err());
    }
}
