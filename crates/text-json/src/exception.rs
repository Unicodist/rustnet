//! The properties of `JsonException`.

use rustnet_system::{Exception, ExceptionKind};

const PATH: &str = "Path";
const LINE: &str = "LineNumber";
const BYTE: &str = "BytePositionInLine";

/// The properties of a `JsonException`, on any [`Exception`]: where in the
/// JSON text reading it failed. All are `None` on other exceptions, and the
/// path is `None` for a [`Utf8JsonReader`](crate::Utf8JsonReader) or
/// [`JsonDocument`](crate::JsonDocument).
///
/// ```
/// use rustnet_system::ExceptionKind;
/// use rustnet_text_json::{JsonExceptionExt, JsonSerializer};
///
/// let ex = JsonSerializer::deserialize::<Vec<i32>>("[1, 2, \"x\"]").unwrap_err();
/// assert_eq!(ex.kind(), &ExceptionKind::JsonException);
/// assert_eq!(ex.path(), Some("$[2]"));
/// assert_eq!((ex.line_number(), ex.byte_position_in_line()), (Some(0), Some(10)));
/// ```
pub trait JsonExceptionExt {
    /// `Path`: the value that failed, such as `$.items[3].name`.
    fn path(&self) -> Option<&str>;

    /// `LineNumber`, from 0.
    fn line_number(&self) -> Option<u64>;

    /// `BytePositionInLine`, from 0: how much of the line had been read.
    fn byte_position_in_line(&self) -> Option<u64>;
}

fn data<'a>(ex: &'a Exception, key: &str) -> Option<&'a str> {
    if ex.kind() != &ExceptionKind::JsonException {
        return None;
    }
    ex.data().iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

impl JsonExceptionExt for Exception {
    fn path(&self) -> Option<&str> {
        data(self, PATH)
    }

    fn line_number(&self) -> Option<u64> {
        data(self, LINE)?.parse().ok()
    }

    fn byte_position_in_line(&self) -> Option<u64> {
        data(self, BYTE)?.parse().ok()
    }
}

pub(crate) fn json_exception(message: &str, path: &str, line: usize, byte: usize) -> Exception {
    Exception::of_kind(
        ExceptionKind::JsonException,
        format!("{message} Path: {path} | LineNumber: {line} | BytePositionInLine: {byte}."),
    )
    .with_data(PATH, path)
    .with_data(LINE, line.to_string())
    .with_data(BYTE, byte.to_string())
}

/// The exception of a `Utf8JsonReader`, which knows no path.
pub(crate) fn reader_exception(message: &str, line: u64, byte: u64) -> Exception {
    Exception::of_kind(
        ExceptionKind::JsonException,
        format!("{message} LineNumber: {line} | BytePositionInLine: {byte}."),
    )
    .with_data(LINE, line.to_string())
    .with_data(BYTE, byte.to_string())
}
