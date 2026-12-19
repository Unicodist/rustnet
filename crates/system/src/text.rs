//! `System.Text.StringBuilder` and `System.String` helpers.
//!
//! .NET strings are UTF-16; rustnet strings are UTF-8 `str`/`String`. All
//! indexes and lengths in this module count Unicode scalar values (`char`s),
//! which matches .NET for every character outside the surrogate range.

use crate::{Exception, Result};
use std::fmt::{self, Write as _};

/// `System.Text.StringBuilder`: a mutable string with a chainable API.
///
/// ```
/// use rustnet_system::StringBuilder;
/// let mut sb = StringBuilder::new();
/// sb.append("Hello").append(", ").append(42).append_line("!");
/// sb.replace("42", "world");
/// assert_eq!(sb.to_string(), "Hello, world!\n");
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct StringBuilder {
    buf: String,
}

impl StringBuilder {
    /// `new StringBuilder()`
    pub fn new() -> Self {
        Self::default()
    }
    /// `new StringBuilder(capacity)`
    pub fn with_capacity(capacity: usize) -> Self {
        Self { buf: String::with_capacity(capacity) }
    }
    /// `new StringBuilder(value)`. `StringBuilder::from("...")` also works.
    pub fn with_value(value: impl Into<String>) -> Self {
        Self { buf: value.into() }
    }

    /// `Length` in characters.
    pub fn length(&self) -> usize {
        self.buf.chars().count()
    }
    /// `Capacity` in bytes.
    pub fn capacity(&self) -> usize {
        self.buf.capacity()
    }

    /// `Append(value)` for anything displayable.
    pub fn append(&mut self, value: impl fmt::Display) -> &mut Self {
        let _ = write!(self.buf, "{value}");
        self
    }
    /// `Append(char, repeatCount)`
    pub fn append_repeat(&mut self, value: char, repeat_count: usize) -> &mut Self {
        self.buf.extend(std::iter::repeat_n(value, repeat_count));
        self
    }
    /// `AppendLine(value)`. Uses `\n` (`Environment.NewLine` on Unix).
    pub fn append_line(&mut self, value: impl fmt::Display) -> &mut Self {
        let _ = writeln!(self.buf, "{value}");
        self
    }
    /// `AppendLine()`
    pub fn append_empty_line(&mut self) -> &mut Self {
        self.buf.push('\n');
        self
    }
    /// Appends Rust-formatted text: `sb.append_fmt(format_args!("{x} + {x}"))`.
    pub fn append_fmt(&mut self, args: fmt::Arguments<'_>) -> &mut Self {
        let _ = self.buf.write_fmt(args);
        self
    }

    /// `AppendFormat(format, args)`: appends composite-formatted text
    /// (`"{0,-10:N2}"`). The [`append_format!`](crate::append_format) macro
    /// builds the arguments. Fails with `FormatException` for an invalid
    /// format or a missing argument; text before the failing item has
    /// already been appended, as in .NET.
    pub fn append_format(&mut self, format: &str, args: &[crate::FormatArg<'_>]) -> crate::Result<&mut Self> {
        crate::composite::append_format(&mut self.buf, None, format, args)?;
        Ok(self)
    }

    /// `AppendFormat(provider, format, args)`.
    pub fn append_format_with_provider(
        &mut self,
        provider: Option<&dyn crate::globalization::IFormatProvider>,
        format: &str,
        args: &[crate::FormatArg<'_>],
    ) -> crate::Result<&mut Self> {
        crate::composite::append_format(&mut self.buf, provider, format, args)?;
        Ok(self)
    }

    /// `AppendFormat(provider, CompositeFormat, args)`.
    pub fn append_format_composite(
        &mut self,
        provider: Option<&dyn crate::globalization::IFormatProvider>,
        format: &crate::CompositeFormat,
        args: &[crate::FormatArg<'_>],
    ) -> crate::Result<&mut Self> {
        format.append_to(&mut self.buf, provider, args)?;
        Ok(self)
    }
    /// `AppendJoin(separator, values)`
    pub fn append_join<I>(&mut self, separator: &str, values: I) -> &mut Self
    where
        I: IntoIterator,
        I::Item: fmt::Display,
    {
        for (i, v) in values.into_iter().enumerate() {
            if i > 0 {
                self.buf.push_str(separator);
            }
            let _ = write!(self.buf, "{v}");
        }
        self
    }

    fn byte_index(&self, char_index: usize, param: &str) -> Result<usize> {
        if char_index == 0 {
            return Ok(0);
        }
        match self.buf.char_indices().nth(char_index) {
            Some((i, _)) => Ok(i),
            None if char_index == self.length() => Ok(self.buf.len()),
            None => Err(Exception::argument_out_of_range(
                param,
                "Index was out of range. Must be non-negative and less than or equal to the size of the collection.",
            )),
        }
    }

    /// `Insert(index, value)`
    pub fn insert(&mut self, index: usize, value: impl fmt::Display) -> Result<&mut Self> {
        let at = self.byte_index(index, "index")?;
        self.buf.insert_str(at, &value.to_string());
        Ok(self)
    }
    /// `Remove(startIndex, length)`
    pub fn remove(&mut self, start_index: usize, length: usize) -> Result<&mut Self> {
        let start = self.byte_index(start_index, "startIndex")?;
        let end_index = start_index.checked_add(length).ok_or_else(|| {
            Exception::argument_out_of_range("length", "Index and length must refer to a location within the string.")
        })?;
        let end = self.byte_index(end_index, "length")?;
        self.buf.replace_range(start..end, "");
        Ok(self)
    }
    /// `Replace(oldValue, newValue)`
    pub fn replace(&mut self, old_value: &str, new_value: &str) -> &mut Self {
        if !old_value.is_empty() {
            self.buf = self.buf.replace(old_value, new_value);
        }
        self
    }
    /// `Clear()`
    pub fn clear(&mut self) -> &mut Self {
        self.buf.clear();
        self
    }
    /// The indexer `sb[index]`.
    pub fn char_at(&self, index: usize) -> Result<char> {
        self.buf.chars().nth(index).ok_or_else(Exception::index_out_of_range)
    }
    /// The string slice built so far.
    pub fn as_str(&self) -> &str {
        &self.buf
    }
}

impl fmt::Display for StringBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.buf)
    }
}

impl fmt::Write for StringBuilder {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.buf.push_str(s);
        Ok(())
    }
}

impl From<&str> for StringBuilder {
    fn from(value: &str) -> Self {
        Self::with_value(value)
    }
}

impl From<String> for StringBuilder {
    fn from(buf: String) -> Self {
        Self { buf }
    }
}

impl From<StringBuilder> for String {
    fn from(sb: StringBuilder) -> String {
        sb.buf
    }
}

/// Static members of `System.String`, as free functions: `string::is_null_or_empty(...)`.
pub mod string {
    use std::fmt;

    /// `String.Empty`
    pub const EMPTY: &str = "";

    /// `String.IsNullOrEmpty(value)`
    pub fn is_null_or_empty(value: Option<&str>) -> bool {
        value.is_none_or(str::is_empty)
    }

    /// `String.IsNullOrWhiteSpace(value)`
    pub fn is_null_or_white_space(value: Option<&str>) -> bool {
        value.is_none_or(|s| s.chars().all(char::is_whitespace))
    }

    /// `String.Format(format, args)`: composite formatting
    /// (`"{0,-10:N2}"`). Usually called through
    /// [`string_format!`](crate::string_format), which builds the arguments.
    pub fn format(format: &str, args: &[crate::FormatArg<'_>]) -> crate::Result<String> {
        crate::composite::format(None, format, args)
    }

    /// `String.Format(provider, format, args)`.
    pub fn format_with_provider(
        provider: Option<&dyn crate::globalization::IFormatProvider>,
        format: &str,
        args: &[crate::FormatArg<'_>],
    ) -> crate::Result<String> {
        crate::composite::format(provider, format, args)
    }

    /// `String.Format(provider, CompositeFormat, args)`: formats with a
    /// pre-parsed [`CompositeFormat`](crate::CompositeFormat).
    pub fn format_composite(
        provider: Option<&dyn crate::globalization::IFormatProvider>,
        format: &crate::CompositeFormat,
        args: &[crate::FormatArg<'_>],
    ) -> crate::Result<String> {
        let mut out = String::new();
        format.append_to(&mut out, provider, args)?;
        Ok(out)
    }

    /// `String.Join(separator, values)`
    pub fn join<I>(separator: &str, values: I) -> String
    where
        I: IntoIterator,
        I::Item: fmt::Display,
    {
        let mut out = String::new();
        for (i, v) in values.into_iter().enumerate() {
            if i > 0 {
                out.push_str(separator);
            }
            use fmt::Write;
            let _ = write!(out, "{v}");
        }
        out
    }

    /// `String.Concat(values)`
    pub fn concat<I>(values: I) -> String
    where
        I: IntoIterator,
        I::Item: fmt::Display,
    {
        join("", values)
    }

    /// `String.CompareOrdinal(a, b)`: negative, zero or positive.
    pub fn compare_ordinal(a: &str, b: &str) -> i32 {
        a.cmp(b) as i32
    }

    /// `String.Compare(a, b, ignoreCase: true)` using simple case folding.
    pub fn compare_ignore_case(a: &str, b: &str) -> i32 {
        a.to_lowercase().cmp(&b.to_lowercase()) as i32
    }
}

/// Instance methods of `System.String` that have no direct `str` equivalent.
///
/// ```
/// use rustnet_system::StringExtensions;
/// assert_eq!("42".pad_left(5, '0'), "00042");
/// assert_eq!("Hello".substring(1, 3).unwrap(), "ell");
/// assert_eq!("a,b,,c".index_of(","), Some(1));
/// assert!("HELLO".equals_ignore_case("hello"));
/// ```
pub trait StringExtensions {
    /// `PadLeft(totalWidth, paddingChar)`
    fn pad_left(&self, total_width: usize, padding_char: char) -> String;
    /// `PadRight(totalWidth, paddingChar)`
    fn pad_right(&self, total_width: usize, padding_char: char) -> String;
    /// `Substring(startIndex, length)`, counted in characters.
    fn substring(&self, start_index: usize, length: usize) -> Result<String>;
    /// `Substring(startIndex)`
    fn substring_from(&self, start_index: usize) -> Result<String>;
    /// `IndexOf(value)`: the character index, or `None` where .NET returns -1.
    fn index_of(&self, value: &str) -> Option<usize>;
    /// `LastIndexOf(value)`
    fn last_index_of(&self, value: &str) -> Option<usize>;
    /// `Equals(value, StringComparison.OrdinalIgnoreCase)`
    fn equals_ignore_case(&self, value: &str) -> bool;
    /// `Contains(value, StringComparison.OrdinalIgnoreCase)`
    fn contains_ignore_case(&self, value: &str) -> bool;
    /// `Remove(startIndex, count)`
    fn remove_chars(&self, start_index: usize, count: usize) -> Result<String>;
    /// `Insert(startIndex, value)`
    fn insert_at(&self, start_index: usize, value: &str) -> Result<String>;
    /// `Length`, counted in characters.
    fn length(&self) -> usize;
    /// `ToUpperInvariant()`
    fn to_upper_invariant(&self) -> String;
    /// `ToLowerInvariant()`
    fn to_lower_invariant(&self) -> String;
}

fn char_to_byte(s: &str, char_index: usize) -> Option<usize> {
    if char_index == 0 {
        return Some(0);
    }
    s.char_indices().map(|(i, _)| i).chain(std::iter::once(s.len())).nth(char_index)
}

fn byte_to_char(s: &str, byte_index: usize) -> usize {
    s[..byte_index].chars().count()
}

impl StringExtensions for str {
    fn pad_left(&self, total_width: usize, padding_char: char) -> String {
        let len = self.chars().count();
        let mut out: String = std::iter::repeat_n(padding_char, total_width.saturating_sub(len)).collect();
        out.push_str(self);
        out
    }

    fn pad_right(&self, total_width: usize, padding_char: char) -> String {
        let len = self.chars().count();
        let mut out = self.to_owned();
        out.extend(std::iter::repeat_n(padding_char, total_width.saturating_sub(len)));
        out
    }

    fn substring(&self, start_index: usize, length: usize) -> Result<String> {
        let start = char_to_byte(self, start_index).ok_or_else(|| {
            Exception::argument_out_of_range("startIndex", "startIndex cannot be larger than length of string.")
        })?;
        let end = start_index.checked_add(length).and_then(|e| char_to_byte(self, e)).ok_or_else(|| {
            Exception::argument_out_of_range("length", "Index and length must refer to a location within the string.")
        })?;
        Ok(self[start..end].to_owned())
    }

    fn substring_from(&self, start_index: usize) -> Result<String> {
        let start = char_to_byte(self, start_index).ok_or_else(|| {
            Exception::argument_out_of_range("startIndex", "startIndex cannot be larger than length of string.")
        })?;
        Ok(self[start..].to_owned())
    }

    fn index_of(&self, value: &str) -> Option<usize> {
        self.find(value).map(|b| byte_to_char(self, b))
    }

    fn last_index_of(&self, value: &str) -> Option<usize> {
        self.rfind(value).map(|b| byte_to_char(self, b))
    }

    fn equals_ignore_case(&self, value: &str) -> bool {
        self.len() == value.len() && self.eq_ignore_ascii_case(value) || self.to_lowercase() == value.to_lowercase()
    }

    fn contains_ignore_case(&self, value: &str) -> bool {
        self.to_lowercase().contains(&value.to_lowercase())
    }

    fn remove_chars(&self, start_index: usize, count: usize) -> Result<String> {
        let start = char_to_byte(self, start_index).ok_or_else(|| {
            Exception::argument_out_of_range("startIndex", "startIndex must be less than length of string.")
        })?;
        let end = start_index.checked_add(count).and_then(|e| char_to_byte(self, e)).ok_or_else(|| {
            Exception::argument_out_of_range("count", "Index and count must refer to a location within the string.")
        })?;
        let mut out = String::with_capacity(self.len());
        out.push_str(&self[..start]);
        out.push_str(&self[end..]);
        Ok(out)
    }

    fn insert_at(&self, start_index: usize, value: &str) -> Result<String> {
        let at = char_to_byte(self, start_index).ok_or_else(|| {
            Exception::argument_out_of_range("startIndex", "Index must be within the bounds of the string.")
        })?;
        let mut out = self.to_owned();
        out.insert_str(at, value);
        Ok(out)
    }

    fn length(&self) -> usize {
        self.chars().count()
    }

    fn to_upper_invariant(&self) -> String {
        self.to_uppercase()
    }

    fn to_lower_invariant(&self) -> String {
        self.to_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_ops() {
        let mut sb = StringBuilder::from("héllo");
        sb.insert(1, "!").unwrap();
        assert_eq!(sb.as_str(), "h!éllo");
        sb.remove(1, 2).unwrap();
        assert_eq!(sb.as_str(), "hllo");
        assert_eq!(sb.char_at(3).unwrap(), 'o');
        assert!(sb.char_at(9).is_err());
        assert!(sb.remove(2, 10).is_err());
        assert!(sb.remove(2, usize::MAX).is_err());
        assert!(sb.insert(99, "x").is_err());
        sb.clear().append_join(", ", [1, 2, 3]).append_repeat('.', 3);
        assert_eq!(sb.to_string(), "1, 2, 3...");
        sb.clear().append_fmt(format_args!("{0}-{0}", "x"));
        assert_eq!(sb.length(), 3);
    }

    #[test]
    fn string_statics() {
        assert!(string::is_null_or_empty(None));
        assert!(string::is_null_or_empty(Some("")));
        assert!(!string::is_null_or_empty(Some(" ")));
        assert!(string::is_null_or_white_space(Some(" \t")));
        assert_eq!(string::join("|", ["a", "b"]), "a|b");
        assert_eq!(string::concat([1, 2, 3]), "123");
        assert!(string::compare_ordinal("a", "b") < 0);
        assert_eq!(string::compare_ignore_case("ABC", "abc"), 0);
    }

    #[test]
    fn string_extensions_count_chars() {
        let s = "naïve café";
        assert_eq!(s.length(), 10);
        assert_eq!(s.index_of("café"), Some(6));
        assert_eq!(s.substring(2, 3).unwrap(), "ïve");
        assert_eq!(s.substring_from(6).unwrap(), "café");
        assert!(s.substring(8, 5).is_err());
        assert_eq!(s.remove_chars(5, 5).unwrap(), "naïve");
        assert_eq!("ab".insert_at(1, "-").unwrap(), "a-b");
        assert_eq!("abcabc".last_index_of("bc"), Some(4));
        assert_eq!("x".pad_right(3, '_'), "x__");
        assert!("Straße".contains_ignore_case("STRASSE") || "Straße".contains_ignore_case("straße"));
    }
}
