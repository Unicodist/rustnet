//! Composite formatting: `String.Format`, `StringBuilder.AppendFormat`,
//! `System.Text.CompositeFormat` and `ICustomFormatter`.
//!
//! The parser is a port of `ValueStringBuilder.AppendFormatHelper` and
//! `CompositeFormat.TryParseLiterals` from .NET 11 (MIT, see
//! `THIRD-PARTY-NOTICES.md`), so the accepted syntax, the error offsets and
//! the messages match .NET.

use std::fmt::{self, Write as _};

use crate::globalization::IFormatProvider;
use crate::{Exception, IFormattable, Result};

/// One argument of a composite format: a value that is formatted with the
/// item's format string ([`IFormattable`]), a value that is only displayed
/// ([`fmt::Display`], the item format is ignored as for a .NET object that
/// is not `IFormattable`), or `null`.
///
/// The [`string_format!`](crate::string_format) family of macros builds
/// these for you, preferring [`IFormattable`] when a type implements both.
#[derive(Clone, Copy)]
pub enum FormatArg<'a> {
    /// A `null` argument: formats as an empty string.
    Null,
    /// A value formatted with [`IFormattable::format_to`].
    Formattable(&'a dyn IFormattable),
    /// A value written with [`fmt::Display`].
    Display(&'a dyn fmt::Display),
}

impl<'a> FormatArg<'a> {
    /// An argument that honours the item format (`{0:N2}`).
    pub fn formattable<T: IFormattable>(value: &'a T) -> Self {
        FormatArg::Formattable(value)
    }

    /// An argument written with `Display` (the item format is ignored).
    pub fn display<T: fmt::Display>(value: &'a T) -> Self {
        FormatArg::Display(value)
    }

    /// `None` becomes [`FormatArg::Null`].
    pub fn from_option<T: IFormattable>(value: Option<&'a T>) -> Self {
        value.map_or(FormatArg::Null, |v| FormatArg::Formattable(v))
    }

    /// Appends the value with no item format, as `arg.ToString()` would.
    fn write_plain(&self, out: &mut String) -> Result<()> {
        match self {
            FormatArg::Null => Ok(()),
            FormatArg::Formattable(v) => v.format_to(out, "", None),
            FormatArg::Display(v) => {
                let _ = write!(out, "{v}");
                Ok(())
            }
        }
    }
}

impl fmt::Display for FormatArg<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = String::new();
        self.write_plain(&mut s).map_err(|_| fmt::Error)?;
        f.write_str(&s)
    }
}

impl fmt::Debug for FormatArg<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatArg::Null => f.write_str("Null"),
            _ => write!(f, "{:?}", self.to_string()),
        }
    }
}

/// `System.ICustomFormatter`: formats every item of a composite format
/// before the argument's own formatting is tried. Supply one from
/// [`IFormatProvider::get_custom_formatter`].
///
/// ```
/// use rustnet_system::globalization::IFormatProvider;
/// use rustnet_system::{FormatArg, ICustomFormatter, string_format_with_provider};
///
/// /// Formats `{0:shout}` items in upper case.
/// struct Shout;
/// impl ICustomFormatter for Shout {
///     fn format(&self, format: Option<&str>, arg: &FormatArg<'_>, _: Option<&dyn IFormatProvider>) -> Option<String> {
///         (format == Some("shout")).then(|| arg.to_string().to_uppercase())
///     }
/// }
/// impl IFormatProvider for Shout {
///     fn get_custom_formatter(&self) -> Option<&dyn ICustomFormatter> {
///         Some(self)
///     }
/// }
///
/// assert_eq!(string_format_with_provider!(&Shout, "{0:shout}, {1}!", "hello", 42)?, "HELLO, 42!");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub trait ICustomFormatter {
    /// `Format(format, arg, formatProvider)`: the text for `arg`, or `None`
    /// to let the argument format itself. `format` is `None` when the item
    /// has no format string.
    fn format(
        &self,
        format: Option<&str>,
        arg: &FormatArg<'_>,
        provider: Option<&dyn IFormatProvider>,
    ) -> Option<String>;
}

/// `FormatException` for an invalid composite format string.
fn invalid(format: &str, pos: usize, reason: &str) -> Exception {
    // .NET reports offsets in UTF-16 code units.
    let offset: usize = format.get(..pos.min(format.len())).map_or(pos, |p| p.encode_utf16().count());
    Exception::format(format!(
        "Input string was not in a correct format. Failure to parse near offset {offset}. {reason}"
    ))
}

const UNEXPECTED_CLOSING_BRACE: &str = "Unexpected closing brace without a corresponding opening brace.";
const EXPECTED_ASCII_DIGIT: &str = "Expected an ASCII digit.";
const UNCLOSED_FORMAT_ITEM: &str = "Format item ends prematurely.";

/// `ThrowFormatIndexOutOfRange`.
fn index_out_of_range() -> Exception {
    Exception::format(
        "Index (zero based) must be greater than or equal to zero and less than the size of the argument list.",
    )
}

/// A piece of a parsed composite format.
enum Piece<'f> {
    Literal(&'f str),
    /// `{index,alignment:format}`; a negative alignment left-justifies.
    Item {
        index: usize,
        alignment: i32,
        format: &'f str,
    },
}

/// The format-string parser of `AppendFormatHelper`, feeding each literal
/// run and format item to `sink` as it is found.
fn parse<'f>(format: &'f str, mut sink: impl FnMut(Piece<'f>) -> Result<()>) -> Result<()> {
    const INDEX_LIMIT: usize = 1_000_000;
    const WIDTH_LIMIT: i32 = 1_000_000;
    let bytes = format.as_bytes();
    // `MoveNext`: the byte after `pos`, or the "ends prematurely" error.
    let move_next = |pos: &mut usize| -> Result<u8> {
        *pos += 1;
        bytes.get(*pos).copied().ok_or_else(|| invalid(format, *pos, UNCLOSED_FORMAT_ITEM))
    };
    let mut pos = 0;
    loop {
        // Literal text up to the next format item.
        let mut ch;
        loop {
            if pos >= bytes.len() {
                return Ok(());
            }
            let Some(offset) = bytes[pos..].iter().position(|&b| b == b'{' || b == b'}') else {
                return sink(Piece::Literal(&format[pos..]));
            };
            let brace_pos = pos + offset;
            // The text before the brace is emitted first, so an error below
            // leaves it appended, as in .NET.
            if offset > 0 {
                sink(Piece::Literal(&format[pos..brace_pos]))?;
            }
            let brace = bytes[brace_pos];
            pos = brace_pos;
            ch = move_next(&mut pos)?;
            if brace == ch {
                // `{{` or `}}`: one literal brace.
                sink(Piece::Literal(&format[brace_pos..=brace_pos]))?;
                pos += 1;
                continue;
            }
            if brace != b'{' {
                return Err(invalid(format, pos, UNEXPECTED_CLOSING_BRACE));
            }
            break;
        }

        // `{index[,alignment][:format]}`
        let mut width: i32 = 0;
        let mut left_justify = false;
        let mut item_format = "";
        let mut index = usize::from(ch.wrapping_sub(b'0'));
        if index >= 10 {
            return Err(invalid(format, pos, EXPECTED_ASCII_DIGIT));
        }
        ch = move_next(&mut pos)?;
        if ch != b'}' {
            while ch.is_ascii_digit() && index < INDEX_LIMIT {
                index = index * 10 + usize::from(ch - b'0');
                ch = move_next(&mut pos)?;
            }
            while ch == b' ' {
                ch = move_next(&mut pos)?;
            }
            if ch == b',' {
                loop {
                    ch = move_next(&mut pos)?;
                    if ch != b' ' {
                        break;
                    }
                }
                if ch == b'-' {
                    left_justify = true;
                    ch = move_next(&mut pos)?;
                }
                width = i32::from(ch.wrapping_sub(b'0'));
                if width >= 10 {
                    return Err(invalid(format, pos, EXPECTED_ASCII_DIGIT));
                }
                ch = move_next(&mut pos)?;
                while ch.is_ascii_digit() && width < WIDTH_LIMIT {
                    width = width * 10 + i32::from(ch - b'0');
                    ch = move_next(&mut pos)?;
                }
                while ch == b' ' {
                    ch = move_next(&mut pos)?;
                }
            }
            if ch != b'}' {
                if ch != b':' {
                    return Err(invalid(format, pos, UNCLOSED_FORMAT_ITEM));
                }
                let start = pos + 1;
                loop {
                    ch = move_next(&mut pos)?;
                    if ch == b'}' {
                        break;
                    }
                    if ch == b'{' {
                        return Err(invalid(format, pos, UNCLOSED_FORMAT_ITEM));
                    }
                }
                item_format = &format[start..pos];
            }
        }
        pos += 1;
        sink(Piece::Item { index, alignment: if left_justify { -width } else { width }, format: item_format })?;
    }
}

/// Formats one item into `out`: the custom formatter first, then the
/// argument's own formatting, then padding to `alignment` (counted in UTF-16
/// code units, as in .NET).
fn render_item(
    out: &mut String,
    arg: &FormatArg<'_>,
    alignment: i32,
    item_format: &str,
    provider: Option<&dyn IFormatProvider>,
) -> Result<()> {
    let start = out.len();
    let custom = provider
        .and_then(|p| p.get_custom_formatter())
        .and_then(|cf| cf.format((!item_format.is_empty()).then_some(item_format), arg, provider));
    match custom {
        Some(s) => out.push_str(&s),
        None => match arg {
            FormatArg::Null => {}
            FormatArg::Formattable(v) => v.format_to(out, item_format, provider)?,
            FormatArg::Display(v) => {
                let _ = write!(out, "{v}");
            }
        },
    }
    if alignment != 0 {
        let width = alignment.unsigned_abs() as usize;
        let written = &out[start..];
        let len = if written.is_ascii() { written.len() } else { written.encode_utf16().count() };
        if width > len {
            let pad = width - len;
            if alignment < 0 {
                out.extend(std::iter::repeat_n(' ', pad));
            } else {
                out.insert_str(start, &" ".repeat(pad));
            }
        }
    }
    Ok(())
}

/// `AppendFormatHelper`: appends the formatted text to `out`.
pub(crate) fn append_format(
    out: &mut String,
    provider: Option<&dyn IFormatProvider>,
    format: &str,
    args: &[FormatArg<'_>],
) -> Result<()> {
    parse(format, |piece| match piece {
        Piece::Literal(s) => {
            out.push_str(s);
            Ok(())
        }
        Piece::Item { index, alignment, format } => {
            let arg = args.get(index).ok_or_else(index_out_of_range)?;
            render_item(out, arg, alignment, format, provider)
        }
    })
}

/// `String.Format(provider, format, args)`.
pub(crate) fn format(provider: Option<&dyn IFormatProvider>, format: &str, args: &[FormatArg<'_>]) -> Result<String> {
    let mut out = String::with_capacity(format.len() + args.len() * 8);
    append_format(&mut out, provider, format, args)?;
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Literal(Box<str>),
    Item { index: usize, alignment: i32, format: Box<str> },
}

/// `System.Text.CompositeFormat`: a composite format string parsed once and
/// reused, so repeated formatting skips the parse.
///
/// ```
/// use rustnet_system::{CompositeFormat, FormatArg, string};
///
/// let row = CompositeFormat::parse("{0,-8}|{1,8:N2}")?;
/// assert_eq!(row.minimum_argument_count(), 2);
/// let line = string::format_composite(None, &row, &[FormatArg::display(&"total"), FormatArg::formattable(&1234.5)])?;
/// assert_eq!(line, "total   |1,234.50");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositeFormat {
    format: String,
    segments: Vec<Segment>,
    literal_length: usize,
    args_required: usize,
}

impl CompositeFormat {
    /// `CompositeFormat.Parse(format)`: fails with `FormatException` for
    /// an invalid format string.
    pub fn parse(format: &str) -> Result<CompositeFormat> {
        let mut segments: Vec<Segment> = Vec::new();
        let mut literal = String::new();
        parse(format, |piece| {
            match piece {
                Piece::Literal(s) => literal.push_str(s),
                Piece::Item { index, alignment, format } => {
                    if !literal.is_empty() {
                        segments.push(Segment::Literal(std::mem::take(&mut literal).into_boxed_str()));
                    }
                    segments.push(Segment::Item { index, alignment, format: format.into() });
                }
            }
            Ok(())
        })?;
        if !literal.is_empty() {
            segments.push(Segment::Literal(literal.into_boxed_str()));
        }
        let mut literal_length = 0;
        let mut args_required = 0;
        for segment in &segments {
            match segment {
                Segment::Literal(s) => literal_length += s.len(),
                Segment::Item { index, .. } => args_required = args_required.max(index + 1),
            }
        }
        Ok(CompositeFormat { format: format.to_owned(), segments, literal_length, args_required })
    }

    /// `Format`: the original format string.
    pub fn format(&self) -> &str {
        &self.format
    }

    /// `MinimumArgumentCount`: one more than the largest index used.
    pub fn minimum_argument_count(&self) -> usize {
        self.args_required
    }

    /// Appends the formatted text to `out`. Fails with `FormatException`
    /// before writing anything if `args` is shorter than
    /// [`minimum_argument_count`](CompositeFormat::minimum_argument_count).
    pub(crate) fn append_to(
        &self,
        out: &mut String,
        provider: Option<&dyn IFormatProvider>,
        args: &[FormatArg<'_>],
    ) -> Result<()> {
        if args.len() < self.args_required {
            return Err(index_out_of_range());
        }
        out.reserve(self.literal_length + args.len() * 8);
        for segment in &self.segments {
            match segment {
                Segment::Literal(s) => out.push_str(s),
                Segment::Item { index, alignment, format } => {
                    render_item(out, &args[*index], *alignment, format, provider)?
                }
            }
        }
        Ok(())
    }
}

impl fmt::Display for CompositeFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format)
    }
}

impl std::str::FromStr for CompositeFormat {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        CompositeFormat::parse(s)
    }
}

/// Support for the formatting macros. Not public API.
#[doc(hidden)]
pub mod __private {
    use super::FormatArg;
    use crate::IFormattable;
    use crate::globalization::IFormatProvider;
    use std::fmt;

    /// What the provider argument of the macros accepts.
    pub trait IntoProvider<'a> {
        fn into_provider(self) -> Option<&'a dyn IFormatProvider>;
    }

    impl<'a> IntoProvider<'a> for Option<&'a dyn IFormatProvider> {
        #[inline]
        fn into_provider(self) -> Option<&'a dyn IFormatProvider> {
            self
        }
    }

    impl<'a> IntoProvider<'a> for &'a dyn IFormatProvider {
        #[inline]
        fn into_provider(self) -> Option<&'a dyn IFormatProvider> {
            Some(self)
        }
    }

    impl<'a, P: IFormatProvider> IntoProvider<'a> for &'a P {
        #[inline]
        fn into_provider(self) -> Option<&'a dyn IFormatProvider> {
            Some(self)
        }
    }

    #[inline]
    pub fn provider<'a>(provider: impl IntoProvider<'a>) -> Option<&'a dyn IFormatProvider> {
        provider.into_provider()
    }

    /// Autoref-specialisation probe: `(&&Probe(&x)).__format_arg()` picks
    /// [`ViaFormattable`] when `x: IFormattable`, else [`ViaDisplay`].
    pub struct Probe<'a, T>(pub &'a T);

    pub trait ViaFormattable<'a> {
        fn __format_arg(&self) -> FormatArg<'a>;
    }

    impl<'a, T: IFormattable> ViaFormattable<'a> for &Probe<'a, T> {
        #[inline]
        fn __format_arg(&self) -> FormatArg<'a> {
            FormatArg::Formattable(self.0)
        }
    }

    pub trait ViaDisplay<'a> {
        fn __format_arg(&self) -> FormatArg<'a>;
    }

    impl<'a, T: fmt::Display> ViaDisplay<'a> for Probe<'a, T> {
        #[inline]
        fn __format_arg(&self) -> FormatArg<'a> {
            FormatArg::Display(self.0)
        }
    }
}

/// `String.Format(format, args...)`: composite formatting with .NET syntax,
/// returning `Result<String>`.
///
/// Each argument may be any [`IFormattable`] value (numbers, dates, `Guid`,
/// `Version`, ...), formatted with the item's format string, or any
/// [`Display`](std::fmt::Display) value, written as is. Items are
/// `{index[,alignment][:format]}`; `{{` and `}}` are literal braces.
///
/// ```
/// use rustnet_system::{DateTime, string_format};
///
/// let date = DateTime::new(2026, 3, 7)?;
/// let s = string_format!("{0} paid {1:C2} on {2:yyyy-MM-dd} ({1:E1})", "Ada", 1234.5, date)?;
/// assert_eq!(s, "Ada paid ¤1,234.50 on 2026-03-07 (1.2E+003)");
/// assert_eq!(string_format!("[{0,5}] [{0,-5}] {{0}}", 42)?, "[   42] [42   ] {0}");
/// assert!(string_format!("{1}", "only one").is_err());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[macro_export]
macro_rules! string_format {
    ($format:expr $(, $arg:expr)* $(,)?) => {
        $crate::string_format_with_provider!(::core::option::Option::None, $format $(, $arg)*)
    };
}

/// `String.Format(provider, format, args...)`: [`string_format!`] with an
/// [`IFormatProvider`](crate::globalization::IFormatProvider) (an
/// `Option<&dyn IFormatProvider>` or a `&P`).
///
/// ```
/// use rustnet_system::globalization::NumberFormatInfo;
/// use rustnet_system::string_format_with_provider;
///
/// let mut nfi = NumberFormatInfo::new();
/// nfi.set_number_decimal_separator(",")?;
/// nfi.set_number_group_separator(".");
/// assert_eq!(string_format_with_provider!(&nfi, "{0:N2}", 1234.5)?, "1.234,50");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[macro_export]
macro_rules! string_format_with_provider {
    ($provider:expr, $format:expr $(, $arg:expr)* $(,)?) => {{
        #[allow(unused_imports)]
        use $crate::__private_composite::{ViaDisplay as _, ViaFormattable as _};
        $crate::string::format_with_provider(
            $crate::__private_composite::provider($provider),
            $format,
            &[$((&&$crate::__private_composite::Probe(&$arg)).__format_arg()),*],
        )
    }};
}

/// `StringBuilder.AppendFormat(format, args...)`: appends composite-formatted
/// text to a [`StringBuilder`](crate::StringBuilder), returning
/// `Result<&mut StringBuilder>`.
///
/// ```
/// use rustnet_system::{StringBuilder, append_format};
///
/// let mut sb = StringBuilder::new();
/// append_format!(sb, "{0:X4}-", 255)?;
/// append_format!(sb, "{0:P0}", 0.25)?;
/// assert_eq!(sb.to_string(), "00FF-25 %");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[macro_export]
macro_rules! append_format {
    ($builder:expr, $format:expr $(, $arg:expr)* $(,)?) => {{
        #[allow(unused_imports)]
        use $crate::__private_composite::{ViaDisplay as _, ViaFormattable as _};
        ($builder).append_format(
            $format,
            &[$((&&$crate::__private_composite::Probe(&$arg)).__format_arg()),*],
        )
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::globalization::NumberFormatInfo;
    use crate::{ExceptionKind, Guid, StringBuilder, TimeSpan, Version};

    fn err(format: &str) -> String {
        let e = crate::string::format(format, &[FormatArg::formattable(&1)]).unwrap_err();
        assert_eq!(e.kind(), &ExceptionKind::FormatException);
        e.message()
    }

    fn invalid_at(offset: usize, reason: &str) -> String {
        format!("Input string was not in a correct format. Failure to parse near offset {offset}. {reason}")
    }

    #[test]
    fn literals_and_escapes() {
        assert_eq!(string_format!("").unwrap(), "");
        assert_eq!(string_format!("plain text").unwrap(), "plain text");
        assert_eq!(string_format!("{{0}}").unwrap(), "{0}");
        assert_eq!(string_format!("a{{").unwrap(), "a{");
        assert_eq!(string_format!("}}b").unwrap(), "}b");
        assert_eq!(string_format!("{{{0}}}", 7).unwrap(), "{7}");
        assert_eq!(string_format!("héllo {0} wörld", "ü").unwrap(), "héllo ü wörld");
    }

    #[test]
    fn items_alignment_and_format() {
        assert_eq!(string_format!("{0}", 5).unwrap(), "5");
        assert_eq!(string_format!("[{0,5}]", 42).unwrap(), "[   42]");
        assert_eq!(string_format!("[{0,-5}]", 42).unwrap(), "[42   ]");
        assert_eq!(string_format!("[{0 , -6 :N1}]", 1234.56).unwrap(), "[1,234.6]");
        assert_eq!(string_format!("[{0,10:N1}]", 1234.56).unwrap(), "[   1,234.6]");
        assert_eq!(string_format!("[{0,2}]", "long").unwrap(), "[long]");
        assert_eq!(string_format!("{0:D5}|{0:X}|{0:x8}", 255).unwrap(), "00255|FF|000000ff");
        assert_eq!(string_format!("{1}{0}{1}", "a", "b").unwrap(), "bab");
        // The item format of a Display-only value is ignored, as for a
        // .NET object that is not IFormattable.
        assert_eq!(string_format!("{0:N2}", "text").unwrap(), "text");
        // `bool` formats like .NET's `Boolean.ToString()`.
        assert_eq!(string_format!("{0} {1:V}", true, false).unwrap(), "True False");
        // References format like their target.
        let x = 1234.5;
        let rx = &x;
        assert_eq!(string_format!("{0:N2}|{1:N2}|{2,9:N1}", &x, rx, &&x).unwrap(), "1,234.50|1,234.50|  1,234.5");
        // Width counts UTF-16 code units.
        assert_eq!(string_format!("[{0,3}]", "é").unwrap(), "[  é]");
        assert_eq!(string_format!("[{0,3}]", "😀").unwrap(), "[ 😀]");
        assert_eq!(string_format!("[{0,-3}]", "😀").unwrap(), "[😀 ]");
    }

    #[test]
    fn rustnet_types_format_themselves() {
        let v = Version::parse("1.2.3.4").unwrap();
        assert_eq!(string_format!("{0} / {1}", v, TimeSpan::from_ticks(0)).unwrap(), "1.2.3.4 / 00:00:00");
        assert_eq!(string_format!("{0:B}", Guid::EMPTY).unwrap(), "{00000000-0000-0000-0000-000000000000}");
    }

    #[test]
    fn null_arguments() {
        let none: Option<&i32> = None;
        let args = [FormatArg::from_option(none), FormatArg::from_option(Some(&3))];
        assert_eq!(crate::string::format("[{0,3}][{1}]", &args).unwrap(), "[   ][3]");
        assert_eq!(FormatArg::Null.to_string(), "");
        assert_eq!(format!("{:?}", FormatArg::formattable(&1.5)), "\"1.5\"");
    }

    #[test]
    fn invalid_formats_match_dotnet_messages() {
        assert_eq!(err("{"), invalid_at(1, UNCLOSED_FORMAT_ITEM));
        assert_eq!(err("}"), invalid_at(1, UNCLOSED_FORMAT_ITEM));
        assert_eq!(err("}a"), invalid_at(1, UNEXPECTED_CLOSING_BRACE));
        assert_eq!(err("{a}"), invalid_at(1, EXPECTED_ASCII_DIGIT));
        assert_eq!(err("{-1}"), invalid_at(1, EXPECTED_ASCII_DIGIT));
        assert_eq!(err("{0,a}"), invalid_at(3, EXPECTED_ASCII_DIGIT));
        assert_eq!(err("{0,-}"), invalid_at(4, EXPECTED_ASCII_DIGIT));
        assert_eq!(err("{0 1}"), invalid_at(3, UNCLOSED_FORMAT_ITEM));
        assert_eq!(err("{0:x{}"), invalid_at(4, UNCLOSED_FORMAT_ITEM));
        assert_eq!(err("{0:x"), invalid_at(4, UNCLOSED_FORMAT_ITEM));
        assert_eq!(err("{0"), invalid_at(2, UNCLOSED_FORMAT_ITEM));
        // The index stops growing at one million, then the extra digit is unexpected.
        assert_eq!(err("{10000000}"), invalid_at(8, UNCLOSED_FORMAT_ITEM));
        // Offsets are in UTF-16 code units.
        assert_eq!(err("é}x"), invalid_at(2, UNEXPECTED_CLOSING_BRACE));
        assert_eq!(err("😀}x"), invalid_at(3, UNEXPECTED_CLOSING_BRACE));
        let missing =
            "Index (zero based) must be greater than or equal to zero and less than the size of the argument list.";
        assert_eq!(err("{1}"), missing);
        assert_eq!(err("{1000000}"), missing);
    }

    #[test]
    fn provider_and_custom_formatter() {
        let mut nfi = NumberFormatInfo::new();
        nfi.set_number_decimal_separator(",").unwrap();
        assert_eq!(string_format_with_provider!(&nfi, "{0:F1}", 2.26).unwrap(), "2,3");
        let dyn_provider: &dyn IFormatProvider = &nfi;
        assert_eq!(string_format_with_provider!(dyn_provider, "{0:F1}", 2.26).unwrap(), "2,3");
        assert_eq!(string_format_with_provider!(Some(dyn_provider), "{0:F1}", 2.26).unwrap(), "2,3");

        struct Brackets(NumberFormatInfo);
        impl ICustomFormatter for Brackets {
            fn format(
                &self,
                format: Option<&str>,
                arg: &FormatArg<'_>,
                provider: Option<&dyn IFormatProvider>,
            ) -> Option<String> {
                match format {
                    Some("br") => Some(format!("<{arg}>")),
                    // Formats that are not ours fall back to the argument,
                    // which still sees the provider.
                    _ => {
                        assert!(provider.is_some());
                        None
                    }
                }
            }
        }
        impl IFormatProvider for Brackets {
            fn get_number_format(&self) -> Option<&NumberFormatInfo> {
                Some(&self.0)
            }
            fn get_custom_formatter(&self) -> Option<&dyn ICustomFormatter> {
                Some(self)
            }
        }
        let provider = Brackets(nfi);
        assert_eq!(
            string_format_with_provider!(&provider, "{0:br}|{0,6:br}|{1:F1}|{2}", 7, 2.26, "x").unwrap(),
            "<7>|   <7>|2,3|x"
        );
    }

    #[test]
    fn composite_format_reuse() {
        let cf = CompositeFormat::parse("{{{0,-4}}} = {1:N1}{2}").unwrap();
        assert_eq!(cf.minimum_argument_count(), 3);
        assert_eq!(cf.format(), "{{{0,-4}}} = {1:N1}{2}");
        assert_eq!(cf.to_string(), cf.format());
        assert_eq!("{0}".parse::<CompositeFormat>().unwrap().minimum_argument_count(), 1);
        assert_eq!(CompositeFormat::parse("no items").unwrap().minimum_argument_count(), 0);
        let args = [FormatArg::display(&"ab"), FormatArg::formattable(&1234.5), FormatArg::Null];
        assert_eq!(crate::string::format_composite(None, &cf, &args).unwrap(), "{ab  } = 1,234.5");
        // Too few arguments fails before anything is written.
        let mut sb = StringBuilder::from("x");
        assert!(sb.append_format_composite(None, &cf, &args[..2]).is_err());
        assert_eq!(sb.to_string(), "x");
        sb.append_format_composite(None, &cf, &args).unwrap();
        assert_eq!(sb.to_string(), "x{ab  } = 1,234.5");
        assert_eq!(CompositeFormat::parse("{0").unwrap_err().message(), invalid_at(2, UNCLOSED_FORMAT_ITEM));
        // Same output as the one-shot path for a range of formats.
        for format in ["", "{0}", "a{0,3}b{1:N2}c", "{{}}{1,-3}", "é{0:X}😀"] {
            let args = [FormatArg::formattable(&255), FormatArg::formattable(&2.5)];
            let cf = CompositeFormat::parse(format).unwrap();
            assert_eq!(
                crate::string::format_composite(None, &cf, &args).unwrap(),
                crate::string::format(format, &args).unwrap(),
                "{format}"
            );
        }
    }

    #[test]
    fn string_builder_append_format() {
        let mut sb = StringBuilder::new();
        append_format!(sb, "{0}+{1}=", 1, 2).unwrap();
        append_format!(sb, "{0:D2}", 3).unwrap();
        assert_eq!(sb.to_string(), "1+2=03");
        // Text before the failing item stays appended, as in .NET.
        assert!(append_format!(sb, " ok {5}", 1).is_err());
        assert_eq!(sb.to_string(), "1+2=03 ok ");
        sb.append_format_with_provider(None, "!{0}", &[FormatArg::display(&'c')]).unwrap();
        assert_eq!(sb.to_string(), "1+2=03 ok !c");
        // Literal text before a malformed brace is appended too.
        let mut sb = StringBuilder::from("ab");
        assert!(sb.append_format("cd}x", &[]).is_err());
        assert_eq!(sb.to_string(), "abcd");
        assert!(sb.append_format("ef{", &[]).is_err());
        assert_eq!(sb.to_string(), "abcdef");
        // The macro works on a `&mut StringBuilder` parameter.
        fn helper(sb: &mut StringBuilder) -> crate::Result<()> {
            append_format!(sb, "[{0}]", 1)?;
            Ok(())
        }
        helper(&mut sb).unwrap();
        assert_eq!(sb.to_string(), "abcdef[1]");
    }

    #[test]
    fn macro_accepts_temporaries_and_references() {
        let name = String::from("n");
        let n = 3;
        assert_eq!(string_format!("{0}{1}{2}{3}", name, &name, n + 1, name.as_str()).unwrap(), "nn4n");
        assert_eq!(string_format!("{0}", format!("x{}", 1),).unwrap(), "x1");
    }
}
