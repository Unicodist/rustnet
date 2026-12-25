use rustnet_system::{Exception, ExceptionKind, TimeSpan};

/// `System.Text.RegularExpressions.RegexParseError`: what is wrong with a
/// pattern. Read it from an exception with
/// [`RegexExceptionExt::regex_parse_error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RegexParseError {
    /// An unknown error, or groups nested too deeply.
    Unknown,
    /// `(?(test)a|b|c)`: a conditional has more than two branches.
    AlternationHasTooManyConditions,
    /// A conditional's test is empty.
    AlternationHasMalformedCondition,
    /// `\p{L`: incomplete.
    InvalidUnicodePropertyEscape,
    /// `\p` without a brace.
    MalformedUnicodePropertyEscape,
    /// A backslash before a letter that has no meaning, such as `\j`.
    UnrecognizedEscape,
    /// `\c` with a character that is not a control character.
    UnrecognizedControlCharacter,
    /// `\c` at the end of the pattern.
    MissingControlCharacter,
    /// `\x` or `\u` without enough hexadecimal digits.
    InsufficientOrInvalidHexDigits,
    /// A number above `i32::MAX`.
    QuantifierOrCaptureGroupOutOfRange,
    /// `\k<name>` for a group that does not exist.
    UndefinedNamedReference,
    /// `\1` for a group that does not exist.
    UndefinedNumberedReference,
    /// `\k` without a name.
    MalformedNamedReference,
    /// The pattern ends in a backslash.
    UnescapedEndingBackslash,
    /// `(?#` without `)`.
    UnterminatedComment,
    /// `(?` followed by something unknown.
    InvalidGroupingConstruct,
    /// A conditional's test is a named group.
    AlternationHasNamedCapture,
    /// A conditional's test is a comment.
    AlternationHasComment,
    /// `(?(1` without `)`.
    AlternationHasMalformedReference,
    /// `(?(1)...)` for a group that does not exist.
    AlternationHasUndefinedReference,
    /// A group name has a character that is not a word character.
    CaptureGroupNameInvalid,
    /// `(?<0>...)`: group 0 is the whole match.
    CaptureGroupOfZero,
    /// `[` without `]`.
    UnterminatedBracket,
    /// `[a-z-[b]c]`: a subtraction is not at the end of its set.
    ExclusionGroupNotLast,
    /// `[z-a]`
    ReversedCharacterRange,
    /// `[a-\w]`
    ShorthandClassInCharacterRange,
    /// `(` without `)`.
    InsufficientClosingParentheses,
    /// `{3,1}`
    ReversedQuantifierRange,
    /// `a**`
    NestedQuantifiersNotParenthesized,
    /// `*a`
    QuantifierAfterNothing,
    /// `)` without `(`.
    InsufficientOpeningParentheses,
    /// `\p{Name}` for a name that is not a category or block.
    UnrecognizedUnicodeProperty,
}

impl RegexParseError {
    const ALL: [Self; 32] = [
        Self::Unknown,
        Self::AlternationHasTooManyConditions,
        Self::AlternationHasMalformedCondition,
        Self::InvalidUnicodePropertyEscape,
        Self::MalformedUnicodePropertyEscape,
        Self::UnrecognizedEscape,
        Self::UnrecognizedControlCharacter,
        Self::MissingControlCharacter,
        Self::InsufficientOrInvalidHexDigits,
        Self::QuantifierOrCaptureGroupOutOfRange,
        Self::UndefinedNamedReference,
        Self::UndefinedNumberedReference,
        Self::MalformedNamedReference,
        Self::UnescapedEndingBackslash,
        Self::UnterminatedComment,
        Self::InvalidGroupingConstruct,
        Self::AlternationHasNamedCapture,
        Self::AlternationHasComment,
        Self::AlternationHasMalformedReference,
        Self::AlternationHasUndefinedReference,
        Self::CaptureGroupNameInvalid,
        Self::CaptureGroupOfZero,
        Self::UnterminatedBracket,
        Self::ExclusionGroupNotLast,
        Self::ReversedCharacterRange,
        Self::ShorthandClassInCharacterRange,
        Self::InsufficientClosingParentheses,
        Self::ReversedQuantifierRange,
        Self::NestedQuantifiersNotParenthesized,
        Self::QuantifierAfterNothing,
        Self::InsufficientOpeningParentheses,
        Self::UnrecognizedUnicodeProperty,
    ];
}

const ERROR: &str = "Error";
const OFFSET: &str = "Offset";
const PATTERN: &str = "Pattern";
const MATCH_TIMEOUT: &str = "MatchTimeout";

/// The members `RegexParseException` and `RegexMatchTimeoutException` add to
/// `Exception`. Each is `None` for any other exception.
///
/// ```
/// use rustnet_text_regular_expressions::{Regex, RegexExceptionExt, RegexParseError};
///
/// let error = Regex::new("a(b").unwrap_err();
/// assert_eq!(error.message(), "Invalid pattern 'a(b' at offset 3. Not enough )'s.");
/// assert_eq!(error.regex_parse_error(), Some(RegexParseError::InsufficientClosingParentheses));
/// assert_eq!(error.regex_parse_offset(), Some(3));
/// ```
pub trait RegexExceptionExt {
    /// `RegexParseException.Error`: what is wrong with the pattern.
    fn regex_parse_error(&self) -> Option<RegexParseError>;
    /// `RegexParseException.Offset`: the byte in the pattern the parser had
    /// reached.
    fn regex_parse_offset(&self) -> Option<usize>;
    /// `RegexMatchTimeoutException.Pattern`: the pattern that ran out of
    /// time.
    fn regex_timeout_pattern(&self) -> Option<&str>;
    /// `RegexMatchTimeoutException.MatchTimeout`: the time it had.
    fn regex_match_timeout(&self) -> Option<TimeSpan>;
}

fn data<'a>(exception: &'a Exception, kind: &ExceptionKind, key: &str) -> Option<&'a str> {
    if exception.kind() != kind {
        return None;
    }
    exception.data().iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
}

impl RegexExceptionExt for Exception {
    fn regex_parse_error(&self) -> Option<RegexParseError> {
        let index: usize = data(self, &ExceptionKind::RegexParseException, ERROR)?.parse().ok()?;
        RegexParseError::ALL.get(index).copied()
    }

    fn regex_parse_offset(&self) -> Option<usize> {
        data(self, &ExceptionKind::RegexParseException, OFFSET)?.parse().ok()
    }

    fn regex_timeout_pattern(&self) -> Option<&str> {
        data(self, &ExceptionKind::RegexMatchTimeoutException, PATTERN)
    }

    fn regex_match_timeout(&self) -> Option<TimeSpan> {
        let ticks = data(self, &ExceptionKind::RegexMatchTimeoutException, MATCH_TIMEOUT)?.parse().ok()?;
        Some(TimeSpan::from_ticks(ticks))
    }
}

pub(crate) fn parse_exception(error: RegexParseError, pattern: &str, offset: usize, message: &str) -> Exception {
    Exception::of_kind(
        ExceptionKind::RegexParseException,
        format!("Invalid pattern '{pattern}' at offset {offset}. {message}"),
    )
    .with_data(ERROR, (error as usize).to_string())
    .with_data(OFFSET, offset.to_string())
}

pub(crate) fn timeout_exception(pattern: &str, timeout: TimeSpan) -> Exception {
    Exception::with_default_message(ExceptionKind::RegexMatchTimeoutException)
        .with_data(PATTERN, pattern)
        .with_data(MATCH_TIMEOUT, timeout.ticks().to_string())
}
