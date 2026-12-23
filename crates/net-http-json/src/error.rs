//! `JsonException`.

use rustnet_system::{Exception, ExceptionKind};
use serde::de::DeserializeOwned;
use serde_json::error::Category;
use serde_path_to_error::{Path, Segment};

const PATH: &str = "Path";
const LINE: &str = "LineNumber";
const BYTE: &str = "BytePositionInLine";

/// The properties of a `JsonException`, on any [`Exception`]: where in the
/// JSON text reading it failed. All are `None` on other exceptions.
///
/// ```
/// use rustnet_net_http::{HttpContent, StringContent};
/// use rustnet_net_http_json::{HttpContentJsonExtensions, JsonExceptionExt};
/// use rustnet_system::ExceptionKind;
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let mut content: HttpContent = StringContent::new("[1, 2, \"x\"]").into();
/// let ex = content.read_from_json_async::<Vec<i32>>().await.unwrap_err();
/// assert_eq!(ex.kind(), &ExceptionKind::JsonException);
/// assert_eq!(ex.path(), Some("$[2]"));
/// assert_eq!((ex.line_number(), ex.byte_position_in_line()), (Some(0), Some(10)));
/// # });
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

/// A place in JSON text, from 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Position {
    pub(crate) line: u64,
    pub(crate) byte: u64,
}

pub(crate) fn json_exception(message: &str, path: &str, at: Position) -> Exception {
    let Position { line, byte } = at;
    Exception::of_kind(
        ExceptionKind::JsonException,
        format!("{message} Path: {path} | LineNumber: {line} | BytePositionInLine: {byte}."),
    )
    .with_data(PATH, path)
    .with_data(LINE, line.to_string())
    .with_data(BYTE, byte.to_string())
}

/// Reads `json`, which starts at `start` in the whole text and is the value
/// at `root` (`$`, or `$[3]`).
pub(crate) fn from_slice<T: DeserializeOwned>(
    json: &[u8],
    root: impl FnOnce() -> String,
    start: Position,
) -> Result<T, Exception> {
    serde_json::from_slice(json).map_err(|e| describe::<T>(json, root(), start, e))
}

#[cold]
fn describe<T: DeserializeOwned>(
    json: &[u8],
    mut path: String,
    start: Position,
    error: serde_json::Error,
) -> Exception {
    // Tracking the path has a cost, so it is only done now, by reading the
    // text once more. It doesn't matter if that fails in another way.
    let mut deserializer = serde_json::Deserializer::from_slice(json);
    if let Err(e) = serde_path_to_error::deserialize::<_, T>(&mut deserializer) {
        push_path(&mut path, e.path());
    }
    let line = (error.line() as u64).saturating_sub(1);
    // serde_json counts the byte it stopped at. For a value of the wrong type
    // that is the last one of the value, for invalid text the wrong one.
    let byte = match error.classify() {
        Category::Syntax => (error.column() as u64).saturating_sub(1),
        _ => error.column() as u64,
    };
    let at = Position { line: start.line + line, byte: if line == 0 { start.byte + byte } else { byte } };
    // The position is given in .NET's form instead.
    let text = error.to_string();
    let text = text.rfind(" at line ").map_or(text.as_str(), |i| &text[..i]);
    json_exception(&format!("{text}."), &path, at)
}

fn push_path(out: &mut String, path: &Path) {
    for segment in path {
        match segment {
            Segment::Seq { index } => out.push_str(&format!("[{index}]")),
            Segment::Map { key } if key.contains(|c: char| !c.is_alphanumeric() && c != '_') => {
                out.push_str(&format!("['{key}']"));
            }
            Segment::Map { key } => {
                out.push('.');
                out.push_str(key);
            }
            // The variant is part of the value, not of the path.
            Segment::Enum { .. } | Segment::Unknown => {}
        }
    }
}
