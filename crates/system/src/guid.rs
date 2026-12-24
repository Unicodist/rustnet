//! `System.Guid`

use crate::{Exception, Result};
use std::fmt;
use std::str::FromStr;

/// A 128-bit globally unique identifier, laid out like .NET's
/// `(int a, short b, short c, byte d..k)`.
///
/// ```
/// use rustnet_system::Guid;
/// let g = Guid::parse("{0f8fad5b-d9cb-469f-a165-70867728950e}").unwrap();
/// assert_eq!(g.to_string(), "0f8fad5b-d9cb-469f-a165-70867728950e");
/// assert_eq!(g.to_string_format("N").unwrap(), "0f8fad5bd9cb469fa16570867728950e");
/// assert_ne!(Guid::new_guid(), Guid::new_guid());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Guid {
    a: u32,
    b: u16,
    c: u16,
    d: [u8; 8],
}

const HYPHENATED_LENGTH: usize = 36;
/// Where the two digits of each byte are in the format `D`.
const HYPHENATED_BYTES: [usize; 16] = [0, 2, 4, 6, 9, 11, 14, 16, 19, 21, 24, 26, 28, 30, 32, 34];

fn hex_byte(high: u8, low: u8) -> Option<u8> {
    let digit = |b: u8| char::from(b).to_digit(16).map(|digit| digit as u8);
    Some(digit(high)? << 4 | digit(low)?)
}

fn fill_random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|e| {
        Exception::of_kind(
            crate::ExceptionKind::SystemException,
            format!("The operating system's random number generator is unavailable: {e}"),
        )
    })
}

impl Guid {
    /// `Guid.Empty`
    pub const EMPTY: Guid = Guid { a: 0, b: 0, c: 0, d: [0; 8] };

    /// `Guid.NewGuid()`: a random (version 4, RFC 4122 variant) GUID with
    /// 122 bits from the operating system's cryptographically secure random
    /// number generator, like .NET.
    ///
    /// # Panics
    ///
    /// Panics if the OS random source is unavailable, which .NET also treats
    /// as fatal. Use [`Guid::try_new_guid`] to handle that case.
    pub fn new_guid() -> Guid {
        Self::try_new_guid().unwrap_or_else(|e| panic!("{e}"))
    }

    /// `Guid.NewGuid()` that reports an unavailable OS random source as an error.
    pub fn try_new_guid() -> Result<Guid> {
        let mut bytes = [0u8; 16];
        fill_random(&mut bytes)?;
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Ok(Self::from_be_bytes(bytes))
    }

    /// `Guid.CreateVersion7()` (.NET 9): a time-ordered GUID whose first 48
    /// bits are the Unix time in milliseconds, so newer GUIDs sort later.
    /// Ideal for database keys.
    pub fn create_version7() -> Guid {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self::create_version7_at(millis)
    }

    /// `Guid.CreateVersion7(timestamp)` for a Unix time in milliseconds.
    ///
    /// # Panics
    ///
    /// Panics when `unix_millis` does not fit in 48 bits or the OS random
    /// source is unavailable. Use [`Guid::try_create_version7_at`] to handle those.
    pub fn create_version7_at(unix_millis: u64) -> Guid {
        Self::try_create_version7_at(unix_millis).unwrap_or_else(|e| panic!("{e}"))
    }

    /// `Guid.CreateVersion7(timestamp)` that returns
    /// `ArgumentOutOfRangeException` for timestamps past 48 bits and
    /// `SystemException` when the OS random source is unavailable.
    pub fn try_create_version7_at(unix_millis: u64) -> Result<Guid> {
        if unix_millis >= 1 << 48 {
            return Err(Exception::argument_out_of_range(
                "timestamp",
                "The timestamp must fit in 48 bits of Unix milliseconds.",
            ));
        }
        let mut bytes = [0u8; 16];
        fill_random(&mut bytes[6..])?;
        bytes[..6].copy_from_slice(&unix_millis.to_be_bytes()[2..]);
        bytes[6] = (bytes[6] & 0x0f) | 0x70;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Ok(Self::from_be_bytes(bytes))
    }

    /// `Version`: the RFC 9562 version number (4 for `new_guid`, 7 for `create_version7`).
    pub fn version(&self) -> u8 {
        (self.c >> 12) as u8
    }

    /// `new Guid(a, b, c, d, e, f, g, h, i, j, k)`
    pub const fn from_fields(a: u32, b: u16, c: u16, d: [u8; 8]) -> Guid {
        Guid { a, b, c, d }
    }

    /// Builds a GUID from 16 bytes in big-endian (RFC 4122 / string) order.
    pub fn from_be_bytes(bytes: [u8; 16]) -> Guid {
        Guid {
            a: u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            b: u16::from_be_bytes([bytes[4], bytes[5]]),
            c: u16::from_be_bytes([bytes[6], bytes[7]]),
            d: bytes[8..16].try_into().unwrap(),
        }
    }

    /// `new Guid(byte[])`: .NET's mixed-endian layout (first three fields little-endian).
    pub fn from_byte_array(bytes: &[u8]) -> Result<Guid> {
        let bytes: [u8; 16] = bytes
            .try_into()
            .map_err(|_| Exception::argument("b", "Byte array for Guid must be exactly 16 bytes long."))?;
        Ok(Guid {
            a: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            b: u16::from_le_bytes([bytes[4], bytes[5]]),
            c: u16::from_le_bytes([bytes[6], bytes[7]]),
            d: bytes[8..16].try_into().unwrap(),
        })
    }

    /// `ToByteArray()`: .NET's mixed-endian layout.
    pub fn to_byte_array(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[..4].copy_from_slice(&self.a.to_le_bytes());
        out[4..6].copy_from_slice(&self.b.to_le_bytes());
        out[6..8].copy_from_slice(&self.c.to_le_bytes());
        out[8..].copy_from_slice(&self.d);
        out
    }

    /// The 16 bytes in big-endian (RFC 4122 / string) order.
    pub fn to_be_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[..4].copy_from_slice(&self.a.to_be_bytes());
        out[4..6].copy_from_slice(&self.b.to_be_bytes());
        out[6..8].copy_from_slice(&self.c.to_be_bytes());
        out[8..].copy_from_slice(&self.d);
        out
    }

    /// The format `D` as ASCII.
    pub(crate) fn hyphenated(&self) -> [u8; HYPHENATED_LENGTH] {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = [b'-'; HYPHENATED_LENGTH];
        for (byte, at) in self.to_be_bytes().into_iter().zip(HYPHENATED_BYTES) {
            out[at] = HEX[usize::from(byte >> 4)];
            out[at + 1] = HEX[usize::from(byte & 0xf)];
        }
        out
    }

    /// Reads exactly the format `D`.
    pub(crate) fn from_hyphenated(text: &[u8; HYPHENATED_LENGTH]) -> Option<Guid> {
        if [8, 13, 18, 23].iter().any(|&i| text[i] != b'-') {
            return None;
        }
        let mut bytes = [0; 16];
        for (byte, at) in bytes.iter_mut().zip(HYPHENATED_BYTES) {
            *byte = hex_byte(text[at], text[at + 1])?;
        }
        Some(Self::from_be_bytes(bytes))
    }

    /// `ToString(format)` with `"N"`, `"D"`, `"B"`, `"P"` (upper or lower case).
    pub fn to_string_format(&self, format: &str) -> Result<String> {
        let hyphenated = self.hyphenated();
        // Always ASCII.
        let dashed = std::str::from_utf8(&hyphenated).unwrap_or_default();
        match format {
            "N" | "n" => Ok(dashed.replace('-', "")),
            "D" | "d" | "" => Ok(dashed.to_owned()),
            "B" | "b" => Ok(format!("{{{dashed}}}")),
            "P" | "p" => Ok(format!("({dashed})")),
            _ => Err(Exception::format(
                "Format string can be only \"D\", \"d\", \"N\", \"n\", \"P\", \"p\", \"B\", \"b\", \"X\" or \"x\".",
            )),
        }
    }

    /// `Guid.Parse(input)`: accepts the N, D, B and P formats.
    pub fn parse(input: &str) -> Result<Guid> {
        Self::try_parse(input).ok_or_else(|| Exception::format(format!("Unrecognized Guid format: '{input}'.")))
    }

    /// `Guid.TryParse(input, out result)`
    pub fn try_parse(input: &str) -> Option<Guid> {
        let s = input.trim();
        let inner = if (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('(') && s.ends_with(')')) {
            &s[1..s.len() - 1]
        } else {
            s
        };
        if let Ok(hyphenated) = inner.as_bytes().try_into() {
            return Self::from_hyphenated(hyphenated);
        }
        let digits: &[u8; 32] = inner.as_bytes().try_into().ok()?;
        let mut bytes = [0u8; 16];
        for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
            *byte = hex_byte(pair[0], pair[1])?;
        }
        Some(Self::from_be_bytes(bytes))
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Always ASCII.
        f.write_str(std::str::from_utf8(&self.hyphenated()).unwrap_or_default())
    }
}

impl FromStr for Guid {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl crate::IFormattable for Guid {
    /// `ToString(format, provider)`. `provider` is ignored, as in .NET.
    fn format_to(
        &self,
        destination: &mut String,
        format: &str,
        _provider: Option<&dyn crate::globalization::IFormatProvider>,
    ) -> Result<()> {
        destination.push_str(&Guid::to_string_format(self, format)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotnet_byte_layout() {
        let g = Guid::parse("00112233-4455-6677-8899-aabbccddeeff").unwrap();
        assert_eq!(
            g.to_byte_array(),
            [0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]
        );
        assert_eq!(Guid::from_byte_array(&g.to_byte_array()).unwrap(), g);
        assert!(Guid::from_byte_array(&[1, 2, 3]).is_err());
    }

    #[test]
    fn formats() {
        let g = Guid::parse("0F8FAD5BD9CB469FA16570867728950E").unwrap();
        assert_eq!(g.to_string_format("B").unwrap(), "{0f8fad5b-d9cb-469f-a165-70867728950e}");
        assert_eq!(g.to_string_format("P").unwrap(), "(0f8fad5b-d9cb-469f-a165-70867728950e)");
        assert!(g.to_string_format("Q").is_err());
        assert_eq!(Guid::EMPTY.to_string(), "00000000-0000-0000-0000-000000000000");
        assert!(Guid::try_parse("0f8fad5b-d9cb-469f-a165-70867728950").is_none());
        assert!(Guid::try_parse("zf8fad5b-d9cb-469f-a165-70867728950e").is_none());
    }

    #[test]
    fn new_guid_is_v4_and_unique() {
        let set: std::collections::HashSet<Guid> = (0..1000).map(|_| Guid::new_guid()).collect();
        assert_eq!(set.len(), 1000);
        let s = Guid::new_guid().to_string();
        assert_eq!(&s[14..15], "4");
        assert!(matches!(&s[19..20], "8" | "9" | "a" | "b"));
        assert_eq!(Guid::new_guid().version(), 4);
    }

    #[test]
    fn version7_is_time_ordered() {
        let a = Guid::create_version7_at(1_700_000_000_000);
        let b = Guid::create_version7_at(1_700_000_000_001);
        assert!(a < b);
        assert_eq!(a.version(), 7);
        assert!(a.to_string().starts_with("018bcfe5-6800-7"));
        assert_eq!(Guid::create_version7().version(), 7);
        assert!(Guid::try_create_version7_at(1 << 48).is_err());
        assert!(Guid::try_create_version7_at((1 << 48) - 1).is_ok());
    }
}
