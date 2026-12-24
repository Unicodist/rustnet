//! `System.Globalization`: [`NumberFormatInfo`], [`NumberStyles`],
//! [`DateTimeStyles`] and [`IFormatProvider`].
//!
//! rustnet formats and parses with the invariant culture unless a provider is
//! passed, which matches a .NET app running with
//! `InvariantGlobalization=true`. A [`NumberFormatInfo`] can be cloned and
//! customised (separators, symbols, patterns, group sizes) and passed as the
//! provider to any `*_with_provider` / `*_styles_provider` member.

pub use crate::time_span_text::TimeSpanStyles;
use crate::{Exception, Result};
use std::borrow::Cow;
use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, Not};

/// `System.IFormatProvider`: supplies culture-specific formatting data.
///
/// .NET's `GetFormat(Type)` returns an untyped object. In rustnet each kind
/// of format data has its own method, defaulting to `None` (the invariant
/// culture), so a provider implements only what it supplies.
pub trait IFormatProvider {
    /// `GetFormat(typeof(NumberFormatInfo))`
    fn get_number_format(&self) -> Option<&NumberFormatInfo> {
        None
    }

    /// `GetFormat(typeof(ICustomFormatter))`: a formatter that composite
    /// formatting ([`string::format`](crate::string::format)) asks first for
    /// every format item.
    fn get_custom_formatter(&self) -> Option<&dyn crate::ICustomFormatter> {
        None
    }
}

/// `System.Globalization.NumberStyles`: which elements may appear in a
/// string parsed as a number.
///
/// ```
/// use rustnet_system::globalization::NumberStyles;
/// let styles = NumberStyles::ALLOW_LEADING_SIGN | NumberStyles::ALLOW_DECIMAL_POINT;
/// assert!(styles.has_flag(NumberStyles::ALLOW_DECIMAL_POINT));
/// assert_eq!(NumberStyles::NUMBER.to_string(), "Number");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct NumberStyles(u32);

impl NumberStyles {
    /// `None`
    pub const NONE: Self = Self(0);
    /// `AllowLeadingWhite`: U+0009–U+000D and U+0020 may precede the number.
    pub const ALLOW_LEADING_WHITE: Self = Self(0x0001);
    /// `AllowTrailingWhite`
    pub const ALLOW_TRAILING_WHITE: Self = Self(0x0002);
    /// `AllowLeadingSign`
    pub const ALLOW_LEADING_SIGN: Self = Self(0x0004);
    /// `AllowTrailingSign`
    pub const ALLOW_TRAILING_SIGN: Self = Self(0x0008);
    /// `AllowParentheses`: `(1)` means `-1`.
    pub const ALLOW_PARENTHESES: Self = Self(0x0010);
    /// `AllowDecimalPoint`
    pub const ALLOW_DECIMAL_POINT: Self = Self(0x0020);
    /// `AllowThousands`
    pub const ALLOW_THOUSANDS: Self = Self(0x0040);
    /// `AllowExponent`
    pub const ALLOW_EXPONENT: Self = Self(0x0080);
    /// `AllowCurrencySymbol`
    pub const ALLOW_CURRENCY_SYMBOL: Self = Self(0x0100);
    /// `AllowHexSpecifier`: the digits are hexadecimal (no `0x` prefix for
    /// integers; floating-point hex requires it).
    pub const ALLOW_HEX_SPECIFIER: Self = Self(0x0200);
    /// `AllowBinarySpecifier`: the digits are binary.
    pub const ALLOW_BINARY_SPECIFIER: Self = Self(0x0400);
    /// `Integer`
    pub const INTEGER: Self = Self(0x0007);
    /// `HexNumber`
    pub const HEX_NUMBER: Self = Self(0x0203);
    /// `BinaryNumber`
    pub const BINARY_NUMBER: Self = Self(0x0403);
    /// `Number`
    pub const NUMBER: Self = Self(0x006F);
    /// `Float`
    pub const FLOAT: Self = Self(0x00A7);
    /// `HexFloat`: IEEE 754 hexadecimal floating point, e.g. `0x1.8p+1`.
    pub const HEX_FLOAT: Self = Self(0x02A7);
    /// `Currency`
    pub const CURRENCY: Self = Self(0x017F);
    /// `Any`
    pub const ANY: Self = Self(0x01FF);

    const ALL_FLAGS: u32 = 0x07FF;

    /// The raw flag bits.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Builds a value from raw bits; undefined bits are kept so that
    /// validation can reject them like .NET does.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// `HasFlag(flag)`
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    pub(crate) const fn any(self, flags: Self) -> bool {
        self.0 & flags.0 != 0
    }

    /// Validates the styles accepted by integer parsing
    /// (`NumberFormatInfo.ValidateParseStyleInteger`).
    pub(crate) fn validate_integer(self) -> Result<()> {
        if (self.0 & !Self::ALL_FLAGS != 0 || self.any(Self::ALLOW_HEX_SPECIFIER | Self::ALLOW_BINARY_SPECIFIER))
            && self.0 & !Self::HEX_NUMBER.0 != 0
            && self.0 & !Self::BINARY_NUMBER.0 != 0
        {
            return Err(Exception::argument(
                "style",
                if self.0 & !Self::ALL_FLAGS != 0 {
                    "An undefined NumberStyles value is being used."
                } else {
                    "With the AllowHexSpecifier or AllowBinarySpecifier bit set in the enum bit field, the only other valid bits that can be combined into the enum value must be AllowLeadingWhite and AllowTrailingWhite."
                },
            ));
        }
        Ok(())
    }

    /// Validates the styles accepted by floating-point parsing
    /// (`NumberFormatInfo.ValidateParseStyleFloatingPoint`).
    pub(crate) fn validate_floating_point(self) -> Result<()> {
        let undefined = self.0 & !Self::ALL_FLAGS != 0;
        if (undefined || self.any(Self::ALLOW_BINARY_SPECIFIER | Self::ALLOW_HEX_SPECIFIER))
            && (self.0 & !Self::HEX_FLOAT.0 != 0
                || (self.any(Self::ALLOW_HEX_SPECIFIER) && !self.any(Self::ALLOW_EXPONENT)))
        {
            return Err(Exception::argument(
                "style",
                if undefined {
                    "An undefined NumberStyles value is being used."
                } else if self.any(Self::ALLOW_BINARY_SPECIFIER) {
                    "The number style AllowBinarySpecifier is not supported on floating point data types."
                } else {
                    "With the AllowHexSpecifier bit set in the enum bit field, the only other valid bits that can be combined into the enum value must be a subset of HexFloat (AllowLeadingWhite, AllowTrailingWhite, AllowLeadingSign, AllowDecimalPoint, and AllowExponent). AllowExponent is required when AllowHexSpecifier is specified."
                },
            ));
        }
        Ok(())
    }

    /// Validates the styles accepted by `Decimal` parsing: neither
    /// hexadecimal nor binary ones.
    pub(crate) fn validate_decimal(self) -> Result<()> {
        let message = if self.0 & !Self::ALL_FLAGS != 0 {
            "An undefined NumberStyles value is being used."
        } else if self.any(Self::ALLOW_HEX_SPECIFIER | Self::ALLOW_BINARY_SPECIFIER) {
            "The number styles AllowHexSpecifier and AllowBinarySpecifier are not supported on floating point data types."
        } else {
            return Ok(());
        };
        Err(Exception::argument("style", message))
    }
}

impl BitOr for NumberStyles {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}
impl BitOrAssign for NumberStyles {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
impl BitAnd for NumberStyles {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}
impl BitAndAssign for NumberStyles {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}
impl BitXor for NumberStyles {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self {
        Self(self.0 ^ rhs.0)
    }
}
impl Not for NumberStyles {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0 & Self::ALL_FLAGS)
    }
}

impl fmt::Display for NumberStyles {
    /// Formats like .NET's `[Flags]` enum `ToString()`: named values
    /// (composites included) are taken greedily from the largest down and
    /// written smallest first, e.g. `"Integer, AllowExponent"`. Undefined bits
    /// make the whole value print as a number.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Sorted by value, descending, as .NET's Enum.ToString walks them.
        const NAMED: [(u32, &str); 19] = [
            (0x0403, "BinaryNumber"),
            (0x0400, "AllowBinarySpecifier"),
            (0x02A7, "HexFloat"),
            (0x0203, "HexNumber"),
            (0x0200, "AllowHexSpecifier"),
            (0x01FF, "Any"),
            (0x017F, "Currency"),
            (0x0100, "AllowCurrencySymbol"),
            (0x00A7, "Float"),
            (0x0080, "AllowExponent"),
            (0x006F, "Number"),
            (0x0040, "AllowThousands"),
            (0x0020, "AllowDecimalPoint"),
            (0x0010, "AllowParentheses"),
            (0x0008, "AllowTrailingSign"),
            (0x0007, "Integer"),
            (0x0004, "AllowLeadingSign"),
            (0x0002, "AllowTrailingWhite"),
            (0x0001, "AllowLeadingWhite"),
        ];
        if self.0 == 0 {
            return f.write_str("None");
        }
        let mut remaining = self.0;
        let mut picked = [None; 19];
        for (i, &(value, _)) in NAMED.iter().enumerate() {
            if remaining & value == value {
                remaining &= !value;
                picked[i] = Some(i);
                if remaining == 0 {
                    break;
                }
            }
        }
        if remaining != 0 {
            return write!(f, "{}", self.0);
        }
        let mut first = true;
        for i in picked.iter().rev().flatten() {
            if !first {
                f.write_str(", ")?;
            }
            f.write_str(NAMED[*i].1)?;
            first = false;
        }
        Ok(())
    }
}

impl fmt::Debug for NumberStyles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NumberStyles({self})")
    }
}

/// `System.Globalization.DateTimeStyles`: how date and time parsing treats
/// white space, missing dates and time zones.
///
/// ```
/// use rustnet_system::{DateTime, DateTimeKind};
/// use rustnet_system::globalization::DateTimeStyles;
///
/// let styles = DateTimeStyles::ASSUME_UNIVERSAL | DateTimeStyles::ADJUST_TO_UNIVERSAL;
/// let t = DateTime::parse_exact_styles("2026-03-07 10:00", "yyyy-MM-dd HH:mm", styles)?;
/// assert_eq!(t.kind(), DateTimeKind::Utc);
/// assert_eq!(styles.to_string(), "AdjustToUniversal, AssumeUniversal");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DateTimeStyles(u32);

impl DateTimeStyles {
    /// `None`
    pub const NONE: Self = Self(0);
    /// `AllowLeadingWhite`
    pub const ALLOW_LEADING_WHITE: Self = Self(0x01);
    /// `AllowTrailingWhite`
    pub const ALLOW_TRAILING_WHITE: Self = Self(0x02);
    /// `AllowInnerWhite`: extra white space between the parts is ignored.
    pub const ALLOW_INNER_WHITE: Self = Self(0x04);
    /// `AllowWhiteSpaces`: leading, inner and trailing white space.
    pub const ALLOW_WHITE_SPACES: Self = Self(0x07);
    /// `NoCurrentDateDefault`: a time without a date gets 0001-01-01, not today.
    pub const NO_CURRENT_DATE_DEFAULT: Self = Self(0x08);
    /// `AdjustToUniversal`: the result is converted to UTC.
    pub const ADJUST_TO_UNIVERSAL: Self = Self(0x10);
    /// `AssumeLocal`: a value without an offset is local time.
    pub const ASSUME_LOCAL: Self = Self(0x20);
    /// `AssumeUniversal`: a value without an offset is UTC.
    pub const ASSUME_UNIVERSAL: Self = Self(0x40);
    /// `RoundtripKind`: keep the `Kind` the string says (`Z` gives `Utc`).
    pub const ROUNDTRIP_KIND: Self = Self(0x80);

    const ALL_FLAGS: u32 = 0xFF;

    /// The raw flag bits.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Builds a value from raw bits; undefined bits are kept so that
    /// validation can reject them like .NET does.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// `HasFlag(flag)`
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    /// `DateTimeFormatInfo.ValidateStyles`, for `DateTime` parsing.
    pub(crate) fn validate(self, param: &str) -> Result<()> {
        const LOCAL_UNIVERSAL: u32 = 0x60;
        let message = if self.0 & !Self::ALL_FLAGS != 0 {
            "An undefined DateTimeStyles value is being used."
        } else if self.0 & LOCAL_UNIVERSAL == LOCAL_UNIVERSAL {
            "The DateTimeStyles values AssumeLocal and AssumeUniversal cannot be used together."
        } else if self.0 & (Self::ROUNDTRIP_KIND.0 | LOCAL_UNIVERSAL | Self::ADJUST_TO_UNIVERSAL.0)
            > Self::ROUNDTRIP_KIND.0
        {
            "The DateTimeStyles value RoundtripKind cannot be used with the values AssumeLocal, AssumeUniversal or AdjustToUniversal."
        } else {
            return Ok(());
        };
        Err(Exception::argument(param, message))
    }

    /// `DateTimeOffset.ValidateStyles`: also rejects `NoCurrentDateDefault`
    /// and drops `RoundtripKind` and `AssumeLocal`, which mean nothing there.
    pub(crate) fn validate_for_offset(self) -> Result<Self> {
        const LOCAL_UNIVERSAL: u32 = 0x60;
        let message = if self.0 & !Self::ALL_FLAGS != 0 {
            "An undefined DateTimeStyles value is being used."
        } else if self.0 & LOCAL_UNIVERSAL == LOCAL_UNIVERSAL {
            "The DateTimeStyles values AssumeLocal and AssumeUniversal cannot be used together."
        } else if self.has_flag(Self::NO_CURRENT_DATE_DEFAULT) {
            "The DateTimeStyles value 'NoCurrentDateDefault' is not allowed when parsing DateTimeOffset."
        } else {
            return Ok(Self(self.0 & !(Self::ROUNDTRIP_KIND.0 | Self::ASSUME_LOCAL.0)));
        };
        Err(Exception::argument("styles", message))
    }

    /// The check `DateOnly` and `TimeOnly` parsing make: only white space flags.
    pub(crate) fn validate_white_space_only(self) -> Result<()> {
        if self.0 & !Self::ALLOW_WHITE_SPACES.0 != 0 {
            return Err(Exception::argument(
                "style",
                "The only allowed values for the styles are AllowWhiteSpaces, AllowTrailingWhite, AllowLeadingWhite, and AllowInnerWhite.",
            ));
        }
        Ok(())
    }
}

impl BitOr for DateTimeStyles {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}
impl BitOrAssign for DateTimeStyles {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
impl BitAnd for DateTimeStyles {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}
impl BitAndAssign for DateTimeStyles {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}
impl BitXor for DateTimeStyles {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self {
        Self(self.0 ^ rhs.0)
    }
}
impl Not for DateTimeStyles {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0 & Self::ALL_FLAGS)
    }
}

impl fmt::Display for DateTimeStyles {
    /// Formats like .NET's `[Flags]` enum `ToString()`, e.g.
    /// `"AllowWhiteSpaces, AdjustToUniversal"`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const NAMED: [(u32, &str); 9] = [
            (0x80, "RoundtripKind"),
            (0x40, "AssumeUniversal"),
            (0x20, "AssumeLocal"),
            (0x10, "AdjustToUniversal"),
            (0x08, "NoCurrentDateDefault"),
            (0x07, "AllowWhiteSpaces"),
            (0x04, "AllowInnerWhite"),
            (0x02, "AllowTrailingWhite"),
            (0x01, "AllowLeadingWhite"),
        ];
        if self.0 == 0 {
            return f.write_str("None");
        }
        let mut remaining = self.0;
        let mut picked = Vec::new();
        for &(value, name) in &NAMED {
            if remaining & value == value {
                remaining &= !value;
                picked.push(name);
            }
        }
        if remaining != 0 {
            return write!(f, "{}", self.0);
        }
        for (i, name) in picked.iter().rev().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            f.write_str(name)?;
        }
        Ok(())
    }
}

impl fmt::Debug for DateTimeStyles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DateTimeStyles({self})")
    }
}

/// `System.Globalization.NumberFormatInfo`: the symbols, separators and
/// patterns used to format and parse numbers.
///
/// [`NumberFormatInfo::invariant_info`] is the invariant culture's data,
/// which rustnet uses whenever no provider is given. To customise, start from
/// [`NumberFormatInfo::new`] (a writable copy of the invariant data) and use
/// the setters, which validate exactly like the .NET property setters.
///
/// ```
/// use rustnet_system::globalization::NumberFormatInfo;
/// use rustnet_system::IFormattable;
///
/// let mut german = NumberFormatInfo::new();
/// german.set_number_decimal_separator(",")?;
/// german.set_number_group_separator(".");
/// assert_eq!(1234567.891.to_string_format_provider("N2", Some(&german))?, "1.234.567,89");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NumberFormatInfo {
    pub(crate) number_group_sizes: Cow<'static, [u32]>,
    pub(crate) currency_group_sizes: Cow<'static, [u32]>,
    pub(crate) percent_group_sizes: Cow<'static, [u32]>,
    pub(crate) positive_sign: Cow<'static, str>,
    pub(crate) negative_sign: Cow<'static, str>,
    pub(crate) number_decimal_separator: Cow<'static, str>,
    pub(crate) number_group_separator: Cow<'static, str>,
    pub(crate) currency_group_separator: Cow<'static, str>,
    pub(crate) currency_decimal_separator: Cow<'static, str>,
    pub(crate) currency_symbol: Cow<'static, str>,
    pub(crate) nan_symbol: Cow<'static, str>,
    pub(crate) positive_infinity_symbol: Cow<'static, str>,
    pub(crate) negative_infinity_symbol: Cow<'static, str>,
    pub(crate) percent_decimal_separator: Cow<'static, str>,
    pub(crate) percent_group_separator: Cow<'static, str>,
    pub(crate) percent_symbol: Cow<'static, str>,
    pub(crate) per_mille_symbol: Cow<'static, str>,
    pub(crate) number_decimal_digits: u32,
    pub(crate) currency_decimal_digits: u32,
    pub(crate) currency_positive_pattern: u32,
    pub(crate) currency_negative_pattern: u32,
    pub(crate) number_negative_pattern: u32,
    pub(crate) percent_positive_pattern: u32,
    pub(crate) percent_negative_pattern: u32,
    pub(crate) percent_decimal_digits: u32,
}

static INVARIANT: NumberFormatInfo = NumberFormatInfo::INVARIANT;

impl Default for NumberFormatInfo {
    fn default() -> Self {
        Self::new()
    }
}

macro_rules! string_property {
    ($(#[$doc:meta] $get:ident, $set:ident;)*) => {
        $(
            #[$doc]
            pub fn $get(&self) -> &str {
                &self.$get
            }
            #[doc = concat!("Sets [`", stringify!($get), "`](Self::", stringify!($get), ").")]
            pub fn $set(&mut self, value: impl Into<String>) -> &mut Self {
                self.$get = Cow::Owned(value.into());
                self
            }
        )*
    };
}

macro_rules! separator_property {
    ($(#[$doc:meta] $get:ident, $set:ident;)*) => {
        $(
            #[$doc]
            pub fn $get(&self) -> &str {
                &self.$get
            }
            #[doc = concat!("Sets [`", stringify!($get), "`](Self::", stringify!($get), "). ")]
            #[doc = "Fails with `ArgumentException` for an empty string, like .NET."]
            pub fn $set(&mut self, value: impl Into<String>) -> Result<&mut Self> {
                let value = value.into();
                if value.is_empty() {
                    return Err(Exception::argument("value", "Decimal separator cannot be the empty string."));
                }
                self.$get = Cow::Owned(value);
                Ok(self)
            }
        )*
    };
}

macro_rules! ranged_property {
    ($(#[$doc:meta] $get:ident, $set:ident, $max:expr;)*) => {
        $(
            #[$doc]
            pub fn $get(&self) -> u32 {
                self.$get
            }
            #[doc = concat!("Sets [`", stringify!($get), "`](Self::", stringify!($get), "). ")]
            #[doc = concat!("Fails with `ArgumentOutOfRangeException` above ", stringify!($max), ", like .NET.")]
            pub fn $set(&mut self, value: u32) -> Result<&mut Self> {
                if value > $max {
                    return Err(Exception::argument_out_of_range(
                        "value",
                        format!("Valid values are between 0 and {}, inclusive.", $max),
                    ));
                }
                self.$get = value;
                Ok(self)
            }
        )*
    };
}

macro_rules! group_sizes_property {
    ($(#[$doc:meta] $get:ident, $set:ident;)*) => {
        $(
            #[$doc]
            pub fn $get(&self) -> &[u32] {
                &self.$get
            }
            #[doc = concat!("Sets [`", stringify!($get), "`](Self::", stringify!($get), "). ")]
            #[doc = "Every size must be 1–9, except the last, which may be 0 (no further grouping)."]
            pub fn $set(&mut self, value: &[u32]) -> Result<&mut Self> {
                check_group_sizes(value)?;
                self.$get = Cow::Owned(value.to_vec());
                Ok(self)
            }
        )*
    };
}

fn check_group_sizes(sizes: &[u32]) -> Result<()> {
    for (i, &size) in sizes.iter().enumerate() {
        let last = i == sizes.len() - 1;
        if size > 9 || (size == 0 && !last) {
            return Err(Exception::argument(
                "value",
                "Every element in the value array should be between one and nine, except for the last element, which can be zero.",
            ));
        }
    }
    Ok(())
}

impl NumberFormatInfo {
    const INVARIANT: NumberFormatInfo = NumberFormatInfo {
        number_group_sizes: Cow::Borrowed(&[3]),
        currency_group_sizes: Cow::Borrowed(&[3]),
        percent_group_sizes: Cow::Borrowed(&[3]),
        positive_sign: Cow::Borrowed("+"),
        negative_sign: Cow::Borrowed("-"),
        number_decimal_separator: Cow::Borrowed("."),
        number_group_separator: Cow::Borrowed(","),
        currency_group_separator: Cow::Borrowed(","),
        currency_decimal_separator: Cow::Borrowed("."),
        currency_symbol: Cow::Borrowed("\u{00A4}"),
        nan_symbol: Cow::Borrowed("NaN"),
        positive_infinity_symbol: Cow::Borrowed("Infinity"),
        negative_infinity_symbol: Cow::Borrowed("-Infinity"),
        percent_decimal_separator: Cow::Borrowed("."),
        percent_group_separator: Cow::Borrowed(","),
        percent_symbol: Cow::Borrowed("%"),
        per_mille_symbol: Cow::Borrowed("\u{2030}"),
        number_decimal_digits: 2,
        currency_decimal_digits: 2,
        currency_positive_pattern: 0,
        currency_negative_pattern: 0,
        number_negative_pattern: 1,
        percent_positive_pattern: 0,
        percent_negative_pattern: 0,
        percent_decimal_digits: 2,
    };

    /// `new NumberFormatInfo()`: a writable instance with the invariant
    /// culture's values.
    pub const fn new() -> Self {
        Self::INVARIANT
    }

    /// `NumberFormatInfo.InvariantInfo`
    pub fn invariant_info() -> &'static NumberFormatInfo {
        &INVARIANT
    }

    /// `NumberFormatInfo.GetInstance(provider)`: the provider's number
    /// format, or the invariant one when there is none.
    pub fn get_instance(provider: Option<&dyn IFormatProvider>) -> &NumberFormatInfo {
        provider.and_then(|p| p.get_number_format()).unwrap_or(&INVARIANT)
    }

    pub(crate) fn has_invariant_number_signs(&self) -> bool {
        self.positive_sign == "+" && self.negative_sign == "-"
    }

    /// .NET accepts a plain hyphen as the negative sign when the culture's
    /// sign is a Unicode minus or similar dash.
    pub(crate) fn allow_hyphen_during_parsing(&self) -> bool {
        matches!(
            &*self.negative_sign,
            "\u{2012}" | "\u{207B}" | "\u{208B}" | "\u{2212}" | "\u{2796}" | "\u{FE63}" | "\u{FF0D}"
        )
    }

    string_property! {
        /// `PositiveSign`
        positive_sign, set_positive_sign;
        /// `NegativeSign`
        negative_sign, set_negative_sign;
        /// `NumberGroupSeparator`
        number_group_separator, set_number_group_separator;
        /// `CurrencyGroupSeparator`
        currency_group_separator, set_currency_group_separator;
        /// `CurrencySymbol`
        currency_symbol, set_currency_symbol;
        /// `NaNSymbol`
        nan_symbol, set_nan_symbol;
        /// `PositiveInfinitySymbol`
        positive_infinity_symbol, set_positive_infinity_symbol;
        /// `NegativeInfinitySymbol`
        negative_infinity_symbol, set_negative_infinity_symbol;
        /// `PercentGroupSeparator`
        percent_group_separator, set_percent_group_separator;
        /// `PercentSymbol`
        percent_symbol, set_percent_symbol;
        /// `PerMilleSymbol`
        per_mille_symbol, set_per_mille_symbol;
    }

    separator_property! {
        /// `NumberDecimalSeparator`
        number_decimal_separator, set_number_decimal_separator;
        /// `CurrencyDecimalSeparator`
        currency_decimal_separator, set_currency_decimal_separator;
        /// `PercentDecimalSeparator`
        percent_decimal_separator, set_percent_decimal_separator;
    }

    ranged_property! {
        /// `NumberDecimalDigits`: the default precision of the `F` and `N` formats.
        number_decimal_digits, set_number_decimal_digits, 99;
        /// `CurrencyDecimalDigits`: the default precision of the `C` format.
        currency_decimal_digits, set_currency_decimal_digits, 99;
        /// `PercentDecimalDigits`: the default precision of the `P` format.
        percent_decimal_digits, set_percent_decimal_digits, 99;
        /// `CurrencyPositivePattern` (0 = `$n`, 1 = `n$`, 2 = `$ n`, 3 = `n $`).
        currency_positive_pattern, set_currency_positive_pattern, 3;
        /// `CurrencyNegativePattern` (0 = `($n)` … 16 = `$- n`).
        currency_negative_pattern, set_currency_negative_pattern, 16;
        /// `NumberNegativePattern` (0 = `(n)`, 1 = `-n`, 2 = `- n`, 3 = `n-`, 4 = `n -`).
        number_negative_pattern, set_number_negative_pattern, 4;
        /// `PercentPositivePattern` (0 = `n %`, 1 = `n%`, 2 = `%n`, 3 = `% n`).
        percent_positive_pattern, set_percent_positive_pattern, 3;
        /// `PercentNegativePattern` (0 = `-n %` … 11 = `n- %`).
        percent_negative_pattern, set_percent_negative_pattern, 11;
    }

    group_sizes_property! {
        /// `NumberGroupSizes`
        number_group_sizes, set_number_group_sizes;
        /// `CurrencyGroupSizes`
        currency_group_sizes, set_currency_group_sizes;
        /// `PercentGroupSizes`
        percent_group_sizes, set_percent_group_sizes;
    }
}

impl IFormatProvider for NumberFormatInfo {
    fn get_number_format(&self) -> Option<&NumberFormatInfo> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_display_like_dotnet_flags() {
        assert_eq!(NumberStyles::ANY.to_string(), "Any");
        assert_eq!(NumberStyles::NONE.to_string(), "None");
        assert_eq!(
            (NumberStyles::ALLOW_LEADING_SIGN | NumberStyles::ALLOW_EXPONENT).to_string(),
            "AllowLeadingSign, AllowExponent"
        );
        assert_eq!((NumberStyles::INTEGER | NumberStyles::ALLOW_EXPONENT).to_string(), "Integer, AllowExponent");
        assert_eq!(NumberStyles::HEX_FLOAT.to_string(), "HexFloat");
        assert_eq!(NumberStyles::from_bits(0x8000).to_string(), "32768");
        assert_eq!(!NumberStyles::NONE, NumberStyles::from_bits(0x07FF));
    }

    #[test]
    fn style_validation() {
        assert!(NumberStyles::HEX_NUMBER.validate_integer().is_ok());
        assert!(NumberStyles::BINARY_NUMBER.validate_integer().is_ok());
        assert!(NumberStyles::ANY.validate_integer().is_ok());
        assert!((NumberStyles::HEX_NUMBER | NumberStyles::ALLOW_LEADING_SIGN).validate_integer().is_err());
        assert!(NumberStyles::from_bits(0x1000).validate_integer().is_err());
        assert!(NumberStyles::HEX_FLOAT.validate_floating_point().is_ok());
        assert!(NumberStyles::HEX_NUMBER.validate_floating_point().is_err());
        assert!(NumberStyles::BINARY_NUMBER.validate_floating_point().is_err());
        assert!(NumberStyles::ANY.validate_floating_point().is_ok());
    }

    #[test]
    fn setters_validate() {
        let mut nfi = NumberFormatInfo::new();
        assert!(nfi.set_number_decimal_separator("").is_err());
        assert!(nfi.set_currency_negative_pattern(17).is_err());
        assert!(nfi.set_currency_negative_pattern(16).is_ok());
        assert!(nfi.set_number_group_sizes(&[3, 0, 2]).is_err());
        assert!(nfi.set_number_group_sizes(&[3, 2, 0]).is_ok());
        assert!(nfi.set_number_group_sizes(&[10]).is_err());
        assert_eq!(nfi.number_group_sizes(), &[3, 2, 0]);
        assert_eq!(NumberFormatInfo::invariant_info().currency_symbol(), "\u{a4}");
        assert_eq!(NumberFormatInfo::get_instance(Some(&nfi)).currency_negative_pattern(), 16);
        assert_eq!(NumberFormatInfo::get_instance(None).currency_negative_pattern(), 0);
    }
}
