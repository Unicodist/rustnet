//! Replacement patterns such as `$1-${name}`, ported from
//! `RegexReplacement.cs` and the parser's `ScanReplacement`.

use std::ops::Range;

use rustnet_system::Result;

use crate::RegexOptions;
use crate::error::{RegexParseError, parse_exception};
use crate::parser::{Groups, is_name_char, scan_decimal};

#[derive(Debug, PartialEq)]
enum Part {
    Text(String),
    /// `$1`, `${name}` or `$&`, by slot.
    Group(usize),
    /// ``$` ``
    Left,
    /// `$'`
    Right,
    /// `$_`
    Whole,
}

#[derive(Debug)]
pub(crate) struct Replacement {
    pub pattern: String,
    parts: Vec<Part>,
}

impl Replacement {
    pub fn parse(pattern: &str, groups: &Groups, options: RegexOptions) -> Result<Self> {
        let mut parts = Vec::new();
        if !pattern.contains('$') {
            if !pattern.is_empty() {
                parts.push(Part::Text(pattern.to_owned()));
            }
            return Ok(Self { pattern: pattern.to_owned(), parts });
        }
        let chars: Vec<char> = pattern.chars().collect();
        let ecma = options.has_flag(RegexOptions::ECMA_SCRIPT);
        let mut text = String::new();
        let mut pos = 0;
        while let Some(&c) = chars.get(pos) {
            pos += 1;
            if c != '$' {
                text.push(c);
                continue;
            }
            match scan_dollar(&chars, &mut pos, groups, ecma) {
                Some(Some(part)) => {
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    parts.push(part);
                }
                Some(None) => text.push('$'),
                None => {
                    return Err(parse_exception(
                        RegexParseError::QuantifierOrCaptureGroupOutOfRange,
                        pattern,
                        chars[..pos].iter().map(|c| c.len_utf8()).sum(),
                        "Quantifier and capture group numbers must be less than or equal to Int32.MaxValue.",
                    ));
                }
            }
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        Ok(Self { pattern: pattern.to_owned(), parts })
    }

    /// Adds the replacement for one match to `result`. `bounds` is the part
    /// of `text` that was searched, and `span` gives the start and length of
    /// a group.
    pub fn append(
        &self,
        result: &mut String,
        text: &str,
        bounds: Range<usize>,
        span: impl Fn(usize) -> Option<(usize, usize)>,
    ) {
        let (index, length) = span(0).unwrap_or_default();
        for part in &self.parts {
            result.push_str(match part {
                Part::Text(text) => text,
                Part::Group(slot) => span(*slot).map_or("", |(index, length)| &text[index..index + length]),
                Part::Left => &text[bounds.start..index],
                Part::Right => &text[index + length..bounds.end],
                Part::Whole => text,
            });
        }
    }
}

/// What follows a `$`. `Some(None)` if it is just a dollar sign, `None` if a
/// number is too large.
fn scan_dollar(chars: &[char], pos: &mut usize, groups: &Groups, ecma: bool) -> Option<Option<Part>> {
    let start = *pos;
    let Some(&first) = chars.get(start) else { return Some(None) };
    let braced = first == '{' && chars.len() > start + 1;
    if braced {
        *pos += 1;
    }
    let c = chars[*pos];
    if c.is_ascii_digit() {
        if !braced && ecma {
            // As many digits as make the number of a group.
            let mut found = None;
            let mut number = 0i32;
            while let Some(digit) = chars.get(*pos).and_then(|c| c.to_digit(10)) {
                number = number.checked_mul(10)?.checked_add(digit as i32)?;
                *pos += 1;
                if let Some(slot) = groups.slot_of_number(number) {
                    found = Some((slot, *pos));
                }
            }
            if let Some((slot, end)) = found {
                *pos = end;
                return Some(Some(Part::Group(slot)));
            }
        } else {
            let number = scan_decimal(chars, pos)?;
            if !braced || chars.get(*pos) == Some(&'}') {
                if let Some(slot) = groups.slot_of_number(number) {
                    *pos += usize::from(braced);
                    return Some(Some(Part::Group(slot)));
                }
            }
        }
    } else if braced {
        let length = chars[*pos..].iter().take_while(|&&c| is_name_char(c)).count();
        let end = *pos + length;
        if length > 0 && chars.get(end) == Some(&'}') {
            let name: String = chars[*pos..end].iter().collect();
            if let Some(slot) = groups.slot_of_name(&name) {
                *pos = end + 1;
                return Some(Some(Part::Group(slot)));
            }
        }
    } else {
        let part = match c {
            '$' => {
                *pos += 1;
                return Some(None);
            }
            '&' => Some(Part::Group(0)),
            '`' => Some(Part::Left),
            '\'' => Some(Part::Right),
            '+' => Some(Part::Group(groups.count() - 1)),
            '_' => Some(Part::Whole),
            _ => None,
        };
        if part.is_some() {
            *pos += 1;
            return Some(part);
        }
    }
    *pos = start;
    Some(None)
}
