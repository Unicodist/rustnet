//! `JsonSerializer`.

use crate::de::Deserializer;
use crate::error::Error;
use crate::ser::Serializer;
use crate::{JsonSerializerOptions, exception};
use rustnet_system::Result;
use serde::{Deserialize, Serialize};

/// `JsonSerializer`: JSON text and UTF-8 bytes from any serde type and back.
///
/// Writing fails with `NotSupportedException` if a value has no JSON form,
/// such as a dictionary with lists as its keys, with `ArgumentException` for
/// a float that is NaN or infinite, and with `JsonException` if values are
/// nested too deep. Reading fails with `JsonException`; see
/// [`JsonExceptionExt`](crate::JsonExceptionExt) for where it did. No message
/// contains a value.
#[derive(Debug, Clone, Copy)]
pub struct JsonSerializer;

impl JsonSerializer {
    /// `JsonSerializer.Serialize(value)`
    ///
    /// ```
    /// use rustnet_text_json::JsonSerializer;
    ///
    /// assert_eq!(JsonSerializer::serialize(&(1, "a", [0.5, 1e20]))?, r#"[1,"a",[0.5,1E+20]]"#);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn serialize<T: Serialize + ?Sized>(value: &T) -> Result<String> {
        Self::serialize_with_options(value, &JsonSerializerOptions::new())
    }

    /// `JsonSerializer.Serialize(value, options)`
    pub fn serialize_with_options<T: Serialize + ?Sized>(value: &T, options: &JsonSerializerOptions) -> Result<String> {
        if options.write_indented {
            options.check_indentation()?;
        }
        let mut serializer = Serializer::new(options);
        value.serialize(&mut serializer).map_err(|error: Error| error.into_write_exception(options))?;
        Ok(serializer.into_json())
    }

    /// `JsonSerializer.SerializeToUtf8Bytes(value)`
    pub fn serialize_to_utf8_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
        Self::serialize(value).map(String::into_bytes)
    }

    /// `JsonSerializer.SerializeToUtf8Bytes(value, options)`
    pub fn serialize_to_utf8_bytes_with_options<T: Serialize + ?Sized>(
        value: &T,
        options: &JsonSerializerOptions,
    ) -> Result<Vec<u8>> {
        Self::serialize_with_options(value, options).map(String::into_bytes)
    }

    /// `JsonSerializer.Deserialize<T>(json)`. `T` can borrow from the text
    /// (`&str`), as long as it has no escapes.
    ///
    /// ```
    /// use rustnet_text_json::JsonSerializer;
    /// use std::collections::BTreeMap;
    ///
    /// let stock: BTreeMap<String, u32> = JsonSerializer::deserialize(r#"{"apples": 3, "pears": 0}"#)?;
    /// assert_eq!(stock["apples"], 3);
    ///
    /// let ex = JsonSerializer::deserialize::<Vec<u8>>("[1, 300]").unwrap_err();
    /// assert_eq!(
    ///     ex.message(),
    ///     "The JSON value could not be converted to System.Byte. Path: $[1] | LineNumber: 0 | BytePositionInLine: 7."
    /// );
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn deserialize<'a, T: Deserialize<'a>>(json: &'a str) -> Result<T> {
        Self::deserialize_with_options(json, &JsonSerializerOptions::new())
    }

    /// `JsonSerializer.Deserialize<T>(json, options)`
    pub fn deserialize_with_options<'a, T: Deserialize<'a>>(
        json: &'a str,
        options: &JsonSerializerOptions,
    ) -> Result<T> {
        let mut deserializer = Deserializer::new(json, options);
        deserializer.read_document().map_err(|error| error.into_read_exception(json, options))
    }

    /// `JsonSerializer.Deserialize<T>(utf8Json)`. As in .NET, a byte order
    /// mark is an error.
    pub fn deserialize_utf8_bytes<'a, T: Deserialize<'a>>(utf8_json: &'a [u8]) -> Result<T> {
        Self::deserialize_utf8_bytes_with_options(utf8_json, &JsonSerializerOptions::new())
    }

    /// `JsonSerializer.Deserialize<T>(utf8Json, options)`
    pub fn deserialize_utf8_bytes_with_options<'a, T: Deserialize<'a>>(
        utf8_json: &'a [u8],
        options: &JsonSerializerOptions,
    ) -> Result<T> {
        match std::str::from_utf8(utf8_json) {
            Ok(json) => Self::deserialize_with_options(json, options),
            Err(error) => {
                let (line, byte) = crate::error::line_and_byte(utf8_json, error.valid_up_to());
                Err(exception::json_exception("The JSON text is not valid UTF-8.", "$", line, byte))
            }
        }
    }
}
