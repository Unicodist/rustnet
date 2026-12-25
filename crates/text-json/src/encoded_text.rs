//! `JsonEncodedText`.

use crate::JavaScriptEncoder;
use std::fmt;

/// `JsonEncodedText`: a string that has been escaped already, for a property
/// name or value that a [`Utf8JsonWriter`](crate::Utf8JsonWriter) writes many
/// times.
///
/// ```
/// use rustnet_text_json::JsonEncodedText;
/// use std::sync::LazyLock;
///
/// static NAME: LazyLock<JsonEncodedText> = LazyLock::new(|| JsonEncodedText::encode("naïve"));
/// assert_eq!(NAME.value(), r"na\u00EFve");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct JsonEncodedText {
    value: Box<str>,
}

impl JsonEncodedText {
    /// `JsonEncodedText.Encode(value)`
    pub fn encode(value: &str) -> Self {
        Self::encode_with_encoder(value, JavaScriptEncoder::DEFAULT)
    }

    /// `JsonEncodedText.Encode(value, encoder)`. Use the encoder of the
    /// writer, which writes the text as it is.
    pub fn encode_with_encoder(value: &str, encoder: JavaScriptEncoder) -> Self {
        Self { value: encoder.encode(value).into() }
    }

    /// `Value`: the escaped text, without quotes.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// `EncodedUtf8Bytes`: the same as UTF-8.
    pub fn encoded_utf8_bytes(&self) -> &[u8] {
        self.value.as_bytes()
    }
}

/// `ToString()`: the escaped text.
impl fmt::Display for JsonEncodedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.value)
    }
}
