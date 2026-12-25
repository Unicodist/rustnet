//! The character data patterns are defined by: general categories, .NET's
//! named blocks, and which characters are equal when case is ignored.

mod tables;

use tables::{BLOCKS, CASE_EQUIVALENCES, CATEGORY_RUNS};

/// The last code point.
pub(crate) const MAX_CHAR: u32 = 0x10_FFFF;

/// A set of general categories, one bit for each .NET `UnicodeCategory`.
pub(crate) type CategoryMask = u32;

const LU: CategoryMask = 1;
const LL: CategoryMask = 1 << 1;
const LT: CategoryMask = 1 << 2;
const LM: CategoryMask = 1 << 3;
const LO: CategoryMask = 1 << 4;
const MN: CategoryMask = 1 << 5;
const MC: CategoryMask = 1 << 6;
const ME: CategoryMask = 1 << 7;
const ND: CategoryMask = 1 << 8;
const NL: CategoryMask = 1 << 9;
const NO: CategoryMask = 1 << 10;
const ZS: CategoryMask = 1 << 11;
const ZL: CategoryMask = 1 << 12;
const ZP: CategoryMask = 1 << 13;
const CC: CategoryMask = 1 << 14;
const CF: CategoryMask = 1 << 15;
const CS: CategoryMask = 1 << 16;
const CO: CategoryMask = 1 << 17;
const PC: CategoryMask = 1 << 18;
const PD: CategoryMask = 1 << 19;
const PS: CategoryMask = 1 << 20;
const PE: CategoryMask = 1 << 21;
const PI: CategoryMask = 1 << 22;
const PF: CategoryMask = 1 << 23;
const PO: CategoryMask = 1 << 24;
const SM: CategoryMask = 1 << 25;
const SC: CategoryMask = 1 << 26;
const SK: CategoryMask = 1 << 27;
const SO: CategoryMask = 1 << 28;
const CN: CategoryMask = 1 << 29;

/// The letters that have case: what `\p{Lu}`, `\p{Ll}` and `\p{Lt}` mean
/// under `IgnoreCase`.
pub(crate) const CASED_LETTERS: CategoryMask = LU | LL | LT;
const LETTERS: CategoryMask = CASED_LETTERS | LM | LO;
/// `\d`
pub(crate) const DIGITS: CategoryMask = ND;
/// `\w`
pub(crate) const WORD: CategoryMask = LETTERS | MN | ND | PC;

/// The categories `\p{name}` stands for.
pub(crate) fn category_from_name(name: &str) -> Option<CategoryMask> {
    Some(match name {
        "C" => CC | CF | CN | CO | CS,
        "Cc" => CC,
        "Cf" => CF,
        "Cn" => CN,
        "Co" => CO,
        "Cs" => CS,
        "L" => LETTERS,
        "Ll" => LL,
        "Lm" => LM,
        "Lo" => LO,
        "Lt" => LT,
        "Lu" => LU,
        "M" => MC | ME | MN,
        "Mc" => MC,
        "Me" => ME,
        "Mn" => MN,
        "N" => ND | NL | NO,
        "Nd" => ND,
        "Nl" => NL,
        "No" => NO,
        "P" => PC | PD | PE | PO | PS | PF | PI,
        "Pc" => PC,
        "Pd" => PD,
        "Pe" => PE,
        "Pf" => PF,
        "Pi" => PI,
        "Po" => PO,
        "Ps" => PS,
        "S" => SC | SK | SM | SO,
        "Sc" => SC,
        "Sk" => SK,
        "Sm" => SM,
        "So" => SO,
        "Z" => ZL | ZP | ZS,
        "Zl" => ZL,
        "Zp" => ZP,
        "Zs" => ZS,
        _ => return None,
    })
}

/// The ranges of the characters in `categories`, in order and not touching.
pub(crate) fn category_ranges(categories: CategoryMask) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for (index, &run) in CATEGORY_RUNS.iter().enumerate() {
        if categories & (1 << (run & 0xFF)) == 0 {
            continue;
        }
        let first = run >> 8;
        let last = CATEGORY_RUNS.get(index + 1).map_or(MAX_CHAR, |next| (next >> 8) - 1);
        match ranges.last_mut() {
            Some(previous) if previous.1 + 1 == first => previous.1 = last,
            _ => ranges.push((first, last)),
        }
    }
    ranges
}

/// The ranges of a block such as `IsGreek`. .NET's blocks are parts of the
/// Basic Multilingual Plane.
pub(crate) fn block_ranges(name: &str) -> Option<Vec<(u32, u32)>> {
    let index = BLOCKS.binary_search_by(|(block, _)| (*block).cmp(name)).ok()?;
    let bounds = BLOCKS[index].1;
    Some(
        bounds
            .chunks(2)
            .map(|pair| (u32::from(pair[0]), pair.get(1).map_or(0xFFFF, |&end| u32::from(end) - 1)))
            .collect(),
    )
}

/// `char.IsWhiteSpace`, which is `\s`.
pub(crate) const SPACE_RANGES: [(u32, u32); 10] = [
    (0x9, 0xD),
    (0x20, 0x20),
    (0x85, 0x85),
    (0xA0, 0xA0),
    (0x1680, 0x1680),
    (0x2000, 0x200A),
    (0x2028, 0x2029),
    (0x202F, 0x202F),
    (0x205F, 0x205F),
    (0x3000, 0x3000),
];

/// The other characters equal to one of `first..=last` when case is ignored,
/// by the rules of the invariant culture. In order of the characters they
/// belong to.
pub(crate) fn case_equivalences(first: u32, last: u32) -> impl Iterator<Item = u32> {
    let start = CASE_EQUIVALENCES.partition_point(|&(c, _)| u32::from(c) < first);
    CASE_EQUIVALENCES[start..]
        .iter()
        .take_while(move |&&(c, _)| u32::from(c) <= last)
        .map(|&(_, equivalent)| u32::from(equivalent))
}

/// Whether two characters are equal when case is ignored.
pub(crate) fn equals_ignore_case(a: u32, b: u32) -> bool {
    a == b || case_equivalences(a, a).any(|equivalent| equivalent == b)
}
