//! Character classes: [`ClassBuilder`] collects what the parser reads and
//! resolves it to a [`CharSet`], a fast membership test.

use std::fmt;
use std::sync::{Arc, OnceLock};

use crate::node::Atom;
use crate::unicode::{
    CASED_LETTERS, CategoryMask, DIGITS, MAX_CHAR, SPACE_RANGES, WORD, block_ranges, case_equivalences,
    category_from_name, category_ranges,
};

type Range = (u32, u32);

/// A fixed set of characters. Code points are `u32` because a pattern can
/// name surrogates, which no text contains.
pub(crate) struct CharSet {
    ascii: u128,
    /// Sorted, not touching.
    ranges: Box<[Range]>,
    /// One bit for each character up to U+FFFF, for sets with many ranges.
    bitmap: Option<Box<[u64]>>,
}

/// From how many ranges a set gets a bitmap.
const BITMAP_THRESHOLD: usize = 8;

impl CharSet {
    /// `ranges` in any order.
    fn from_ranges(ranges: Vec<Range>) -> Self {
        let ranges = normalize(ranges);
        let mut ascii = 0u128;
        for &(first, last) in ranges.iter().take_while(|range| range.0 < 128) {
            for c in first..=last.min(127) {
                ascii |= 1 << c;
            }
        }
        let bitmap = (ranges.len() >= BITMAP_THRESHOLD).then(|| {
            let mut words = vec![0u64; 0x1_0000 / 64].into_boxed_slice();
            for &(first, last) in ranges.iter().take_while(|range| range.0 < 0x1_0000) {
                let last = last.min(0xFFFF);
                for (word, bits) in words.iter_mut().enumerate().take(last as usize / 64 + 1).skip(first as usize / 64)
                {
                    let base = word as u32 * 64;
                    let low = first.saturating_sub(base);
                    let high = (last - base).min(63);
                    *bits |= (u64::MAX << low) & (u64::MAX >> (63 - high));
                }
            }
            words
        });
        Self { ascii, ranges: ranges.into_boxed_slice(), bitmap }
    }

    /// Every character.
    pub fn any() -> Self {
        Self::from_ranges(vec![(0, MAX_CHAR)])
    }

    /// The set of `chars`.
    pub fn from_chars(chars: impl IntoIterator<Item = u32>) -> Self {
        Self::from_ranges(chars.into_iter().map(|c| (c, c)).collect())
    }

    /// The characters any of `atoms` matches.
    pub fn union<'a>(atoms: impl Iterator<Item = &'a Atom>) -> Self {
        let mut ranges = Vec::new();
        for atom in atoms {
            match atom {
                Atom::One(c) => ranges.push((*c, *c)),
                Atom::NotOne(c) => ranges.extend(complement(&[(*c, *c)])),
                Atom::Set(set) => ranges.extend_from_slice(set.ranges()),
            }
        }
        Self::from_ranges(ranges)
    }

    #[inline]
    pub fn contains_ascii(&self, byte: u8) -> bool {
        self.ascii >> byte & 1 != 0
    }

    #[inline]
    pub fn contains(&self, c: u32) -> bool {
        if c < 128 {
            return self.contains_ascii(c as u8);
        }
        match &self.bitmap {
            Some(bitmap) if c < 0x1_0000 => bitmap[c as usize / 64] >> (c % 64) & 1 != 0,
            _ => {
                let index = self.ranges.partition_point(|range| range.1 < c);
                self.ranges.get(index).is_some_and(|range| range.0 <= c)
            }
        }
    }

    pub fn ranges(&self) -> &[Range] {
        &self.ranges
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Whether every character is in the set.
    pub fn is_any(&self) -> bool {
        *self.ranges == [(0, MAX_CHAR)]
    }

    /// The only character in the set.
    pub fn single(&self) -> Option<u32> {
        match *self.ranges {
            [(first, last)] if first == last => Some(first),
            _ => None,
        }
    }

    /// The only character not in the set.
    pub fn single_missing(&self) -> Option<u32> {
        match *self.ranges {
            [(0, last), (first, MAX_CHAR)] if last + 2 == first => Some(last + 1),
            [(1, MAX_CHAR)] => Some(0),
            _ => None,
        }
    }

    /// The characters, when there are at most `limit`.
    pub fn chars(&self, limit: u32) -> Option<Vec<u32>> {
        let mut count = 0;
        for &(first, last) in &self.ranges {
            count += last - first + 1;
            if count > limit {
                return None;
            }
        }
        Some(self.ranges.iter().flat_map(|&(first, last)| first..=last).collect())
    }

    pub fn overlaps(&self, other: &CharSet) -> bool {
        let (mut a, mut b) = (0, 0);
        while let (Some(x), Some(y)) = (self.ranges.get(a), other.ranges.get(b)) {
            if x.1 < y.0 {
                a += 1;
            } else if y.1 < x.0 {
                b += 1;
            } else {
                return true;
            }
        }
        false
    }

    pub fn is_subset_of(&self, other: &CharSet) -> bool {
        self.ranges.iter().all(|range| {
            let index = other.ranges.partition_point(|candidate| candidate.1 < range.0);
            other.ranges.get(index).is_some_and(|candidate| candidate.0 <= range.0 && range.1 <= candidate.1)
        })
    }
}

impl PartialEq for CharSet {
    fn eq(&self, other: &Self) -> bool {
        self.ranges == other.ranges
    }
}

impl fmt::Debug for CharSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.ranges.iter().take(8).map(|range| format!("{:x}-{:x}", range.0, range.1))).finish()
    }
}

/// Sorts ranges and joins the ones that touch.
fn normalize(mut ranges: Vec<Range>) -> Vec<Range> {
    ranges.sort_unstable();
    let mut joined: Vec<Range> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match joined.last_mut() {
            Some(previous) if range.0 <= previous.1.saturating_add(1) => previous.1 = previous.1.max(range.1),
            _ => joined.push(range),
        }
    }
    joined
}

/// The characters not in `ranges`, which are normalized.
fn complement(ranges: &[Range]) -> Vec<Range> {
    let mut result = Vec::with_capacity(ranges.len() + 1);
    let mut next = 0;
    for &(first, last) in ranges {
        if first > next {
            result.push((next, first - 1));
        }
        next = last + 1;
    }
    if next <= MAX_CHAR {
        result.push((next, MAX_CHAR));
    }
    result
}

const ECMA_WORD: [Range; 5] = [(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A), (0x130, 0x130)];
const ECMA_SPACE: [Range; 2] = [(0x9, 0xD), (0x20, 0x20)];
const ECMA_DIGIT: [Range; 1] = [(0x30, 0x39)];

/// `\w`, `\d` or `\s`, or its negation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shorthand {
    Word,
    Digit,
    Space,
}

impl Shorthand {
    /// The set, computed once for the process: it has hundreds of ranges.
    pub fn set(self, ecma: bool, negate: bool) -> Arc<CharSet> {
        static SETS: [OnceLock<Arc<CharSet>>; 12] = [const { OnceLock::new() }; 12];
        let slot = &SETS[self as usize * 4 + usize::from(ecma) * 2 + usize::from(negate)];
        slot.get_or_init(|| {
            let ranges = match (self, ecma) {
                (Self::Word, true) => ECMA_WORD.to_vec(),
                (Self::Digit, true) => ECMA_DIGIT.to_vec(),
                (Self::Space, true) => ECMA_SPACE.to_vec(),
                (Self::Word, false) => category_ranges(WORD),
                (Self::Digit, false) => category_ranges(DIGITS),
                (Self::Space, false) => SPACE_RANGES.to_vec(),
            };
            Arc::new(CharSet::from_ranges(if negate { complement(&ranges) } else { ranges }))
        })
        .clone()
    }
}

/// The characters `\b` looks for: `\w` and the zero-width joiners.
/// Also what a group name may contain.
pub(crate) fn boundary_word_chars() -> &'static CharSet {
    static SET: OnceLock<CharSet> = OnceLock::new();
    SET.get_or_init(|| {
        let mut ranges = category_ranges(WORD);
        ranges.push((0x200C, 0x200D));
        CharSet::from_ranges(ranges)
    })
}

/// What a `[...]` or `\p{...}` contains, as the parser reads it.
#[derive(Default)]
pub(crate) struct ClassBuilder {
    /// Written as characters and ranges: these follow `IgnoreCase`.
    ranges: Vec<Range>,
    /// From `\w`, `\p{L}` and the like: these don't.
    fixed: Vec<Range>,
    negate: bool,
    subtraction: Option<CharSet>,
}

impl ClassBuilder {
    pub fn negate(&mut self) {
        self.negate = true;
    }

    pub fn add_range(&mut self, first: u32, last: u32) {
        self.ranges.push((first, last));
    }

    pub fn add_shorthand(&mut self, class: Shorthand, ecma: bool, negate: bool) {
        let set = class.set(ecma, negate);
        // The ECMAScript classes are ranges in .NET: `[\w]` under
        // `IgnoreCase` also gets the Kelvin sign, which equals `k`.
        let target = if ecma { &mut self.ranges } else { &mut self.fixed };
        target.extend_from_slice(set.ranges());
    }

    /// `\p{name}`, or `\P{name}` when `negate`. False if there is no such
    /// name.
    pub fn add_property(&mut self, name: &str, negate: bool, ignore_case: bool) -> bool {
        let invert = |ranges: Vec<Range>| if negate { complement(&ranges) } else { ranges };
        if let Some(category) = category_from_name(name) {
            let category: CategoryMask =
                if ignore_case && category & !CASED_LETTERS == 0 { CASED_LETTERS } else { category };
            self.fixed.extend(invert(category_ranges(category)));
        } else if let Some(ranges) = block_ranges(name) {
            self.ranges.extend(invert(ranges));
        } else {
            return false;
        }
        true
    }

    pub fn subtract(&mut self, set: CharSet) {
        self.subtraction = Some(set);
    }

    /// Adds the other case of every character written in the class.
    pub fn add_case_equivalences(&mut self) {
        for index in 0..self.ranges.len() {
            let (first, last) = self.ranges[index];
            self.ranges.extend(case_equivalences(first, last).map(|c| (c, c)));
        }
    }

    pub fn build(mut self) -> CharSet {
        self.ranges.append(&mut self.fixed);
        let mut ranges = normalize(self.ranges);
        if self.negate {
            ranges = complement(&ranges);
        }
        if let Some(subtraction) = &self.subtraction {
            // a - b is not (not a or b).
            let mut rest = complement(&ranges);
            rest.extend_from_slice(subtraction.ranges());
            ranges = complement(&normalize(rest));
        }
        CharSet::from_ranges(ranges)
    }
}
