//! Compares `Utf8JsonReader`, `Utf8JsonWriter` and `JsonDocument` with real
//! .NET 10 (`tests/dotnet/Tokens.cs`).

use rustnet_system::{DateTime, DateTimeKind, DateTimeOffset, Exception, Guid, decimal};
use rustnet_text_json::{
    JavaScriptEncoder, JsonCommentHandling, JsonDocument, JsonDocumentOptions, JsonElement, JsonEncodedText,
    JsonNumberHandling, JsonReaderOptions, JsonReaderState, JsonSerializer, JsonSerializerOptions, JsonTokenType,
    JsonValueKind, JsonWriterOptions, Utf8JsonReader, Utf8JsonWriter,
};
use std::fmt::Write;

fn error(ex: &Exception) -> String {
    let kind = ex.kind().full_name().to_owned();
    format!("{}: {}", kind.rsplit('.').next().unwrap(), ex.message())
}

fn shown<T: ToString>(result: Result<T, Exception>) -> String {
    result.map_or_else(|ex| format!("!{}", error(&ex)), |value| value.to_string())
}

fn float<T: serde::Serialize>(value: T) -> String {
    let options = JsonSerializerOptions {
        number_handling: JsonNumberHandling::ALLOW_NAMED_FLOATING_POINT_LITERALS,
        ..Default::default()
    };
    JsonSerializer::serialize_with_options(&value, &options).unwrap().replace('"', "")
}

fn boolean(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

fn string<T: ToString>(value: Option<T>) -> String {
    value.map_or("null".to_owned(), |text| text.to_string())
}

fn hex(bytes: Vec<u8>) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn date(value: DateTime) -> String {
    let value = if value.kind() == DateTimeKind::Local { value.to_universal_time() } else { value };
    value.to_string_format("O").unwrap()
}

fn offset(value: DateTimeOffset, json: &str) -> String {
    // Without an offset it is the one of this computer.
    if json.contains(['Z', '+']) { value.to_universal_time().to_string_format("O").unwrap() } else { "local".into() }
}

fn reader_options(name: &str) -> JsonReaderOptions {
    JsonReaderOptions {
        comment_handling: match name {
            _ if name.contains('s') => JsonCommentHandling::Skip,
            _ if name.contains('a') => JsonCommentHandling::Allow,
            _ => JsonCommentHandling::Disallow,
        },
        allow_trailing_commas: name.contains(','),
        allow_multiple_values: name.contains('m'),
        max_depth: if name.contains('2') { 2 } else { 0 },
    }
}

/// Reads as many tokens as there are. `offset` is where the block starts.
fn append_tokens(reader: &mut Utf8JsonReader<'_>, offset: usize, result: &mut String) -> Result<(), Exception> {
    while reader.read()? {
        writeln!(
            result,
            "{:?} {}-{} {} {}{}",
            reader.token_type(),
            offset + reader.token_start_index(),
            offset + reader.bytes_consumed(),
            reader.current_depth(),
            if reader.value_is_escaped() { "\\" } else { "" },
            String::from_utf8_lossy(reader.value_span())
        )
        .unwrap();
    }
    Ok(())
}

fn finish(mut result: String, read: Result<(), Exception>, position: usize, last: JsonTokenType) -> String {
    match read {
        Ok(()) => write!(result, "end {position} {last:?}").unwrap(),
        Err(ex) => write!(result, "!{}", ex.message()).unwrap(),
    }
    result
}

fn tokens(name: &str, json: &str) -> String {
    let mut reader = Utf8JsonReader::with_options(json, reader_options(name));
    let mut result = String::new();
    let read = append_tokens(&mut reader, 0, &mut result);
    finish(result, read, reader.bytes_consumed(), reader.token_type())
}

/// Reads `json` in blocks that end at these positions.
fn tokens_in_blocks(name: &str, json: &[u8], ends: &[usize]) -> String {
    let mut state = JsonReaderState::new(reader_options(name));
    let (mut result, mut start) = (String::new(), 0);
    for end in ends.iter().copied().chain([json.len()]) {
        let is_final_block = end == json.len();
        let mut reader = Utf8JsonReader::with_state(&json[start..end], is_final_block, state);
        let read = append_tokens(&mut reader, start, &mut result);
        start += reader.bytes_consumed();
        if is_final_block || read.is_err() {
            return finish(result, read, start, reader.token_type());
        }
        state = reader.current_state();
    }
    unreachable!()
}

fn reader_values(json: &str) -> String {
    let mut reader = Utf8JsonReader::new(json);
    reader.read().unwrap();
    [
        shown(reader.get_string().map(string)),
        shown(reader.get_boolean().map(boolean)),
        shown(reader.get_byte()),
        shown(reader.get_sbyte()),
        shown(reader.get_int16()),
        shown(reader.get_int32()),
        shown(reader.get_int64()),
        shown(reader.get_uint16()),
        shown(reader.get_uint32()),
        shown(reader.get_uint64()),
        shown(reader.get_single().map(float)),
        shown(reader.get_double().map(float)),
        shown(reader.get_decimal()),
        shown(reader.get_date_time().map(date)),
        shown(reader.get_date_time_offset().map(|value| offset(value, json))),
        shown(reader.get_guid()),
        shown(reader.get_bytes_from_base64().map(hex)),
        shown(reader.value_text_equals("ab").map(boolean)),
        shown(reader.get_comment()),
    ]
    .join("\n")
}

fn element_values(json: &str) -> String {
    let element = JsonElement::parse(json).unwrap();
    [
        shown(element.get_string().map(string)),
        shown(element.get_boolean().map(boolean)),
        shown(element.get_byte()),
        shown(element.get_sbyte()),
        shown(element.get_int16()),
        shown(element.get_int32()),
        shown(element.get_int64()),
        shown(element.get_uint16()),
        shown(element.get_uint32()),
        shown(element.get_uint64()),
        shown(element.get_single().map(float)),
        shown(element.get_double().map(float)),
        shown(element.get_decimal()),
        shown(element.get_date_time().map(date)),
        shown(element.get_date_time_offset().map(|value| offset(value, json))),
        shown(element.get_guid()),
        shown(element.get_bytes_from_base64().map(hex)),
        shown(element.value_equals("ab").map(boolean)),
        shown(element.get_array_length()),
        shown(element.get_property_count()),
        shown(element.get(0)),
        shown(element.get(1)),
        shown(element.get_property("a")),
        shown(element.get_property("b")),
        shown(element.enumerate_array().map(Iterator::count)),
        shown(element.enumerate_object().map(Iterator::count)),
        shown(element.get_raw_text()),
        element.to_string(),
    ]
    .join("\n")
}

fn written(document: &JsonDocument, indented: bool, encoder: JavaScriptEncoder) -> Result<String, Exception> {
    let options = JsonWriterOptions { indented, new_line: "\n", encoder, ..Default::default() };
    let mut writer = Utf8JsonWriter::with_options(Vec::new(), options)?;
    document.write_to(&mut writer)?;
    Ok(String::from_utf8(writer.into_inner()?).unwrap())
}

fn document(name: &str, json: &str) -> Result<String, Exception> {
    fn walk(element: &JsonElement, result: &mut String) -> Result<(), Exception> {
        writeln!(result, "{:?} {} {element}", element.value_kind(), element.get_raw_text()?).unwrap();
        assert_eq!(&element.detach(), element);
        assert_eq!(element.detach().get_raw_text()?, element.get_raw_text()?);
        if element.value_kind() == JsonValueKind::Array {
            for (i, item) in element.enumerate_array()?.enumerate() {
                assert_eq!(element.get(i)?.get_raw_text()?, item.get_raw_text()?);
                walk(&item, result)?;
            }
        }
        if element.value_kind() != JsonValueKind::Object {
            return Ok(());
        }
        for name in ["a", "é", "x"] {
            match element.try_get_property(name)? {
                Some(found) => writeln!(result, "{name}={}", found.get_raw_text()?).unwrap(),
                None => writeln!(result, "no {name}").unwrap(),
            }
        }
        for property in element.enumerate_object()? {
            assert!(property.name_equals(&property.name()?));
            writeln!(result, "{}: {property}", property.name()?).unwrap();
            walk(property.value(), result)?;
        }
        Ok(())
    }
    let options = JsonDocumentOptions {
        comment_handling: if name.contains('s') { JsonCommentHandling::Skip } else { JsonCommentHandling::Disallow },
        allow_trailing_commas: name.contains(','),
        allow_duplicate_properties: !name.contains('u'),
        ..Default::default()
    };
    let document = JsonDocument::parse_with_options(json, &options)?;
    let mut result = String::new();
    walk(&document.root_element(), &mut result)?;
    result += &written(&document, false, JavaScriptEncoder::DEFAULT)?;
    // The serializer writes it in the same way.
    assert!(result.ends_with(&JsonSerializer::serialize(&document)?));
    result.push('\n');
    result += &written(&document, true, JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING)?;
    Ok(result)
}

fn write_op(writer: &mut Utf8JsonWriter<&mut Vec<u8>>, op: char) -> Result<(), Exception> {
    match op {
        '{' => writer.write_start_object(),
        '}' => writer.write_end_object(),
        '[' => writer.write_start_array(),
        ']' => writer.write_end_array(),
        'O' => writer.write_start_object_with_name("o"),
        'A' => writer.write_start_array_with_name("a<"),
        'n' => writer.write_property_name("né"),
        'e' => writer.write_property_name(&JsonEncodedText::encode("e\"")),
        's' => writer.write_string_value("s\n\"+é😀"),
        'S' => writer.write_string("S", "x"),
        'z' => writer.write_string_value(None::<&str>),
        'Z' => writer.write_string("Z", None::<String>),
        '1' => writer.write_number_value(1),
        '2' => writer.write_number("2", 2.5),
        '3' => writer.write_number_value(1e20),
        '4' => writer.write_number_value(decimal!(1.50)),
        '5' => writer.write_number_value(f64::NAN),
        't' => writer.write_boolean_value(true),
        'T' => writer.write_boolean("T", false),
        '0' => writer.write_null_value(),
        'N' => writer.write_null("N"),
        'b' => writer.write_base64_string_value(&[1, 2]),
        'B' => writer.write_base64_string("B", &[255, 254, 253]),
        'c' => writer.write_comment_value("c"),
        'C' => writer.write_comment_value("*/"),
        'r' => writer.write_raw_value("[1, 2]"),
        'R' => writer.write_raw_value("[1"),
        'q' => writer.write_raw_value_unchecked("x y"),
        'Q' => writer.write_raw_value(""),
        'd' => writer.write_string_value(DateTimeOffset::parse("2026-12-24T10:32:09.042+05:45")?),
        'D' => writer.write_string_value(JsonSerializer::deserialize::<DateTime>("\"2026-12-24T10:32:09Z\"")?),
        'g' => writer.write_string_value(Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e")?),
        'u' => writer.write_string_value_segment("u<", false),
        'U' => writer.write_string_value_segment("U", true),
        'v' => writer.write_utf8_string_value_segment(&[0x76, 0xe2, 0x82], false),
        'w' => writer.write_utf8_string_value_segment(&[0xac], false),
        'x' => writer.write_utf8_string_value_segment(&[0xff, 0xf0, 0x9f], false),
        'V' => writer.write_utf8_string_value_segment(&[0x56], true),
        'y' => writer.write_base64_string_segment(&[1, 2], false),
        'Y' => writer.write_base64_string_segment(&[3, 4], true),
        'f' => writer.flush(),
        _ => panic!("{op}"),
    }
}

fn write(name: &str, script: &str) -> String {
    let has = |c| name.contains(c);
    let options = JsonWriterOptions {
        encoder: if has('r') { JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING } else { JavaScriptEncoder::DEFAULT },
        indented: has('i'),
        indent_character: if has('t') { '\t' } else { ' ' },
        indent_size: if has('t') { 1 } else { 2 },
        new_line: if has('t') { "\r\n" } else { "\n" },
        max_depth: if has('3') { 3 } else { 0 },
        skip_validation: has('s'),
    };
    let mut json = Vec::new();
    let mut writer = Utf8JsonWriter::with_options(&mut json, options).unwrap();
    let (mut result, mut errors) = (String::new(), 0);
    for op in script.chars() {
        if errors == 3 {
            break;
        }
        let before = (writer.bytes_pending(), writer.current_depth());
        if let Err(ex) = write_op(&mut writer, op) {
            errors += 1;
            writeln!(result, "{op} {}", error(&ex)).unwrap();
            assert_eq!((writer.bytes_pending(), writer.current_depth()), before, "{script}");
        }
    }
    writeln!(result, "{} {} {}", writer.current_depth(), writer.bytes_pending(), writer.bytes_committed()).unwrap();
    writer.flush().unwrap();
    drop(writer);
    result + &String::from_utf8(json).unwrap()
}

/// Where rustnet is meant to differ.
const DIFFERENCES: &[(&str, &str)] = &[
    // .NET takes a value without a comma after a comment.
    ("tokens", "[true//d\n[1,2]0:"),
    // The message is another one after a comment.
    ("tokens", "//d\n] \"\\n\"\n:[/*c*/"),
    ("tokens", "/*c*/]xnull\"b\":"),
    // Comparing it is an exception.
    ("reader", "\"\\ud800\""),
    ("element", "\"\\ud800\""),
];

/// Where only the message differs.
fn is_similar(expected: &str, actual: &str) -> bool {
    let (Some((before, message)), Some((same, other))) = (expected.rsplit_once("!'"), actual.rsplit_once("!'")) else {
        return false;
    };
    // .NET says that a comment comes after a value even where there is none,
    // and shows everything that follows an invalid literal.
    before == same
        && (message.starts_with("/' is invalid after a value") && other.starts_with("/' is an invalid start of a")
            || matches!(
                [message, other].map(|text| text.split_once(" is an invalid JSON literal")),
                [Some((_, expected)), Some((_, actual))] if expected == actual
            ))
}

#[test]
fn same_as_dotnet() {
    let mut differences = Vec::new();
    for line in include_str!("dotnet/tokens.txt").lines() {
        let [kind, name, input, expected] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let [input, expected]: [String; 2] = [input, expected].map(|text| serde_json::from_str(text).unwrap());
        let actual = match kind {
            "tokens" => {
                let actual = tokens(name, &input);
                for end in 0..=input.len() {
                    assert_eq!(tokens_in_blocks(name, input.as_bytes(), &[end]), actual, "{input} until {end}");
                }
                let every_byte: Vec<_> = (0..input.len()).collect();
                assert_eq!(tokens_in_blocks(name, input.as_bytes(), &every_byte), actual, "{input}");
                actual
            }
            "reader" => reader_values(&input),
            "element" => element_values(&input),
            "document" => shown(document(name, &input)),
            "equal" => {
                let (a, b) = input.split_once('\n').unwrap();
                let [a, b] = [a, b].map(|json| JsonElement::parse(json).unwrap());
                assert_eq!(a == b, b == a);
                boolean(a == b).to_owned()
            }
            _ => write(name, &input),
        };
        let actual = [
            ("The requested operation requires an element of type", "wants"),
            ("but the target element has type", "is"),
            ("Cannot get the value of a token type", "is"),
            (
                "JsonNumberHandling::ALLOW_NAMED_FLOATING_POINT_LITERALS'",
                "JsonNumberHandling.AllowNamedFloatingPointLiterals' (see https://learn.microsoft.com/dotnet/api/\
                 system.text.json.serialization.jsonnumberhandling)",
            ),
            ("Either the JSON value is not in a supported format, or is out of bounds for", "bounds"),
        ]
        .iter()
        .fold(actual, |text, (long, short)| text.replace(long, short));
        let is_different = DIFFERENCES.contains(&(kind, &input));
        if (actual != expected) != is_different && !is_similar(&expected, &actual) {
            differences.push(format!("{kind} {name} {input:?}\n  .NET {expected:?}\n  rust {actual:?}"));
        }
    }
    assert!(differences.is_empty(), "{} differences:\n{}", differences.len(), differences.join("\n"));
}
