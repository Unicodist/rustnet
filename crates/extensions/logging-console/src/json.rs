//! `JsonConsoleFormatter`.

use crate::formatter::{ConsoleFormatter, ConsoleFormatterNames, NEW_LINE, message_of, timestamp};
use crate::options::{JsonConsoleFormatterOptions, JsonEncoder, JsonWriterOptions, OptionsSource};
use rustnet_extensions_logging::{IExternalScopeProvider, LogEntry, LogState, LogValue};
use rustnet_system::IFormattable;
use std::fmt::Write;

/// `JsonConsoleFormatter`: one JSON object per entry.
///
/// ```text
/// {"EventId":0,"LogLevel":"Information","Category":"MyApp","Message":"Hello Ann","State":{"Message":"Hello Ann","Name":"Ann","{OriginalFormat}":"Hello {Name}"}}
/// ```
pub struct JsonConsoleFormatter {
    options: OptionsSource<JsonConsoleFormatterOptions>,
}

impl JsonConsoleFormatter {
    /// A formatter with the given options.
    pub fn new(options: OptionsSource<JsonConsoleFormatterOptions>) -> Self {
        Self { options }
    }
}

impl ConsoleFormatter for JsonConsoleFormatter {
    fn name(&self) -> &str {
        ConsoleFormatterNames::JSON
    }

    fn write(&self, entry: &LogEntry<'_>, scope_provider: Option<&dyn IExternalScopeProvider>, out: &mut String) {
        let options = self.options.get();
        let message = message_of(entry);
        let mut w = JsonWriter::new(out, options.json_writer_options);
        w.start_object(None);
        if let Some(ts) = timestamp(options.timestamp_format.as_deref(), options.use_utc_timestamp) {
            w.string(Some("Timestamp"), &ts);
        }
        w.raw_number(Some("EventId"), &entry.event_id.id().to_string());
        w.string(Some("LogLevel"), entry.log_level.name());
        w.string(Some("Category"), entry.category);
        w.string(Some("Message"), &message);
        if let Some(exception) = entry.exception {
            w.string(Some("Exception"), &exception.to_string());
        }
        w.start_object(Some("State"));
        w.string(Some("Message"), &message);
        write_properties(&mut w, entry.state);
        w.end_object();
        if let Some(scopes) = scope_provider.filter(|_| options.include_scopes) {
            w.start_array(Some("Scopes"));
            scopes.for_each_scope(&mut |scope| {
                if scope.property_count() > 0 {
                    w.start_object(None);
                    w.string(Some("Message"), &scope.to_string());
                    write_properties(&mut w, scope);
                    w.end_object();
                } else {
                    w.string(None, &scope.to_string());
                }
            });
            w.end_array();
        }
        w.end_object();
        out.push_str(NEW_LINE);
    }
}

fn write_properties(w: &mut JsonWriter<'_>, state: &dyn LogState) {
    for i in 0..state.property_count() {
        if let Some((name, value)) = state.property(i) {
            write_value(w, Some(name), value);
        }
    }
}

/// `WriteItem`: numbers and booleans keep their JSON type, `null` is
/// `null`, everything else is its string form.
fn write_value(w: &mut JsonWriter<'_>, name: Option<&str>, value: LogValue<'_>) {
    match value {
        LogValue::Null => w.raw(name, "null"),
        LogValue::Bool(b) => w.raw(name, if b { "true" } else { "false" }),
        LogValue::F32(v) if v.is_finite() => w.raw_number(name, &round_trip(&v)),
        LogValue::F64(v) if v.is_finite() => w.raw_number(name, &round_trip(&v)),
        LogValue::F32(_) | LogValue::F64(_) => w.string(name, &value.to_string()),
        LogValue::Decimal(v) => w.raw_number(name, &v.to_string()),
        v if v.as_i128().is_some() => w.raw_number(name, &v.to_string()),
        LogValue::U128(v) => w.raw_number(name, &v.to_string()),
        other => w.string(name, &other.to_string()),
    }
}

fn round_trip(value: &dyn IFormattable) -> String {
    let mut s = String::new();
    let _ = value.format_to(&mut s, "R", None);
    s
}

/// A minimal `Utf8JsonWriter` with .NET's escaping and indentation.
struct JsonWriter<'a> {
    out: &'a mut String,
    options: JsonWriterOptions,
    /// For each open container: whether it has an element yet.
    stack: Vec<bool>,
}

impl<'a> JsonWriter<'a> {
    fn new(out: &'a mut String, options: JsonWriterOptions) -> Self {
        Self { out, options, stack: Vec::new() }
    }

    fn indent(&mut self) {
        self.out.push_str(NEW_LINE);
        for _ in 0..self.stack.len() {
            self.out.push_str("  ");
        }
    }

    fn begin_value(&mut self, name: Option<&str>) {
        if let Some(has_items) = self.stack.last_mut() {
            let first = !*has_items;
            *has_items = true;
            if !first {
                self.out.push(',');
            }
            if self.options.indented {
                self.indent();
            }
        }
        if let Some(name) = name {
            self.escaped(name);
            self.out.push(':');
            if self.options.indented {
                self.out.push(' ');
            }
        }
    }

    fn start_object(&mut self, name: Option<&str>) {
        self.begin_value(name);
        self.out.push('{');
        self.stack.push(false);
    }

    fn start_array(&mut self, name: Option<&str>) {
        self.begin_value(name);
        self.out.push('[');
        self.stack.push(false);
    }

    fn end(&mut self, close: char) {
        let had_items = self.stack.pop().unwrap_or(false);
        if self.options.indented && had_items {
            self.indent();
        }
        self.out.push(close);
    }

    fn end_object(&mut self) {
        self.end('}');
    }

    fn end_array(&mut self) {
        self.end(']');
    }

    fn raw(&mut self, name: Option<&str>, literal: &str) {
        self.begin_value(name);
        self.out.push_str(literal);
    }

    fn raw_number(&mut self, name: Option<&str>, number: &str) {
        self.raw(name, number);
    }

    fn string(&mut self, name: Option<&str>, value: &str) {
        self.begin_value(name);
        self.escaped(value);
    }

    fn escaped(&mut self, value: &str) {
        let relaxed = self.options.encoder == JsonEncoder::UnsafeRelaxedJsonEscaping;
        self.out.push('"');
        for c in value.chars() {
            match c {
                '"' if relaxed => self.out.push_str("\\\""),
                '\\' => self.out.push_str("\\\\"),
                '\n' => self.out.push_str("\\n"),
                '\r' => self.out.push_str("\\r"),
                '\t' => self.out.push_str("\\t"),
                '\u{8}' => self.out.push_str("\\b"),
                '\u{c}' => self.out.push_str("\\f"),
                c if (c as u32) < 0x20 || c == '\u{7f}' => {
                    let _ = write!(self.out, "\\u{:04X}", c as u32);
                }
                '"' | '&' | '\'' | '+' | '<' | '>' | '`' if !relaxed => {
                    let _ = write!(self.out, "\\u{:04X}", c as u32);
                }
                c if !relaxed && !c.is_ascii() => {
                    let mut units = [0u16; 2];
                    for unit in c.encode_utf16(&mut units) {
                        let _ = write!(self.out, "\\u{:04X}", unit);
                    }
                }
                c => self.out.push(c),
            }
        }
        self.out.push('"');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_matches_the_encoders() {
        let mut s = String::new();
        JsonWriter::new(&mut s, JsonWriterOptions::default()).escaped("a\"<é😀\n\\");
        assert_eq!(s, r#""a\u0022\u003C\u00E9\uD83D\uDE00\n\\""#);
        s.clear();
        let relaxed = JsonWriterOptions { encoder: JsonEncoder::UnsafeRelaxedJsonEscaping, ..Default::default() };
        JsonWriter::new(&mut s, relaxed).escaped("a\"<é\u{1}");
        assert_eq!(s, "\"a\\\"<é\\u0001\"");
    }

    #[test]
    fn indentation() {
        let mut s = String::new();
        let mut w = JsonWriter::new(&mut s, JsonWriterOptions { indented: true, ..Default::default() });
        w.start_object(None);
        w.raw(Some("A"), "1");
        w.start_array(Some("B"));
        w.end_array();
        w.start_object(Some("C"));
        w.string(Some("D"), "x");
        w.end_object();
        w.end_object();
        let nl = NEW_LINE;
        assert_eq!(s, format!("{{{nl}  \"A\": 1,{nl}  \"B\": [],{nl}  \"C\": {{{nl}    \"D\": \"x\"{nl}  }}{nl}}}"));
    }
}
