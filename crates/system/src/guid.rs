//! `System.Guid`

use crate::{Exception, Result};
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};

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

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn random_u64() -> u64 {
    // RandomState is seeded from the OS's random source; mixing in a counter
    // and the clock keeps successive values distinct within one process.
    let mut h = RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    if let Ok(t) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        h.write_u128(t.as_nanos());
    }
    h.finish()
}

impl Guid {
    /// `Guid.Empty`
    pub const EMPTY: Guid = Guid { a: 0, b: 0, c: 0, d: [0; 8] };

    /// `Guid.NewGuid()`: a random (version 4, RFC 4122 variant) GUID.
    pub fn new_guid() -> Guid {
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&random_u64().to_le_bytes());
        bytes[8..].copy_from_slice(&random_u64().to_le_bytes());
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Self::from_be_bytes(bytes)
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

    /// `ToString(format)` with `"N"`, `"D"`, `"B"`, `"P"` (upper or lower case).
    pub fn to_string_format(&self, format: &str) -> Result<String> {
        let hex: String = self.to_be_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let dashed = format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32]);
        match format {
            "N" | "n" => Ok(hex),
            "D" | "d" | "" => Ok(dashed),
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
        let hex: String = match inner.len() {
            32 => inner.to_owned(),
            36 => {
                let b = inner.as_bytes();
                if [8, 13, 18, 23].iter().any(|&i| b[i] != b'-') {
                    return None;
                }
                inner.replace('-', "")
            }
            _ => return None,
        };
        if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut bytes = [0u8; 16];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self::from_be_bytes(bytes))
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string_format("D").expect("D is a valid format"))
    }
}

impl FromStr for Guid {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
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
    }
}
