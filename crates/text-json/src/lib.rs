//! # rustnet-text-json
//!
//! `System.Text.Json` for Rust: [`JsonSerializer`] turns any type that
//! implements serde's `Serialize` and `Deserialize` into JSON and back, with
//! .NET's [`JsonSerializerOptions`] applied at run time.
//!
//! [`JsonDocument`] is for JSON without a type for it, and [`Utf8JsonReader`]
//! and [`Utf8JsonWriter`] go token by token.
//!
//! ```
//! use rustnet_text_json::{JsonSerializer, JsonSerializerOptions};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct Order {
//!     id: u64,
//!     unit_count: u32,
//!     note: Option<String>,
//! }
//!
//! let order = Order { id: 7, unit_count: 2, note: None };
//! assert_eq!(JsonSerializer::serialize(&order)?, r#"{"id":7,"unit_count":2,"note":null}"#);
//!
//! // camelCase names, read in any case, and numbers in quotes: what web APIs use.
//! let web = JsonSerializerOptions::web();
//! assert_eq!(JsonSerializer::serialize_with_options(&order, &web)?, r#"{"id":7,"unitCount":2,"note":null}"#);
//! let order: Order = JsonSerializer::deserialize_with_options(r#"{"ID": "8", "UnitCount": 3}"#, &web)?;
//! assert_eq!((order.id, order.unit_count), (8, 3));
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `JsonSerializer.Serialize(value)`, `Serialize(value, options)` | [`JsonSerializer::serialize`], [`serialize_with_options`](JsonSerializer::serialize_with_options) |
//! | `JsonSerializer.SerializeToUtf8Bytes(value)` | [`JsonSerializer::serialize_to_utf8_bytes`] |
//! | `JsonSerializer.Deserialize<T>(string)`, `Deserialize<T>(string, options)` | [`JsonSerializer::deserialize`], [`deserialize_with_options`](JsonSerializer::deserialize_with_options) |
//! | `JsonSerializer.Deserialize<T>(ReadOnlySpan<byte>)` | [`JsonSerializer::deserialize_utf8_bytes`] |
//! | `JsonSerializer.Serialize(stream, value)`, `Deserialize<T>(stream)` | [`JsonSerializer::serialize_to_stream`], [`deserialize_stream`](JsonSerializer::deserialize_stream) |
//! | `JsonSerializer.SerializeAsync(stream, value)`, `DeserializeAsync<T>(stream)` | `JsonSerializer::serialize_async`, `deserialize_async` |
//! | `JsonSerializer.SerializeAsync(stream, asyncEnumerable)` | `JsonSerializer::serialize_async_enumerable` |
//! | `JsonSerializer.DeserializeAsyncEnumerable<T>(stream)` | `JsonSerializer::deserialize_async_enumerable` |
//! | `new JsonSerializerOptions { WriteIndented = true }` | `JsonSerializerOptions { write_indented: true, ..Default::default() }` |
//! | `JsonSerializerOptions.Web`, `.Strict` | [`JsonSerializerOptions::web`], [`strict`](JsonSerializerOptions::strict) |
//! | `JsonNamingPolicy.CamelCase` | [`JsonNamingPolicy::CamelCase`] |
//! | `JavaScriptEncoder.UnsafeRelaxedJsonEscaping` | [`JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING`] |
//! | `JsonDocument.Parse(json)`, `JsonElement` | [`JsonDocument::parse`], [`JsonElement`] |
//! | `new Utf8JsonReader(utf8Json)`, `new Utf8JsonWriter(stream)` | [`Utf8JsonReader::new`], [`Utf8JsonWriter::new`] |
//! | `JsonDocument.ParseAsync(stream)`, `Utf8JsonWriter.FlushAsync()` | `JsonDocument::parse_async`, `Utf8JsonWriter::flush_async` |
//! | `JsonSerializer.Serialize(writer, value)`, `Deserialize<T>(ref reader)` | [`JsonSerializer::serialize_to_writer`], [`deserialize_reader`](JsonSerializer::deserialize_reader) |
//! | `JsonSerializer.SerializeToElement(value)`, `Deserialize<T>(element)` | [`JsonSerializer::serialize_to_element`], [`JsonElement::deserialize`] |
//! | `JsonException.Path`, `.LineNumber`, `.BytePositionInLine` | [`JsonExceptionExt`] |
//!
//! The `Async` members are on the streams of `rustnet-io` and need the
//! `threading` feature.
//!
//! ## Property names
//!
//! Without a naming policy, names are written as serde gives them:
//! `unit_count`. For a policy, a field in `snake_case` is the property that
//! .NET would write in `PascalCase`: `unit_count` is `UnitCount`, so it
//! becomes `unitCount` with [`CamelCase`](JsonNamingPolicy::CamelCase) and
//! `unit-count` with [`KebabCaseLower`](JsonNamingPolicy::KebabCaseLower).
//!
//! serde doesn't tell a name of `#[serde(rename = "...")]` from any other, so
//! the policy changes it too, unlike a `[JsonPropertyName]`. When reading,
//! a field is also found by its serde name.
//!
//! ### Tagged enums and flattened structs
//!
//! serde reads some types from a copy in memory or as a map, where the
//! options have no effect on names: types with `#[serde(tag = "...")]`, with
//! or without `content`, and structs with a `#[serde(flatten)]` field. They
//! and all structs inside of them are therefore written with the names serde
//! has too, whatever the naming policy, and their names are read in the exact
//! case. The serde attributes take the place of the options there:
//!
//! - `#[serde(rename_all = "camelCase")]` (`rename_all_fields` on an enum)
//!   for a naming policy,
//! - `#[serde(deny_unknown_fields)]` for [`JsonUnmappedMemberHandling::Disallow`],
//! - `#[serde(skip_serializing_if = "...")]` for [`JsonIgnoreCondition`] in a
//!   struct with a flattened field.
//!
//! The same goes for reading `#[serde(untagged)]` enums, but they can't be
//! told from structs when writing and do get the names of the policy. With
//! `rename_all_fields` both sides agree.
//!
//! Two things in a `Serialize` written by hand look like these types. A struct
//! or map whose first value is a `str` looks like a tagged enum: pass `&name`
//! instead of `name` for a `name: &str`. A map without a length, such as
//! `collect_map` of a filtered iterator, looks like a flattened struct: pass
//! the length to `serialize_map`.
//!
//! ## Differences from .NET
//!
//! - A property that is missing is an error, unless its type is an `Option`
//!   or it has `#[serde(default)]`: in .NET's terms every property is
//!   `required`. `null` is only accepted by an `Option`.
//! - The variants of an enum are strings, as with .NET's
//!   `JsonStringEnumConverter`, and read in any case.
//! - A property that comes twice is always an error, where .NET takes the
//!   last value. [`allow_duplicate_properties`](JsonSerializerOptions::allow_duplicate_properties)
//!   is about dictionaries.
//! - A `Vec<u8>` is an array of numbers, as serde has it. Types that
//!   serialize as bytes (`serde_bytes::ByteBuf`) are Base64 strings, like
//!   .NET's `byte[]`.
//! - `JsonElement::default()` is `Undefined`, and can't be written, but
//!   [`JsonIgnoreCondition::WhenWritingDefault`] leaves it out. A struct with a
//!   flattened field needs `#[serde(skip_serializing_if = "...")]` for that.
//! - Reading a whole value from a stream holds its text in memory, and
//!   `serialize_async` writes the text to memory first. The other stream
//!   members and the ones for `IAsyncEnumerable` work piece by piece.
//! - An error of `deserialize_async_enumerable` has the index of its element
//!   from the start of the stream, and comes after all elements before it.
//!   .NET counts from the last piece it read, and loses the elements in it.
//! - Options are plain data and are never locked.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "threading")]
mod async_enumerable;
mod de;
mod document;
mod dom_serialization;
mod element;
mod encoded_text;
mod encoder;
mod error;
mod exception;
mod naming;
mod number;
mod options;
mod reader;
mod relaxed_ranges;
mod scan;
mod ser;
mod serializer;
mod token;
mod utf8_reader;
mod value;
mod writer;

pub use document::{JsonDocument, JsonDocumentOptions};
pub use element::{ArrayEnumerator, JsonElement, JsonProperty, ObjectEnumerator};
pub use encoded_text::JsonEncodedText;
#[cfg(feature = "threading")]
mod serializer_async;
#[cfg(feature = "threading")]
mod value_scanner;

#[cfg(feature = "threading")]
pub use async_enumerable::DeserializeAsyncEnumerable;
pub use encoder::JavaScriptEncoder;
pub use exception::JsonExceptionExt;
pub use naming::JsonNamingPolicy;
pub use options::{
    JsonCommentHandling, JsonIgnoreCondition, JsonNumberHandling, JsonSerializerOptions, JsonUnmappedMemberHandling,
};
pub use serializer::JsonSerializer;
pub use token::{JsonTokenType, JsonValueKind};
pub use utf8_reader::{JsonReaderOptions, JsonReaderState, Utf8JsonReader};
pub use writer::{JsonNumberValue, JsonPropertyName, JsonStringValue, JsonWriterOptions, Utf8JsonWriter};

/// The name under which `rustnet-system` hands over a `Decimal`: a newtype
/// struct around the text of a JSON number. Has to be the same as there.
const NUMBER: &str = "$rustnet::json::Number";
/// The same for the text of a value type such as `Guid`, for the text of its
/// default, and for the number of an enum.
const VALUE: &str = "$rustnet::json::Value";
const DEFAULT_VALUE: &str = "$rustnet::json::DefaultValue";
const ENUM: &str = "$rustnet::json::Enum";
/// The names under which a `JsonElement` hands itself over: for a value, for
/// none, and for the text of a number in it.
const ELEMENT: &str = "$rustnet::json::Element";
const UNDEFINED: &str = "$rustnet::json::Undefined";
const RAW: &str = "$rustnet::json::Raw";
/// The names `serde_json` uses for a `RawValue` and, with its
/// `arbitrary_precision` feature, a `Number`.
const SERDE_JSON_RAW_VALUE: &str = "$serde_json::private::RawValue";
const SERDE_JSON_NUMBER: &str = "$serde_json::private::Number";
