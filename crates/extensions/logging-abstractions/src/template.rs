//! Message templates: `"Order {OrderId} shipped to {City}"`.
//!
//! The log macros parse templates at compile time into a static
//! [`MessageTemplate`]; [`ParsedTemplate`] parses one at run time (and
//! [`ParsedTemplate::cached`] caches it, as .NET's `LogValuesFormatter`
//! does) for the method-call API.

use crate::{LogValue, OwnedLogValue};
use std::collections::HashMap;
use std::fmt::{self, Write};
use std::sync::{Arc, OnceLock, RwLock};

/// A range of the template text, as byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSpan {
    start: u32,
    end: u32,
}

impl TextSpan {
    /// A span; `start <= end`, both on character boundaries of the text.
    pub const fn new(start: u32, end: u32) -> Self {
        Self { start, end }
    }

    fn of<'t>(&self, text: &'t str) -> &'t str {
        &text[self.start as usize..self.end as usize]
    }
}

/// One `{Name,alignment:format}` hole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateHole {
    name: TextSpan,
    alignment: i32,
    format: Option<TextSpan>,
}

impl TemplateHole {
    /// A hole. `alignment` is 0 for none, positive to right-align, negative
    /// to left-align, as in composite formatting.
    pub const fn new(name: TextSpan, alignment: i32, format: Option<TextSpan>) -> Self {
        Self { name, alignment, format }
    }
}

/// A piece of a template: literal text or a hole (by index).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateSegment {
    /// Literal text (escaped braces already resolved).
    Literal(TextSpan),
    /// The hole with this index.
    Hole(u16),
}

/// A parsed message template, borrowed. Holes are matched to values by
/// position, as in .NET: the first hole takes the first argument, whatever
/// its name.
#[derive(Debug, Clone, Copy)]
pub struct MessageTemplate<'a> {
    text: &'a str,
    holes: &'a [TemplateHole],
    segments: &'a [TemplateSegment],
}

impl<'a> MessageTemplate<'a> {
    /// Assembles a template from parts. Used by the log macros, which
    /// validate the parts at compile time; [`ParsedTemplate::parse`] builds
    /// them at run time.
    #[doc(hidden)]
    pub const fn from_parts(text: &'a str, holes: &'a [TemplateHole], segments: &'a [TemplateSegment]) -> Self {
        Self { text, holes, segments }
    }

    /// The original text (`{OriginalFormat}`).
    pub fn text(&self) -> &'a str {
        self.text
    }

    /// The number of holes.
    pub fn hole_count(&self) -> usize {
        self.holes.len()
    }

    /// The name of hole `index`.
    pub fn hole_name(&self, index: usize) -> Option<&'a str> {
        self.holes.get(index).map(|h| h.name.of(self.text))
    }

    /// Iterates the hole names in order (`LogValuesFormatter.ValueNames`).
    pub fn hole_names(&self) -> impl ExactSizeIterator<Item = &'a str> + '_ {
        self.holes.iter().map(|h| h.name.of(self.text))
    }

    /// Writes the message with each hole replaced by its value. A missing
    /// value is written as the hole's original text.
    pub fn format<V: TemplateValues + ?Sized>(&self, out: &mut dyn Write, values: &V) -> fmt::Result {
        for segment in self.segments {
            match *segment {
                TemplateSegment::Literal(span) => out.write_str(span.of(self.text))?,
                TemplateSegment::Hole(index) => {
                    let hole = &self.holes[index as usize];
                    match values.value(index as usize) {
                        Some(value) => write_hole(out, &value, hole.alignment, hole.format.map(|f| f.of(self.text)))?,
                        None => {
                            out.write_char('{')?;
                            out.write_str(hole.name.of(self.text))?;
                            out.write_char('}')?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn write_hole(out: &mut dyn Write, value: &LogValue<'_>, alignment: i32, format: Option<&str>) -> fmt::Result {
    if alignment == 0 {
        return value.write_formatted(out, format);
    }
    let mut text = String::new();
    value.write_formatted(&mut text, format)?;
    let width = alignment.unsigned_abs() as usize;
    let pad = width.saturating_sub(text.chars().count());
    if alignment > 0 {
        for _ in 0..pad {
            out.write_char(' ')?;
        }
    }
    out.write_str(&text)?;
    if alignment < 0 {
        for _ in 0..pad {
            out.write_char(' ')?;
        }
    }
    Ok(())
}

/// The values for a template's holes, by position.
pub trait TemplateValues {
    /// The value for hole `index`, if one was supplied.
    fn value(&self, index: usize) -> Option<LogValue<'_>>;
}

impl TemplateValues for [LogValue<'_>] {
    fn value(&self, index: usize) -> Option<LogValue<'_>> {
        self.get(index).copied()
    }
}

impl TemplateValues for [OwnedLogValue] {
    fn value(&self, index: usize) -> Option<LogValue<'_>> {
        self.get(index).map(OwnedLogValue::as_log_value)
    }
}

/// A template parsed at run time, owning its parts.
#[derive(Debug, Clone)]
pub struct ParsedTemplate {
    text: Box<str>,
    holes: Box<[TemplateHole]>,
    segments: Box<[TemplateSegment]>,
}

/// The most templates [`ParsedTemplate::cached`] keeps, like .NET's
/// `FormattedLogValues` cache.
const MAX_CACHED_TEMPLATES: usize = 1024;

impl ParsedTemplate {
    /// Parses a template leniently, as .NET does at run time: `{{` and `}}`
    /// are literal braces, and malformed holes (no closing brace, a bad
    /// alignment) are kept as literal text.
    pub fn parse(text: &str) -> ParsedTemplate {
        let mut holes = Vec::new();
        let mut segments = Vec::new();
        let bytes = text.as_bytes();
        let mut literal_start = 0usize;
        let mut i = 0usize;
        let span = |s: usize, e: usize| TextSpan::new(s as u32, e as u32);
        let push_literal = |segments: &mut Vec<TemplateSegment>, s: usize, e: usize| {
            if e > s {
                segments.push(TemplateSegment::Literal(span(s, e)));
            }
        };
        while i < bytes.len() {
            match bytes[i] {
                b'{' if bytes.get(i + 1) == Some(&b'{') => {
                    push_literal(&mut segments, literal_start, i + 1);
                    i += 2;
                    literal_start = i;
                }
                b'}' if bytes.get(i + 1) == Some(&b'}') => {
                    push_literal(&mut segments, literal_start, i + 1);
                    i += 2;
                    literal_start = i;
                }
                b'{' => {
                    let Some(close) = text[i + 1..].find(['}', '{']).map(|c| c + i + 1) else { break };
                    if bytes[close] == b'{' {
                        i = close;
                        continue;
                    }
                    match parse_hole(text, i + 1, close) {
                        Some(hole) if holes.len() < u16::MAX as usize => {
                            push_literal(&mut segments, literal_start, i);
                            segments.push(TemplateSegment::Hole(holes.len() as u16));
                            holes.push(hole);
                            literal_start = close + 1;
                        }
                        _ => {}
                    }
                    i = close + 1;
                }
                _ => i += 1,
            }
        }
        push_literal(&mut segments, literal_start, bytes.len());
        ParsedTemplate { text: text.into(), holes: holes.into(), segments: segments.into() }
    }

    /// [`parse`](Self::parse) through a process-wide cache of up to 1024
    /// templates, so repeated calls with the same template parse it once.
    pub fn cached(text: &str) -> Arc<ParsedTemplate> {
        static CACHE: OnceLock<RwLock<HashMap<Box<str>, Arc<ParsedTemplate>>>> = OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        if let Some(found) = cache.read().unwrap_or_else(|e| e.into_inner()).get(text) {
            return found.clone();
        }
        let parsed = Arc::new(ParsedTemplate::parse(text));
        let mut map = cache.write().unwrap_or_else(|e| e.into_inner());
        if map.len() < MAX_CACHED_TEMPLATES {
            return map.entry(text.into()).or_insert(parsed).clone();
        }
        parsed
    }

    /// The borrowed form.
    pub fn as_template(&self) -> MessageTemplate<'_> {
        MessageTemplate { text: &self.text, holes: &self.holes, segments: &self.segments }
    }
}

/// Parses `Name[,alignment][:format]` between `start` and `end`.
fn parse_hole(text: &str, start: usize, end: usize) -> Option<TemplateHole> {
    let inner = &text[start..end];
    let format_at = inner.find(':');
    let head_end = format_at.unwrap_or(inner.len());
    let align_at = inner[..head_end].find(',');
    let name_end = align_at.unwrap_or(head_end);
    let name = inner[..name_end].trim();
    if name.is_empty() {
        return None;
    }
    let name_start = start + inner[..name_end].find(name).unwrap_or(0);
    let alignment = match align_at {
        Some(a) => inner[a + 1..head_end].trim().parse::<i32>().ok()?,
        None => 0,
    };
    let format = format_at.map(|f| TextSpan::new((start + f + 1) as u32, end as u32));
    Some(TemplateHole::new(TextSpan::new(name_start as u32, (name_start + name.len()) as u32), alignment, format))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(template: &str, values: &[LogValue<'_>]) -> String {
        let mut s = String::new();
        ParsedTemplate::parse(template).as_template().format(&mut s, values).unwrap();
        s
    }

    #[test]
    fn parses_holes_escapes_alignment_and_format() {
        let t = ParsedTemplate::parse("Order {OrderId} for {Customer,-6}| {Total:F2} {{literal}} {Pad,5}");
        let t = t.as_template();
        assert_eq!(t.hole_names().collect::<Vec<_>>(), ["OrderId", "Customer", "Total", "Pad"]);
        let mut s = String::new();
        t.format(&mut s, &[LogValue::I32(7), LogValue::Str("Ann"), LogValue::F64(9.5), LogValue::Str("x")][..])
            .unwrap();
        assert_eq!(s, "Order 7 for Ann   | 9.50 {literal}     x");
    }

    #[test]
    fn positional_and_missing_values() {
        assert_eq!(render("{A} {A} {B}", &[LogValue::I32(1), LogValue::I32(2)]), "1 2 {B}");
        assert_eq!(render("{0} and {1}", &[LogValue::Str("x"), LogValue::Null]), "x and (null)");
    }

    #[test]
    fn malformed_holes_stay_literal() {
        assert_eq!(render("open { brace", &[]), "open { brace");
        assert_eq!(render("{} empty", &[]), "{} empty");
        assert_eq!(render("{A,x} bad", &[LogValue::I32(1)]), "{A,x} bad");
        assert_eq!(render("a { {B}", &[LogValue::I32(1)]), "a { 1");
        assert_eq!(render("close } alone", &[]), "close } alone");
        assert_eq!(render("{ Name }", &[LogValue::I32(1)]), "1");
        assert_eq!(ParsedTemplate::parse("{ Name }").as_template().hole_name(0), Some("Name"));
    }

    #[test]
    fn cache_returns_the_same_parse() {
        let a = ParsedTemplate::cached("cached {X}");
        let b = ParsedTemplate::cached("cached {X}");
        assert!(Arc::ptr_eq(&a, &b));
    }
}
