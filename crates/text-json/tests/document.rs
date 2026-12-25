//! `JsonDocument`, `Utf8JsonReader` and `Utf8JsonWriter` together with
//! `JsonSerializer`, and what `tokens.rs` can't compare with .NET.

use rustnet_system::{DateTimeOffset, Exception, ExceptionKind, IDisposable};
use rustnet_text_json::{
    JavaScriptEncoder, JsonCommentHandling, JsonDocument, JsonDocumentOptions, JsonElement, JsonEncodedText,
    JsonExceptionExt, JsonIgnoreCondition, JsonNamingPolicy, JsonNumberHandling, JsonReaderOptions, JsonReaderState,
    JsonSerializer, JsonSerializerOptions, JsonTokenType, JsonValueKind, JsonWriterOptions, Utf8JsonReader,
    Utf8JsonWriter,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Write};

fn written(write: impl FnOnce(&mut Utf8JsonWriter<Vec<u8>>) -> Result<(), Exception>) -> String {
    let mut writer = Utf8JsonWriter::new(Vec::new());
    write(&mut writer).unwrap();
    String::from_utf8(writer.into_inner().unwrap()).unwrap()
}

fn element(json: &str) -> JsonElement {
    JsonElement::parse(json).unwrap()
}

#[track_caller]
fn assert_error<T: std::fmt::Debug>(result: Result<T, Exception>, kind: ExceptionKind, message: &str) {
    let ex = result.unwrap_err();
    assert_eq!((ex.kind(), &*ex.message()), (&kind, message));
}

#[test]
fn send_and_sync() {
    fn check<T: Send + Sync + 'static>() {}
    check::<JsonDocument>();
    check::<JsonElement>();
    check::<Utf8JsonReader<'static>>();
    check::<Utf8JsonWriter<Vec<u8>>>();
}

#[test]
fn undefined_element() {
    let element = JsonElement::default();
    assert_eq!(element.value_kind(), JsonValueKind::Undefined);
    assert_eq!((element.to_string(), format!("{element:?}")), (String::new(), "Undefined".to_owned()));
    let message = "Operation is not valid due to the current state of the object.";
    assert_error(element.get_int32(), ExceptionKind::InvalidOperationException, message);
    assert_error(element.get_raw_text(), ExceptionKind::InvalidOperationException, message);
    assert_error(element.enumerate_array(), ExceptionKind::InvalidOperationException, message);
    assert_error(element.deserialize::<i32>(), ExceptionKind::InvalidOperationException, message);
    assert_error(JsonSerializer::serialize(&element), ExceptionKind::InvalidOperationException, message);
    assert!(serde_json::to_string(&element).is_err());
    assert_eq!(element, element.detach());
    assert_ne!(element, JsonElement::parse("null").unwrap());

    #[derive(Serialize, Deserialize, Default)]
    struct Holder {
        #[serde(default)]
        value: JsonElement,
    }
    let holder: Holder = JsonSerializer::deserialize("{}").unwrap();
    assert_eq!(holder.value.value_kind(), JsonValueKind::Undefined);
    let options = JsonSerializerOptions {
        default_ignore_condition: JsonIgnoreCondition::WhenWritingDefault,
        ..Default::default()
    };
    assert_eq!(JsonSerializer::serialize_with_options(&holder, &options).unwrap(), "{}");
    // Everywhere else there is nothing to leave out.
    let undefined = JsonElement::default;
    #[derive(Serialize)]
    struct Optional {
        value: Option<JsonElement>,
    }
    for result in [
        JsonSerializer::serialize_with_options(&undefined(), &options),
        JsonSerializer::serialize_with_options(&[undefined()], &options),
        JsonSerializer::serialize_with_options(&BTreeMap::from([("a", undefined())]), &options),
        JsonSerializer::serialize_with_options(&Optional { value: Some(undefined()) }, &options),
    ] {
        assert_error(result, ExceptionKind::InvalidOperationException, message);
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Event {
    event_id: u32,
    raw_data: JsonElement,
}

#[test]
fn options_leave_an_element_as_it_is() {
    let options = JsonSerializerOptions {
        property_naming_policy: Some(JsonNamingPolicy::CamelCase),
        dictionary_key_policy: Some(JsonNamingPolicy::SnakeCaseUpper),
        default_ignore_condition: JsonIgnoreCondition::WhenWritingDefault,
        number_handling: JsonNumberHandling::WRITE_AS_STRING,
        ..Default::default()
    };
    for data in [
        r#"{"someName":1.50,"kind":"x","nested":{"type":"y","OtherName":[0,null,false]}}"#,
        "null",
        "0",
        "1e400",
        "123456789012345678901234567890",
        "[]",
        "{}",
        r#""\u003C""#,
    ] {
        let json = format!(r#"{{"eventId":"7","rawData":{data}}}"#);
        let event = Event { event_id: 7, raw_data: element(data) };
        assert_eq!(JsonSerializer::serialize_with_options(&event, &options).unwrap(), json);
        let read =
            JsonSerializerOptions { number_handling: JsonNumberHandling::ALLOW_READING_FROM_STRING, ..options.clone() };
        let back: Event = JsonSerializer::deserialize_with_options(&json, &read).unwrap();
        assert_eq!(back, event);
        assert_eq!(back.raw_data.get_raw_text().unwrap(), data);
        // The policy is for the keys around it only.
        let map = BTreeMap::from([("aB", element(data))]);
        assert_eq!(JsonSerializer::serialize_with_options(&map, &options).unwrap(), format!(r#"{{"A_B":{data}}}"#));
        let list = JsonSerializer::serialize_with_options(&(element(data), BTreeMap::from([("aB", 1)])), &options);
        assert_eq!(list.unwrap(), format!(r#"[{data},{{"A_B":"1"}}]"#));
    }
}

#[test]
fn reading_elements() {
    let options = JsonSerializerOptions {
        read_comment_handling: JsonCommentHandling::Skip,
        allow_trailing_commas: true,
        ..Default::default()
    };
    let json = "[{\"a\":[1,/*c*/2,],}, 3]";
    let read: (JsonElement, u8) = JsonSerializer::deserialize_with_options(json, &options).unwrap();
    assert_eq!(read, (element(r#"{"a":[1,2]}"#), 3));
    assert_eq!(read.0.get_raw_text().unwrap(), "{\"a\":[1,/*c*/2,],}");

    let none: Option<JsonElement> = JsonSerializer::deserialize("null").unwrap();
    assert!(none.is_none());
    let document: JsonDocument = JsonSerializer::deserialize("[1]").unwrap();
    assert_eq!(document, JsonDocument::parse("[1.0]").unwrap());

    assert_error(
        JsonSerializer::deserialize::<Event>(r#"{"event_id":1,"raw_data":[1,}"#),
        ExceptionKind::JsonException,
        "'}' is an invalid start of a value. Path: $.raw_data | LineNumber: 0 | BytePositionInLine: 28.",
    );
    assert!(JsonSerializer::deserialize::<JsonElement>(&"[".repeat(65)).unwrap_err().message().contains("64"));
    let duplicate = r#"[{"a":1,"a":2}]"#;
    assert!(JsonSerializer::deserialize::<JsonElement>(duplicate).is_ok());
    let ex = JsonSerializer::deserialize_with_options::<JsonElement>(duplicate, &JsonSerializerOptions::strict());
    assert!(ex.unwrap_err().message().starts_with("Duplicate property 'a' encountered during deserialization."));
}

#[test]
fn elements_in_tagged_enums_and_flattened_structs() {
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    #[serde(tag = "type")]
    enum Message {
        Data { value: JsonElement },
    }
    let json = r#"{"type":"Data","value":{"x":[1,-2,1.5,null,true,"a"]}}"#;
    let message: Message = JsonSerializer::deserialize(json).unwrap();
    let Message::Data { value } = &message;
    assert_eq!(*value, element(r#"{"x":[1,-2,1.5,null,true,"a"]}"#));
    assert_eq!(JsonSerializer::serialize(&message).unwrap(), json);

    #[derive(Serialize, Deserialize)]
    struct Extended {
        id: u8,
        #[serde(flatten)]
        extension_data: BTreeMap<String, JsonElement>,
    }
    let json = r#"{"id":1,"a":{"b":[]},"c":"d"}"#;
    let extended: Extended = JsonSerializer::deserialize(json).unwrap();
    assert_eq!(extended.extension_data["c"], element("\"d\""));
    assert_eq!(JsonSerializer::serialize(&extended).unwrap(), json);

    #[derive(Serialize)]
    struct Whole {
        #[serde(flatten)]
        element: JsonElement,
    }
    let json = r#"{"Foo":{"Bar":1.50,"List":[{"Baz":1}],"Last":2}}"#;
    let options =
        JsonSerializerOptions { dictionary_key_policy: Some(JsonNamingPolicy::CamelCase), ..Default::default() };
    assert_eq!(JsonSerializer::serialize_with_options(&Whole { element: element(json) }, &options).unwrap(), json);
}

#[test]
fn elements_in_other_formats() {
    let json = r#"{"a":[1,-1,1.5,true,null,"x\n\u00e9"],"b":{}}"#;
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_value(element(json)).unwrap(), value);
    let read: JsonElement = serde_json::from_str(json).unwrap();
    assert_eq!(read, element(json));
    assert_eq!(serde_json::from_value::<JsonDocument>(value).unwrap().root_element(), read);

    // With all digits, if the feature is on.
    let json = r#"{"total":1234567890.12345678901,"id":18446744073709551616,"small":[1.50,1e400]}"#;
    let read: BTreeMap<String, JsonElement> = serde_json::from_str(json).unwrap();
    assert_eq!(read["total"].get_decimal().unwrap().to_string(), "1234567890.12345678901");
    assert_eq!(read["small"].get_raw_text().unwrap(), "[1.50,1e400]");
    let written = serde_json::to_string(&element(json));
    if cfg!(feature = "json") {
        assert_eq!(written.unwrap(), json);
    } else {
        assert!(written.is_err());
    }
    // As deep as serde_json goes itself, since writing it is recursive.
    let deep = |depth| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert!(serde_json::from_str::<JsonElement>(&deep(127)).is_ok());
    assert!(serde_json::from_str::<JsonElement>(&deep(1000)).is_err());
}

/// What `serde_json` hands over with its feature `arbitrary_precision`.
#[test]
fn numbers_of_arbitrary_precision() {
    use serde::de::value::MapDeserializer;
    let read = |key: &'static str, value: &'static str| {
        let entries: MapDeserializer<'_, _, serde_json::Error> = MapDeserializer::new([(key, value)].into_iter());
        <JsonElement as Deserialize>::deserialize(entries)
    };
    const NUMBER: &str = "$serde_json::private::Number";
    assert_eq!(read(NUMBER, "1.50").unwrap().get_raw_text().unwrap(), "1.50");
    for text in ["1,2", "", "01", ".5", "-", "1\",\"b\":\"2"] {
        assert_eq!(read(NUMBER, text).unwrap().value_kind(), JsonValueKind::Object, "{text}");
    }
    // Another format may have passed it on, with its own error.
    let entries: MapDeserializer<'_, _, serde::de::value::Error> = MapDeserializer::new([(NUMBER, "1.50")].into_iter());
    let number = <JsonElement as Deserialize>::deserialize(entries).unwrap();
    assert_eq!(number.get_raw_text().unwrap(), "1.50");
    assert_eq!(read("a", "1").unwrap(), element(r#"{"a":"1"}"#));
    // JSON that happens to use the name is left as it is.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Untagged {
        Value { value: JsonElement },
    }
    let json = r#"{"value":{"$serde_json::private::Number":"1"}}"#;
    let Untagged::Value { value } = JsonSerializer::deserialize(json).unwrap();
    assert_eq!(value.value_kind(), JsonValueKind::Object);
    // The JSON in a string never takes the place of an object.
    let object = r#"{"$serde_json::private::RawValue":"[1]"}"#;
    let Untagged::Value { value } = serde_json::from_str(&format!(r#"{{"value":{object}}}"#)).unwrap();
    assert_eq!(value.get_raw_text().unwrap(), object);
    // The one that `serde_json` makes is also known when another type wraps it.
    let wrapped: JsonElement =
        serde_path_to_error::deserialize(&mut serde_json::Deserializer::from_str("[1]")).unwrap();
    assert_eq!(wrapped.get_raw_text().unwrap(), "[1]");
    let map: serde_json::Map<String, serde_json::Value> =
        [("$serde_json::private::RawValue".to_owned(), "[1]".into())].into_iter().collect();
    assert_eq!(<JsonElement as Deserialize>::deserialize(map).unwrap().get_raw_text().unwrap(), object);
}

/// The text goes to the stream in pieces, also in the middle of an element.
#[test]
fn elements_in_streams() {
    #[derive(Serialize)]
    struct Holder {
        skipped: JsonElement,
        element: JsonElement,
        last: JsonElement,
    }
    let json = r#"{"a":[1.50,{"b":"c"},null],"d":{}}"#;
    let holder = Holder { skipped: JsonElement::default(), element: element(json), last: JsonElement::default() };
    for size in 1..80 {
        let options = JsonSerializerOptions {
            default_ignore_condition: JsonIgnoreCondition::WhenWritingDefault,
            default_buffer_size: size,
            ..Default::default()
        };
        let mut stream = Vec::new();
        JsonSerializer::serialize_to_stream_with_options(&mut stream, &holder, &options).unwrap();
        assert_eq!(String::from_utf8(stream).unwrap(), format!(r#"{{"element":{json}}}"#));
    }
    let read: JsonElement = JsonSerializer::deserialize_stream(&mut json.as_bytes()).unwrap();
    assert_eq!(read.get_raw_text().unwrap(), json);
}

#[test]
fn elements_from_values_of_serde_json() {
    fn read<'de>(value: impl serde::Deserializer<'de, Error = serde_json::Error>) -> String {
        <JsonElement as Deserialize>::deserialize(value).unwrap().get_raw_text().unwrap()
    }
    let json = r#"{"a":1,"b":[null,"1"]}"#;
    let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(json).unwrap();
    assert_eq!(read(&map), json);
    assert_eq!(read(map), json);
    assert_eq!(read(serde_json::Map::new()), "{}");
    assert_eq!(read(serde::de::value::StrDeserializer::new("1")), "\"1\"");
    assert_eq!(read(serde::de::value::SeqDeserializer::new([1, 2].into_iter())), "[1,2]");
    let float = serde_json::to_value(element("31.245270191439438")).unwrap();
    assert_eq!(float.as_f64(), Some(31.245270191439438));
}

#[test]
fn from_and_to_elements() {
    let event = Event { event_id: 1, raw_data: element("[1]") };
    let written = JsonSerializer::serialize_to_element(&event).unwrap();
    assert_eq!(written, element(r#"{"raw_data":[1],"event_id":1}"#));
    assert_eq!(written.deserialize::<Event>().unwrap(), event);
    // `&str` borrows from the element.
    let texts = element(r#"["a","b"]"#);
    assert_eq!(texts.deserialize::<Vec<&str>>().unwrap(), ["a", "b"]);
    let options = JsonSerializerOptions::web();
    let camel = JsonSerializer::serialize_to_document_with_options(&event, &options).unwrap().root_element();
    assert_eq!(camel.get_property("eventId").unwrap().get_int32().unwrap(), 1);
    assert_eq!(camel.deserialize_with_options::<Event>(&options).unwrap(), event);
    assert_error(
        camel.get_property("event_id"),
        ExceptionKind::KeyNotFoundException,
        "The given key was not present in the dictionary.",
    );
    // Deeper than what is accepted by default when reading.
    let mut deep = JsonElement::parse("1").unwrap();
    for _ in 0..70 {
        let options = JsonSerializerOptions { max_depth: 100, ..Default::default() };
        deep = JsonSerializer::serialize_to_element_with_options(&[deep], &options).unwrap();
    }
    assert!(JsonSerializer::serialize(&deep).is_err());
}

#[test]
fn properties_are_equal_with_their_names() {
    let object = element(r#"{"a":1,"b":1,"\u0061":1.0}"#);
    let properties: Vec<_> = object.enumerate_object().unwrap().collect();
    assert_eq!(properties[0], properties[2]);
    assert_ne!(properties[0], properties[1]);
    assert_eq!(properties[2].to_string(), r#""\u0061":1.0"#);
}

#[test]
fn detached_elements_are_independent() {
    let document = JsonDocument::parse(r#" [0, {"b" : ["x", {"c": 1}]}] "#).unwrap();
    let inner = document.root_element().get(1).unwrap().get_property("b").unwrap();
    let detached = inner.detach();
    drop(document);
    assert_eq!(detached.get_raw_text().unwrap(), r#"["x", {"c": 1}]"#);
    assert_eq!(detached.get(0).unwrap().get_string().unwrap().as_deref(), Some("x"));
    assert_eq!(detached.get(1).unwrap().get_property("c").unwrap().get_int32().unwrap(), 1);
    assert_eq!(detached, inner);
}

#[test]
fn deep_documents_need_no_stack() {
    const DEPTH: usize = 200_000;
    let json = format!("{}1{}", "[".repeat(DEPTH), "]".repeat(DEPTH));
    let options = JsonDocumentOptions { max_depth: DEPTH, ..Default::default() };
    let a = JsonDocument::parse_with_options(&*json, &options).unwrap();
    let b = JsonDocument::parse_with_options(json.replace('1', "1.0"), &options).unwrap();
    assert_eq!(a, b);
    let mut writer =
        Utf8JsonWriter::with_options(Vec::new(), JsonWriterOptions { max_depth: DEPTH, ..Default::default() }).unwrap();
    a.write_to(&mut writer).unwrap();
    assert_eq!(writer.into_inner().unwrap(), json.as_bytes());
}

#[test]
fn parsing_streams_and_bytes() {
    assert_eq!(JsonDocument::parse_stream(&b"\xef\xbb\xbf[1]"[..]).unwrap(), JsonDocument::parse("[1]").unwrap());
    assert_error(
        JsonDocument::parse_utf8_bytes(*b"\xef\xbb\xbf[1]"),
        ExceptionKind::JsonException,
        "'0xEF' is an invalid start of a value. LineNumber: 0 | BytePositionInLine: 0.",
    );
    let ex = JsonDocument::parse_utf8_bytes(*b"[\n\"\xff\"]").unwrap_err();
    assert_eq!((ex.line_number(), ex.byte_position_in_line(), ex.path()), (Some(1), Some(1), None));
    let options = JsonDocumentOptions { comment_handling: JsonCommentHandling::Allow, ..Default::default() };
    let ex = JsonDocument::parse_with_options("1", &options).unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::ArgumentOutOfRangeException);
    let options = JsonSerializerOptions { read_comment_handling: JsonCommentHandling::Allow, ..Default::default() };
    let ex = JsonSerializer::deserialize_with_options::<i32>("1", &options).unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::ArgumentOutOfRangeException);

    struct Broken;
    impl io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }
    assert_eq!(JsonDocument::parse_stream(Broken).unwrap_err().kind(), &ExceptionKind::UnauthorizedAccessException);
}

#[test]
fn values_from_a_reader() {
    let mut reader = Utf8JsonReader::new(r#"{"a": [1, {"b": 2}], "c": "d", "e": 3}"#);
    reader.read().unwrap();
    reader.read().unwrap();
    // From the name of a property to its value.
    let a = JsonElement::parse_value(&mut reader).unwrap();
    assert_eq!(a, element(r#"[1,{"b":2}]"#));
    assert_eq!((reader.token_type(), reader.current_depth()), (JsonTokenType::EndArray, 1));
    reader.read().unwrap();
    assert_eq!(JsonSerializer::deserialize_reader::<&str>(&mut reader).unwrap(), "d");
    reader.read().unwrap();
    // A failure leaves the reader where it was.
    let ex = JsonSerializer::deserialize_reader::<bool>(&mut reader).unwrap_err();
    assert_eq!(
        ex.message(),
        "The JSON value could not be converted to System.Boolean. Path: $ | LineNumber: 0 | BytePositionInLine: 1."
    );
    assert_eq!((reader.token_type(), reader.value_span()), (JsonTokenType::PropertyName, &b"e"[..]));
    assert_eq!(JsonSerializer::deserialize_reader::<i32>(&mut reader).unwrap(), 3);
    reader.read().unwrap();
    assert_error(
        JsonDocument::parse_value(&mut reader),
        ExceptionKind::JsonException,
        "'}' is an invalid start of a value. LineNumber: 0 | BytePositionInLine: 38.",
    );
    assert_eq!(reader.token_type(), JsonTokenType::EndObject);

    // Whole texts, one after the other.
    let options = JsonReaderOptions { allow_multiple_values: true, ..Default::default() };
    let mut reader = Utf8JsonReader::with_options("1 [2] {\"x\":3}", options);
    let mut values = Vec::new();
    while reader.read().unwrap() {
        values.push(JsonElement::parse_value(&mut reader).unwrap().to_string());
    }
    assert_eq!(values, ["1", "[2]", "{\"x\":3}"]);

    // Values that aren't complete.
    let mut reader = Utf8JsonReader::with_state("[1, [2, 3", false, JsonReaderState::default());
    assert!(JsonDocument::try_parse_value(&mut reader).unwrap().is_none());
    assert_eq!((reader.token_type(), reader.bytes_consumed()), (JsonTokenType::None, 0));
    assert_error(
        JsonSerializer::deserialize_reader::<Vec<i32>>(&mut reader),
        ExceptionKind::JsonException,
        "There is not enough data to read through the entire JSON array or object. Path: $ | LineNumber: 0 | \
         BytePositionInLine: 1.",
    );
    assert!(JsonDocument::parse_value(&mut reader).is_err());
    let mut reader = Utf8JsonReader::with_state(" ", false, JsonReaderState::default());
    assert!(JsonSerializer::deserialize_reader::<i32>(&mut reader).unwrap_err().message().contains("any complete"));

    let options = JsonReaderOptions { comment_handling: JsonCommentHandling::Allow, ..Default::default() };
    let mut reader = Utf8JsonReader::with_options("1", options);
    assert_eq!(JsonDocument::parse_value(&mut reader).unwrap_err().kind(), &ExceptionKind::ArgumentException);
    assert!(JsonSerializer::deserialize_reader::<i32>(&mut reader).is_err());
    // What the reader accepts counts.
    let options = JsonReaderOptions { allow_trailing_commas: true, ..Default::default() };
    let mut reader = Utf8JsonReader::with_options("[1,]", options);
    assert_eq!(JsonSerializer::deserialize_reader::<Vec<i32>>(&mut reader).unwrap(), [1]);
}

/// The next block has to start there, as in .NET.
#[test]
fn consumed_bytes_of_a_block() {
    let options = JsonReaderOptions { comment_handling: JsonCommentHandling::Skip, ..Default::default() };
    for (json, consumed) in [
        ("[1, [2, 3", 6),
        ("[1, ", 2),
        ("[1 ", 3),
        ("[1,", 2),
        ("{\"a\" ", 1),
        ("{\"a\":", 5),
        ("{\"a\": ", 6),
        ("/*c*/ 1", 6),
        ("[1,/*c*/ ", 2),
        ("  ", 2),
    ] {
        let mut reader = Utf8JsonReader::with_state(json, false, JsonReaderState::new(options));
        while reader.read().unwrap() {}
        assert_eq!(reader.bytes_consumed(), consumed, "{json}");
    }
}

#[test]
fn skipping() {
    let json = r#"{"a":{"b":[1,2]},"c":3}"#;
    let mut reader = Utf8JsonReader::new(json);
    reader.read().unwrap();
    reader.read().unwrap();
    reader.skip().unwrap();
    assert_eq!((reader.token_type(), reader.bytes_consumed()), (JsonTokenType::EndObject, 16));
    reader.skip().unwrap();
    assert_eq!(reader.bytes_consumed(), 16);
    reader.read().unwrap();
    assert!(reader.value_text_equals("c").unwrap());

    let mut reader = Utf8JsonReader::with_state(&json[..12], false, JsonReaderState::default());
    reader.read().unwrap();
    assert_eq!(reader.skip().unwrap_err().kind(), &ExceptionKind::InvalidOperationException);
    assert!(!reader.try_skip().unwrap());
    assert_eq!((reader.token_type(), reader.bytes_consumed()), (JsonTokenType::StartObject, 1));
    let mut reader = Utf8JsonReader::with_state(&json[..17], false, JsonReaderState::default());
    reader.read().unwrap();
    reader.read().unwrap();
    assert!(reader.try_skip().unwrap());
    assert_eq!(reader.token_type(), JsonTokenType::EndObject);
}

#[test]
fn strings_of_a_reader() {
    let mut reader = Utf8JsonReader::new(r#""a\u00e9\n""#);
    reader.read().unwrap();
    assert!(reader.value_text_equals("aé\n").unwrap());
    assert!(!reader.value_text_equals("aé").unwrap());
    let mut buffer = [0; 4];
    assert_eq!(reader.copy_string(&mut buffer).unwrap(), 4);
    assert_eq!(buffer, *b"a\xc3\xa9\n");
    let ex = reader.copy_string(&mut buffer[..3]).unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::ArgumentException);
    // Bytes that aren't UTF-8 are only noticed when they are used.
    let mut reader = Utf8JsonReader::new(b"\"\xff\"");
    assert!(reader.read().unwrap());
    assert_eq!(reader.value_span(), b"\xff");
    assert_error(
        reader.get_string(),
        ExceptionKind::InvalidOperationException,
        "Cannot transcode invalid UTF-8 JSON text to UTF-16 string.",
    );
    assert!(!reader.read().unwrap());
}

#[test]
fn writer_life_cycle() {
    let mut writer = Utf8JsonWriter::new(Vec::new());
    writer.write_start_array().unwrap();
    writer.write_number_value(1).unwrap();
    assert_eq!((writer.bytes_pending(), writer.bytes_committed(), writer.current_depth()), (2, 0, 1));
    writer.flush().unwrap();
    assert_eq!((writer.bytes_pending(), writer.bytes_committed()), (0, 2));
    writer.write_number_value(2).unwrap();
    // What wasn't flushed is lost.
    let first = writer.reset_with_output(Vec::new()).unwrap();
    assert_eq!(first, b"[1");
    assert_eq!((writer.bytes_pending(), writer.bytes_committed(), writer.current_depth()), (0, 0, 0));
    writer.write_null_value().unwrap();
    writer.reset().unwrap();
    writer.write_boolean_value(true).unwrap();
    assert_eq!(writer.into_inner().unwrap(), b"true");

    let mut json = Vec::new();
    let mut writer = Utf8JsonWriter::new(&mut json);
    writer.write_start_array().unwrap();
    writer.dispose();
    writer.dispose();
    for result in [
        writer.write_start_array(),
        writer.write_end_array(),
        writer.write_property_name("a"),
        writer.write_null_value(),
        writer.write_comment_value("c"),
        writer.write_raw_value("1"),
        writer.write_string_value_segment("a", true),
        writer.flush(),
        writer.reset(),
        JsonSerializer::serialize_to_writer(&mut writer, &1),
    ] {
        assert_eq!(result.unwrap_err().kind(), &ExceptionKind::ObjectDisposedException);
    }
    drop(writer);
    assert_eq!(json, b"[");
    let options = JsonWriterOptions { indent_size: 128, ..Default::default() };
    let ex = Utf8JsonWriter::with_options(Vec::new(), options).unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::ArgumentOutOfRangeException);
}

#[test]
fn a_flush_that_failed_goes_on() {
    /// Takes three bytes at a time, and fails every second time.
    #[derive(Default)]
    struct Slow {
        bytes: Vec<u8>,
        fails: bool,
    }
    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.fails = !self.fails;
            if !self.fails {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.bytes.extend(&bytes[..bytes.len().min(3)]);
            Ok(bytes.len().min(3))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let options = JsonWriterOptions { encoder: JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING, ..Default::default() };
    let mut writer = Utf8JsonWriter::with_options(Slow::default(), options).unwrap();
    writer.write_start_array().unwrap();
    writer.write_string_value("ééé").unwrap();
    let mut failures = 0;
    while writer.flush().is_err() {
        failures += 1;
        if failures == 1 {
            assert_eq!((writer.bytes_pending(), writer.bytes_committed()), (6, 3));
            writer.write_end_array().unwrap();
        }
    }
    assert_eq!(failures, 3);
    assert_eq!(writer.into_inner().map(|output| output.bytes).unwrap(), "[\"ééé\"]".as_bytes());
}

#[test]
fn values_of_the_writer() {
    let json = written(|writer| {
        writer.write_start_array()?;
        writer.write_string_value('+')?;
        writer.write_string_value(Some("a"))?;
        writer.write_string_value(None::<DateTimeOffset>)?;
        writer.write_string_value(String::from("b"))?;
        writer.write_string_value(JsonEncodedText::encode("<"))?;
        writer.write_number_value(u64::MAX)?;
        writer.write_number_value(i8::MIN)?;
        writer.write_number_value(0.1f32)?;
        writer.write_number_value(1usize)?;
        writer.write_end_array()
    });
    assert_eq!(json, r#"["\u002B","a",null,"b","\u003C",18446744073709551615,-128,0.1,1]"#);
    let name = String::from("n");
    let json = written(|writer| {
        writer.write_start_object()?;
        // A NaN is noticed before the name is written.
        assert!(writer.write_number(&name, f32::INFINITY).is_err());
        writer.write_number(&name, 1)?;
        writer.write_end_object()
    });
    assert_eq!(json, r#"{"n":1}"#);
}

#[test]
fn utf8_segments_may_end_anywhere() {
    let text = "aé€😀\"z";
    for encoder in [JavaScriptEncoder::DEFAULT, JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING] {
        let options = JsonWriterOptions { encoder, ..Default::default() };
        for size in 1..=text.len() {
            let mut writer = Utf8JsonWriter::with_options(Vec::new(), options).unwrap();
            for segment in text.as_bytes().chunks(size) {
                writer.write_utf8_string_value_segment(segment, false).unwrap();
            }
            writer.write_utf8_string_value_segment(&[], true).unwrap();
            assert_eq!(writer.into_inner().unwrap(), format!("\"{}\"", encoder.encode(text)).as_bytes(), "{size}");
        }
    }
    let bytes: Vec<u8> = (0..20).collect();
    for size in 1..=bytes.len() {
        let json = written(|writer| {
            for segment in bytes.chunks(size) {
                writer.write_base64_string_segment(segment, false)?;
            }
            writer.write_base64_string_segment(&[], true)
        });
        assert_eq!(json, r#""AAECAwQFBgcICQoLDA0ODxAREhM=""#, "{size}");
    }
}

#[test]
fn serializing_to_a_writer() {
    let options = JsonWriterOptions { indented: true, new_line: "\n", max_depth: 3, ..Default::default() };
    let mut writer = Utf8JsonWriter::with_options(Vec::new(), options).unwrap();
    writer.write_start_object().unwrap();
    writer.write_property_name("items").unwrap();
    // The options of the writer count.
    let options =
        JsonSerializerOptions { encoder: JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING, ..Default::default() };
    JsonSerializer::serialize_to_writer_with_options(&mut writer, &[("é", [1])], &options).unwrap_err();
    JsonSerializer::serialize_to_writer_with_options(&mut writer, &("é", [1]), &options).unwrap();
    assert_eq!(writer.bytes_pending(), 0);
    // An error writes nothing.
    writer.write_property_name("next").unwrap();
    let pending = writer.bytes_pending();
    assert!(JsonSerializer::serialize_to_writer(&mut writer, &[1.0, f64::NAN]).is_err());
    assert_eq!(writer.bytes_pending(), pending);
    JsonSerializer::serialize_to_writer(&mut writer, &1).unwrap();
    assert!(JsonSerializer::serialize_to_writer(&mut writer, &1).is_err());
    writer.write_end_object().unwrap();
    assert_eq!(
        String::from_utf8(writer.into_inner().unwrap()).unwrap(),
        "{\n  \"items\": [\n    \"\\u00E9\",\n    [\n      1\n    ]\n  ],\n  \"next\": 1\n}"
    );
}

#[test]
fn offsets_of_dates_are_not_escaped() {
    let date = DateTimeOffset::parse("2026-12-24T10:32:09.042+05:45").unwrap();
    assert_eq!(JsonSerializer::serialize(&date).unwrap(), "\"2026-12-24T10:32:09.042+05:45\"");
    assert_eq!(
        JsonSerializer::serialize(&BTreeMap::from([(date, 1)])).unwrap(),
        "{\"2026-12-24T10:32:09.042+05:45\":1}"
    );
    assert_eq!(JsonSerializer::serialize(&DateTimeOffset::MIN_VALUE).unwrap(), "\"0001-01-01T00:00:00+00:00\"");
    // A string of the same form is escaped.
    assert_eq!(
        JsonSerializer::serialize(&BTreeMap::from([("2026-12-24T10:32:09+05:45", "2026-12-24T10:32:09+05:45")]))
            .unwrap(),
        r#"{"2026-12-24T10:32:09\u002B05:45":"2026-12-24T10:32:09\u002B05:45"}"#
    );
}
