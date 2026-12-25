//! Turns the text of a string or number into a value, for `Utf8JsonReader`
//! and `JsonElement`.

use crate::error::Error;
use rustnet_system::{Convert, Exception, ExceptionKind};
use serde::Deserialize;
use serde::de::value::StrDeserializer;

/// Reads the text of a date, `Guid` or `Decimal` as `System.Text.Json` does:
/// they know from the type of the error that it is JSON.
pub(crate) fn parse<'a, T: Deserialize<'a>>(text: &'a str) -> Option<T> {
    T::deserialize(StrDeserializer::<Error>::new(text)).ok()
}

pub(crate) fn parse_base64(text: &str) -> Option<Vec<u8>> {
    Convert::try_from_base64_string(text)
}

/// `Expected` in the message of a `FormatException`.
#[cold]
pub(crate) fn number_format_error(name: &str) -> Exception {
    let bounds = match name {
        "Byte" => "an unsigned byte",
        "SByte" => "a signed byte",
        "Int16" => "an Int16",
        "Int32" => "an Int32",
        "Int64" => "an Int64",
        "UInt16" => "a UInt16",
        "UInt32" => "a UInt32",
        "UInt64" => "a UInt64",
        "Single" => "a Single",
        "Double" => "a Double",
        _ => return Exception::format("The JSON value is either too large or too small for a Decimal."),
    };
    Exception::format(format!("Either the JSON value is not in a supported format, or is out of bounds for {bounds}."))
}

#[cold]
pub(crate) fn text_format_error(name: &str) -> Exception {
    Exception::format(format!("The JSON value is not in a supported {name} format."))
}

#[cold]
pub(crate) fn base64_format_error() -> Exception {
    Exception::format("Cannot decode JSON text that is not encoded as valid Base64 to bytes.")
}

/// `new FormatException()`
#[cold]
pub(crate) fn format_error() -> Exception {
    Exception::with_default_message(ExceptionKind::FormatException)
}

#[cold]
pub(crate) fn invalid_utf8() -> Exception {
    Exception::invalid_operation("Cannot transcode invalid UTF-8 JSON text to UTF-16 string.")
}
