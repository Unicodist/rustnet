//! The error serde passes on, and how it becomes an `Exception`.
//!
//! `rustnet-system` recognizes JSON by the name of [`Error`]
//! (`rustnet_text_json::error::Error`): moving it breaks the JSON form of
//! dates and other value types. The tests notice.

use crate::JsonSerializerOptions;
use crate::exception::json_exception;
use rustnet_system::{Exception, ExceptionKind};
use serde::{de, ser};
use std::borrow::Cow;
use std::fmt;

pub(crate) type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) const NON_FINITE_FLOAT: &str = ".NET number values such as positive and negative infinity cannot be written \
                                           as valid JSON. To make it work when using 'JsonSerializer', consider \
                                           specifying 'JsonNumberHandling::ALLOW_NAMED_FLOATING_POINT_LITERALS'.";

/// Boxed, so that results stay small.
#[derive(Debug)]
pub(crate) struct Error(Box<Inner>);

#[derive(Debug)]
struct Inner {
    code: Code,
    /// The type of the struct whose property is missing, unknown or double.
    type_name: Option<&'static str>,
    /// How far the text had been read, in bytes.
    position: Option<usize>,
    /// From the innermost value outwards.
    path: Vec<Segment>,
}

#[derive(Debug)]
pub(crate) enum Code {
    /// The text is not JSON, or a value is not what its type wants.
    Message(Cow<'static, str>),
    /// The value is not a `.0`.
    Conversion(Cow<'static, str>),
    MissingProperty(&'static str),
    UnknownProperty(String),
    DuplicateProperty(&'static str),
    DuplicateKey,
    /// Too deep while writing.
    WriteDepth,
    NotSupported(Cow<'static, str>),
    NonFiniteFloat,
    /// A `JsonElement` without a value.
    Undefined,
    /// The stream that is written to failed.
    Stream(Exception),
    /// The naming policy gives two fields the same name.
    NameCollision(&'static str),
}

#[derive(Debug)]
pub(crate) enum Segment {
    Index(usize),
    Property(String),
}

impl Error {
    #[cold]
    pub(crate) fn new(code: Code) -> Self {
        Self(Box::new(Inner { code, type_name: None, position: None, path: Vec::new() }))
    }

    #[cold]
    pub(crate) fn at(code: Code, position: usize) -> Self {
        Self::new(code).or_at(position)
    }

    /// Adds a position if there is none yet.
    #[cold]
    pub(crate) fn or_at(mut self, position: usize) -> Self {
        self.0.position.get_or_insert(position);
        self
    }

    /// Adds the type, for an error from a struct that has no name yet.
    #[cold]
    pub(crate) fn in_type(mut self, name: &'static str) -> Self {
        if self.0.path.is_empty() {
            self.0.type_name.get_or_insert(name);
        }
        self
    }

    /// Adds the property or element this error is in.
    #[cold]
    pub(crate) fn inside(mut self, segment: Segment) -> Self {
        // Without its type, the error must not pick up the one further out.
        self.0.type_name.get_or_insert("");
        self.0.path.push(segment);
        self
    }

    fn message(&self, options: Option<&JsonSerializerOptions>) -> String {
        let member = |name: &str| match options.and_then(|o| o.property_naming_policy.as_ref()) {
            Some(policy) => {
                let mut converted = String::new();
                policy.append_member_name(name, &mut converted);
                converted
            }
            None => name.to_owned(),
        };
        let of_type = |before: &str| match self.0.type_name {
            None | Some("") => String::new(),
            Some(name) => format!("{before} type '{name}'"),
        };
        match &self.0.code {
            Code::Message(message) | Code::NotSupported(message) => {
                let end = if message.ends_with(['.', '!', '?']) { "" } else { "." };
                format!("{message}{end}")
            }
            Code::Conversion(name) => format!("The JSON value could not be converted to {name}."),
            Code::MissingProperty(name) => format!(
                "JSON deserialization{} was missing required properties including: '{}'.",
                of_type(" for"),
                member(name)
            ),
            Code::UnknownProperty(name) => {
                format!("The JSON property '{name}' could not be mapped to any member contained in{}.", {
                    let name = of_type("");
                    if name.is_empty() { " its type".to_owned() } else { name }
                })
            }
            Code::DuplicateProperty(name) => {
                format!("Duplicate property '{}' encountered during deserialization{}.", member(name), of_type(" of"))
            }
            Code::DuplicateKey => "Duplicate properties not allowed during deserialization.".to_owned(),
            Code::Stream(ex) => ex.message().to_owned(),
            Code::WriteDepth => format!(
                "A possible object cycle was detected. This can either be due to a cycle or if the object depth is \
                 larger than the maximum allowed depth of {}.",
                options.map_or(64, JsonSerializerOptions::effective_max_depth)
            ),
            Code::NameCollision(name) => {
                format!("The JSON property name for '{name}' collides with another property.")
            }
            Code::Undefined => "Operation is not valid due to the current state of the object.".to_owned(),
            Code::NonFiniteFloat => NON_FINITE_FLOAT.to_owned(),
        }
    }

    pub(crate) fn into_read_exception(self, json: &str, options: &JsonSerializerOptions) -> Exception {
        self.into_read_exception_after((0, 0), json.as_bytes(), options)
    }

    /// `start`: the line and byte at which `json` begins.
    pub(crate) fn into_read_exception_after(
        self,
        start: (usize, usize),
        json: &[u8],
        options: &JsonSerializerOptions,
    ) -> Exception {
        let mut path = "$".to_owned();
        for segment in self.0.path.iter().rev() {
            match segment {
                Segment::Index(index) => path.push_str(&format!("[{index}]")),
                Segment::Property(name) if name.contains(is_special) => path.push_str(&format!("['{name}']")),
                Segment::Property(name) => {
                    path.push('.');
                    path.push_str(name);
                }
            }
        }
        let (line, byte) = line_and_byte_after(start, json, self.0.position.unwrap_or(0));
        json_exception(&self.message(Some(options)), &path, line, byte)
    }

    pub(crate) fn into_write_exception(self, options: &JsonSerializerOptions) -> Exception {
        let kind = match self.0.code {
            Code::Stream(ex) => return ex,
            Code::WriteDepth => ExceptionKind::JsonException,
            Code::NonFiniteFloat => ExceptionKind::ArgumentException,
            Code::NameCollision(_) | Code::Undefined => ExceptionKind::InvalidOperationException,
            _ => ExceptionKind::NotSupportedException,
        };
        Exception::of_kind(kind, self.message(Some(options)))
    }
}

/// `ReadStack.JsonPath`: names with these characters are put in brackets.
fn is_special(c: char) -> bool {
    matches!(
        c,
        '.' | ' '
            | '\''
            | '/'
            | '"'
            | '['
            | ']'
            | '('
            | ')'
            | '\t'
            | '\n'
            | '\r'
            | '\u{c}'
            | '\u{8}'
            | '\\'
            | '\u{85}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// `LineNumber` and `BytePositionInLine` of a position in the text.
pub(crate) fn line_and_byte(json: &[u8], position: usize) -> (usize, usize) {
    let before = &json[..position.min(json.len())];
    let line = before.iter().filter(|b| **b == b'\n').count();
    let start = before.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    (line, before.len() - start)
}

/// The same for a text that begins at `start`.
pub(crate) fn line_and_byte_after(start: (usize, usize), json: &[u8], position: usize) -> (usize, usize) {
    match line_and_byte(json, position) {
        (0, byte) => (start.0, start.1 + byte),
        (line, byte) => (start.0 + line, byte),
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message(None))
    }
}

impl std::error::Error for Error {}

impl ser::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::new(Code::NotSupported(message.to_string().into()))
    }
}

impl de::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::new(Code::Message(message.to_string().into()))
    }

    // serde's own messages contain the value, which may be a secret.

    fn invalid_type(_: de::Unexpected<'_>, expected: &dyn de::Expected) -> Self {
        Self::custom(format_args!("The JSON value could not be converted: expected {expected}"))
    }

    fn invalid_value(unexpected: de::Unexpected<'_>, expected: &dyn de::Expected) -> Self {
        Self::invalid_type(unexpected, expected)
    }

    fn invalid_length(length: usize, expected: &dyn de::Expected) -> Self {
        Self::custom(format_args!("The JSON value has the wrong length {length}: expected {expected}"))
    }

    fn unknown_variant(_: &str, expected: &'static [&'static str]) -> Self {
        let names = expected.iter().map(|name| format!("'{name}'")).collect::<Vec<_>>().join(", ");
        Self::custom(format_args!("The JSON value could not be converted: expected one of {names}"))
    }

    fn unknown_field(name: &str, _: &'static [&'static str]) -> Self {
        Self::new(Code::UnknownProperty(name.to_owned()))
    }

    fn missing_field(name: &'static str) -> Self {
        Self::new(Code::MissingProperty(name))
    }

    fn duplicate_field(name: &'static str) -> Self {
        Self::new(Code::DuplicateProperty(name))
    }
}
