use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

/// `System.Text.RegularExpressions.RegexOptions`: flags that change how a
/// pattern is read or matched. Combine them with `|`.
///
/// ```
/// use rustnet_text_regular_expressions::{Regex, RegexOptions};
///
/// let regex = Regex::with_options("^hello$", RegexOptions::IGNORE_CASE | RegexOptions::MULTILINE)?;
/// assert!(regex.is_match("well\nHELLO")?);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RegexOptions(u32);

impl RegexOptions {
    /// `None`
    pub const NONE: Self = Self(0);
    /// `IgnoreCase` (inline `(?i)`): letters match in either case, by the
    /// invariant culture's rules.
    pub const IGNORE_CASE: Self = Self(0x1);
    /// `Multiline` (`(?m)`): `^` and `$` match at every line, not only at the
    /// ends of the text.
    pub const MULTILINE: Self = Self(0x2);
    /// `ExplicitCapture` (`(?n)`): only named groups capture; a plain `( )`
    /// only groups.
    pub const EXPLICIT_CAPTURE: Self = Self(0x4);
    /// `Compiled`: accepted so .NET code ports unchanged. Every pattern is
    /// already prepared once, when the [`Regex`](crate::Regex) is created.
    pub const COMPILED: Self = Self(0x8);
    /// `Singleline` (`(?s)`): `.` also matches `\n`.
    pub const SINGLELINE: Self = Self(0x10);
    /// `IgnorePatternWhitespace` (`(?x)`): spaces in the pattern are ignored
    /// and `#` starts a comment.
    pub const IGNORE_PATTERN_WHITESPACE: Self = Self(0x20);
    /// `RightToLeft`: the search starts at the end of the text and moves
    /// towards its beginning.
    pub const RIGHT_TO_LEFT: Self = Self(0x40);
    /// `ECMAScript`: `\w`, `\d` and `\s` match ASCII only, and
    /// backreferences and octal escapes follow JavaScript. Only valid with
    /// `IgnoreCase`, `Multiline`, `Compiled` and `CultureInvariant`.
    pub const ECMA_SCRIPT: Self = Self(0x100);
    /// `CultureInvariant`: accepted for compatibility; matching always uses
    /// the invariant culture.
    pub const CULTURE_INVARIANT: Self = Self(0x200);
    /// `NonBacktracking`: match in time linear in the text. Not available
    /// yet: creating a `Regex` with it fails with `NotSupportedException`.
    /// To bound the time of an untrusted pattern, use a
    /// [match timeout](crate::Regex::with_timeout).
    pub const NON_BACKTRACKING: Self = Self(0x400);

    /// The raw bits, the same as .NET's.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Builds a value from raw bits.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// `HasFlag(flag)`
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    /// Whether .NET accepts this combination.
    pub(crate) fn is_valid(self) -> bool {
        const ALL: RegexOptions = RegexOptions(0x7FF);
        let ecma_script_allows =
            Self::ECMA_SCRIPT | Self::IGNORE_CASE | Self::MULTILINE | Self::COMPILED | Self::CULTURE_INVARIANT;
        (self & !ALL).0 == 0
            && (!self.has_flag(Self::ECMA_SCRIPT) || (self & !ecma_script_allows).0 == 0)
            && (!self.has_flag(Self::NON_BACKTRACKING) || (self & (Self::ECMA_SCRIPT | Self::RIGHT_TO_LEFT)).0 == 0)
    }
}

impl BitOr for RegexOptions {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}
impl BitOrAssign for RegexOptions {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
impl BitAnd for RegexOptions {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}
impl BitAndAssign for RegexOptions {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}
impl Not for RegexOptions {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0)
    }
}

/// The flag names as .NET's `ToString` prints them: `IgnoreCase, Multiline`.
impl fmt::Display for RegexOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const NAMES: [(RegexOptions, &str); 10] = [
            (RegexOptions::IGNORE_CASE, "IgnoreCase"),
            (RegexOptions::MULTILINE, "Multiline"),
            (RegexOptions::EXPLICIT_CAPTURE, "ExplicitCapture"),
            (RegexOptions::COMPILED, "Compiled"),
            (RegexOptions::SINGLELINE, "Singleline"),
            (RegexOptions::IGNORE_PATTERN_WHITESPACE, "IgnorePatternWhitespace"),
            (RegexOptions::RIGHT_TO_LEFT, "RightToLeft"),
            (RegexOptions::ECMA_SCRIPT, "ECMAScript"),
            (RegexOptions::CULTURE_INVARIANT, "CultureInvariant"),
            (RegexOptions::NON_BACKTRACKING, "NonBacktracking"),
        ];
        if self.0 == 0 {
            return f.write_str("None");
        }
        let known = NAMES.iter().fold(0, |bits, (flag, _)| bits | flag.0);
        if self.0 & !known != 0 {
            return write!(f, "{}", self.0);
        }
        let mut separator = "";
        for (_, name) in NAMES.iter().filter(|(flag, _)| self.has_flag(*flag)) {
            write!(f, "{separator}{name}")?;
            separator = ", ";
        }
        Ok(())
    }
}

impl fmt::Debug for RegexOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegexOptions({self})")
    }
}
