//! `JsonSerializerOptions`.

use crate::{JavaScriptEncoder, JsonNamingPolicy};
use rustnet_system::{Environment, Exception, Result};
use std::ops::{BitOr, BitOrAssign};

/// `JsonNumberHandling`: how numbers may be written and read. Combine flags
/// with `|`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct JsonNumberHandling(u8);

impl JsonNumberHandling {
    /// `Strict`: numbers are JSON numbers.
    pub const STRICT: Self = Self(0);
    /// `AllowReadingFromString`: `"12"` is read as a number too.
    pub const ALLOW_READING_FROM_STRING: Self = Self(1);
    /// `WriteAsString`: numbers are written in quotes.
    pub const WRITE_AS_STRING: Self = Self(2);
    /// `AllowNamedFloatingPointLiterals`: the strings `"NaN"`, `"Infinity"`
    /// and `"-Infinity"` are written and read as floats.
    pub const ALLOW_NAMED_FLOATING_POINT_LITERALS: Self = Self(4);

    /// `HasFlag`: whether all flags of `flag` are set.
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    pub(crate) const fn intersects(self, flags: Self) -> bool {
        self.0 & flags.0 != 0
    }
}

impl BitOr for JsonNumberHandling {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for JsonNumberHandling {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// `JsonCommentHandling`: what to do with `/* comments */` and `// comments`
/// when reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum JsonCommentHandling {
    /// `Disallow`: a comment is an error, as JSON has none.
    #[default]
    Disallow,
    /// `Skip`: comments are ignored.
    Skip,
    /// `Allow`: a comment is a token of its own. Only a
    /// [`Utf8JsonReader`](crate::Utf8JsonReader) can do that; for the others
    /// it is an `ArgumentOutOfRangeException`.
    Allow,
}

/// `JsonIgnoreCondition`: which properties are left out when writing.
///
/// Entries of dictionaries, elements of lists and the fields of a struct with a
/// `#[serde(flatten)]` field are always written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum JsonIgnoreCondition {
    /// `Never`: every property is written.
    #[default]
    Never,
    /// `WhenWritingDefault`: properties with the default of their .NET type
    /// are left out: `null`, zero, `false`, and an all-zero `Guid`,
    /// `DateTime`, `DateTimeOffset`, `DateOnly`, `TimeOnly` or `TimeSpan`.
    /// Empty strings and collections, and `Some(0)`, are written.
    WhenWritingDefault,
    /// `WhenWritingNull`: properties that would be `null` are left out.
    WhenWritingNull,
}

/// `JsonUnmappedMemberHandling`: what to do with a JSON property that the
/// type doesn't have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum JsonUnmappedMemberHandling {
    /// `Skip`: it is ignored, unless the type has
    /// `#[serde(deny_unknown_fields)]`.
    #[default]
    Skip,
    /// `Disallow`: it is an error. Has no effect on
    /// [tagged enums and flattened structs](crate#tagged-enums-and-flattened-structs):
    /// use `#[serde(deny_unknown_fields)]` there.
    Disallow,
}

/// `JsonSerializerOptions`. Set the fields that differ from the defaults, as
/// in a C# object initializer:
///
/// ```
/// use rustnet_text_json::{JsonIgnoreCondition, JsonSerializer, JsonSerializerOptions};
///
/// let options = JsonSerializerOptions {
///     write_indented: true,
///     default_ignore_condition: JsonIgnoreCondition::WhenWritingNull,
///     new_line: "\n",
///     ..JsonSerializerOptions::web()
/// };
/// assert_eq!(JsonSerializer::serialize_with_options(&[1, 2], &options)?, "[\n  1,\n  2\n]");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone)]
pub struct JsonSerializerOptions {
    /// `PropertyNamingPolicy`: changes the names of properties. `None` keeps
    /// the names serde gives.
    pub property_naming_policy: Option<JsonNamingPolicy>,
    /// `DictionaryKeyPolicy`: changes the keys of dictionaries when writing.
    /// Applies to string and enum keys.
    pub dictionary_key_policy: Option<JsonNamingPolicy>,
    /// `PropertyNameCaseInsensitive`: finds properties in any case when
    /// reading.
    pub property_name_case_insensitive: bool,
    /// `WriteIndented`: writes each value on a line of its own.
    pub write_indented: bool,
    /// `IndentCharacter`: a space (the default) or a tab.
    pub indent_character: char,
    /// `IndentSize`: how many of them for each level, 2 by default and at
    /// most 127.
    pub indent_size: usize,
    /// `NewLine`: `"\n"` or `"\r\n"`, by default the one of the operating
    /// system.
    pub new_line: &'static str,
    /// `DefaultIgnoreCondition`: which properties are left out when writing.
    pub default_ignore_condition: JsonIgnoreCondition,
    /// `NumberHandling`: numbers in quotes, `NaN` and infinities.
    pub number_handling: JsonNumberHandling,
    /// `UnmappedMemberHandling`: properties the type doesn't have.
    pub unmapped_member_handling: JsonUnmappedMemberHandling,
    /// `ReadCommentHandling`: comments in the JSON text.
    pub read_comment_handling: JsonCommentHandling,
    /// `AllowTrailingCommas`: accepts `[1, 2, ]` when reading.
    pub allow_trailing_commas: bool,
    /// `AllowDuplicateProperties`: whether a key may come twice in a
    /// dictionary, where the last one wins. In a struct it never may.
    pub allow_duplicate_properties: bool,
    /// `MaxDepth`: how deep arrays and objects may be nested when reading
    /// and writing. 0 stands for 64. A deeply nested value takes stack
    /// space, so don't raise it much for untrusted JSON.
    pub max_depth: usize,
    /// `DefaultBufferSize`: about how many bytes are read from a stream and
    /// written to it at a time, 16 KiB by default.
    pub default_buffer_size: usize,
    /// `Encoder`: which characters are escaped in strings.
    pub encoder: JavaScriptEncoder,
}

impl Default for JsonSerializerOptions {
    /// `JsonSerializerOptions.Default`
    fn default() -> Self {
        Self::new()
    }
}

impl JsonSerializerOptions {
    /// `new JsonSerializerOptions()`
    pub fn new() -> Self {
        Self {
            property_naming_policy: None,
            dictionary_key_policy: None,
            property_name_case_insensitive: false,
            write_indented: false,
            indent_character: ' ',
            indent_size: 2,
            new_line: Environment::NEW_LINE,
            default_ignore_condition: JsonIgnoreCondition::Never,
            number_handling: JsonNumberHandling::STRICT,
            unmapped_member_handling: JsonUnmappedMemberHandling::Skip,
            read_comment_handling: JsonCommentHandling::Disallow,
            allow_trailing_commas: false,
            allow_duplicate_properties: true,
            max_depth: 0,
            default_buffer_size: 16 * 1024,
            encoder: JavaScriptEncoder::DEFAULT,
        }
    }

    /// `JsonSerializerOptions.Web`: `camelCase` names, read in any case, and
    /// numbers that may be in quotes.
    pub fn web() -> Self {
        Self {
            property_naming_policy: Some(JsonNamingPolicy::CamelCase),
            property_name_case_insensitive: true,
            number_handling: JsonNumberHandling::ALLOW_READING_FROM_STRING,
            ..Self::new()
        }
    }

    /// `JsonSerializerOptions.Strict`: properties the type doesn't have and
    /// duplicate ones are errors, with the exceptions of
    /// [`JsonUnmappedMemberHandling::Disallow`].
    pub fn strict() -> Self {
        Self {
            unmapped_member_handling: JsonUnmappedMemberHandling::Disallow,
            allow_duplicate_properties: false,
            ..Self::new()
        }
    }

    pub(crate) fn effective_max_depth(&self) -> usize {
        if self.max_depth == 0 { 64 } else { self.max_depth }
    }

    /// .NET checks it when it is set.
    pub(crate) fn check_buffer_size(&self) -> Result<()> {
        if self.default_buffer_size == 0 {
            return Err(Exception::argument_out_of_range(
                "default_buffer_size",
                "The value must be greater than zero.",
            ));
        }
        Ok(())
    }

    /// Checks what matters for reading a stream, before anything is read.
    pub(crate) fn check_for_reading(&self) -> Result<()> {
        self.check_buffer_size()?;
        self.check_comment_handling()
    }

    /// The size of a buffer for reading, which grows if it has to. A huge
    /// `default_buffer_size` only makes sense for writing in one piece.
    #[cfg(feature = "threading")]
    pub(crate) fn first_buffer_size(&self) -> usize {
        self.default_buffer_size.min(1024 * 1024)
    }

    /// .NET checks these when they are set.
    pub(crate) fn check_indentation(&self) -> Result<()> {
        check_indentation(self.indent_character, self.indent_size, self.new_line)
    }

    /// The same.
    pub(crate) fn check_comment_handling(&self) -> Result<()> {
        if self.read_comment_handling == JsonCommentHandling::Allow {
            return Err(Exception::argument_out_of_range(
                "read_comment_handling",
                "Comments cannot be stored when deserializing objects, only the Skip and Disallow comment handling \
                 modes are supported.",
            ));
        }
        Ok(())
    }
}

pub(crate) fn check_indentation(indent_character: char, indent_size: usize, new_line: &str) -> Result<()> {
    let (name, message) = if !matches!(indent_character, ' ' | '\t') {
        ("indent_character", "Supported indentation characters are space and horizontal tab.")
    } else if indent_size > 127 {
        ("indent_size", "Indentation size must be between 0 and 127.")
    } else if !matches!(new_line, "\n" | "\r\n") {
        ("new_line", "New line can be only \"\\n\" or \"\\r\\n\".")
    } else {
        return Ok(());
    };
    Err(Exception::argument_out_of_range(name, message))
}
