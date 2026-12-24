//! `System.Text.RegularExpressions` for rustnet: [`Regex`], [`Match`],
//! [`Group`], [`Capture`] and [`RegexOptions`], with .NET's pattern syntax
//! and results.
//!
//! The parser and the backtracking matcher are ported from .NET, and tested
//! against it. So everything a .NET pattern can say works here, including
//! what other Rust crates leave out: lookbehind of any length,
//! backreferences, atomic groups, conditionals, balancing groups, every
//! capture of a repeated group, character class subtraction and
//! right-to-left matching.
//!
//! ```
//! use rustnet_text_regular_expressions::{Regex, RegexOptions};
//!
//! let regex = Regex::new(r"(?<year>\d{4})-(?<month>\d{2})")?;
//! let m = regex.match_("Released 2026-12, updated 2027-01")?;
//! assert!(m.success());
//! assert_eq!(m.value(), "2026-12");
//! assert_eq!(m.groups()["year"].value(), "2026");
//! assert_eq!(m.groups()[2].value(), "12");
//! assert_eq!(m.next_match()?.value(), "2027-01");
//!
//! assert_eq!(regex.replace("2026-12", "${month}/${year}")?, "12/2026");
//! assert_eq!(Regex::new(r"\s*,\s*")?.split("a , b,c")?, ["a", "b", "c"]);
//!
//! // Every capture of a repeated group, not only the last one.
//! let words = Regex::new(r"(?:(\w+)\s?)+")?.match_("one two three")?;
//! let captured: Vec<_> = words.groups()[1].captures().iter().map(|c| c.value()).collect();
//! assert_eq!(captured, ["one", "two", "three"]);
//!
//! // The static methods keep the last patterns they used.
//! assert!(Regex::is_match_pattern_options("HELLO", "^hello$", RegexOptions::IGNORE_CASE)?);
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! # Method names
//!
//! `Match` is `match_`, as `match` is a Rust keyword. Overloads have
//! suffixes:
//!
//! | .NET | rustnet |
//! |---|---|
//! | `new Regex(pattern, options, timeout)` | [`Regex::with_timeout`] |
//! | `regex.Match(input, startat)` | [`regex.match_at(input, startat)`](Regex::match_at) |
//! | `regex.Match(input, beginning, length)` | [`Regex::match_range`] |
//! | `regex.Replace(input, m => ...)` | [`regex.replace_with(input, \|m\| ...)`](Regex::replace_with) |
//! | `regex.Replace(input, replacement, count)` | [`Regex::replace_count`] |
//! | `Regex.IsMatch(input, pattern)` | [`Regex::is_match_pattern`] |
//! | `Regex.IsMatch(input, pattern, options)` | [`Regex::is_match_pattern_options`] |
//!
//! Matching returns a [`Result`](rustnet_system::Result) because it fails
//! with `RegexMatchTimeoutException` when the regex has a timeout and it
//! runs out.
//!
//! # Untrusted patterns
//!
//! Like .NET's, the matcher goes back and tries again, and for some patterns
//! that takes exponential time: `(a+)+b` against many `a`s. Give a regex that
//! comes from a user, or that runs on a user's text and nests quantifiers, a
//! timeout with [`Regex::with_timeout`]. Groups may nest 250 deep; a deeper
//! pattern is an error.
//!
//! # Differences from .NET
//!
//! * Text is UTF-8: [`index`](Match::index), [`length`](Match::length) and
//!   `startat` count bytes, as slices of a `str` do. A position inside a
//!   character fails with `ArgumentOutOfRangeException`.
//! * `.` and character classes match whole characters. In .NET an emoji is
//!   two `char`s, so `^.$` doesn't match one; here it does. `\w` and `\p{L}`
//!   know the letters beyond U+FFFF, and `\uD83D\uDE00` in a pattern is one
//!   character. A lone surrogate never matches.
//! * Case is ignored by the rules of the invariant culture.
//! * [`matches`](Regex::matches) finds every match before it returns, where
//!   .NET finds them as they are read. To stop early, use
//!   [`enumerate_matches`](Regex::enumerate_matches) or
//!   [`next_match`](Match::next_match).
//! * [`GroupCollection`] iterates over the groups that exist when a pattern
//!   skips group numbers, where .NET counts from 0 and yields empty groups.
//! * [`split`](Regex::split) includes what groups captured also when a pattern
//!   skips group numbers, where .NET takes the wrong groups. `\W+\B` and
//!   `(a*)+?` match what they should; the interpreter of .NET 10 gets some
//!   such patterns wrong.
//! * `RegexOptions.NonBacktracking` is not supported yet.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod cache;
mod char_set;
mod error;
mod literals;
mod match_;
mod matcher;
mod node;
mod optimize;
mod options;
mod parser;
mod program;
mod regex;
mod replacement;
mod search;
mod text;
mod unicode;

pub use error::{RegexExceptionExt, RegexParseError};
pub use match_::{Capture, CaptureCollection, Group, GroupCollection, Match, MatchCollection, ValueMatch};
pub use options::RegexOptions;
pub use regex::{Regex, ValueMatches, ValueSplits};

#[cfg(test)]
mod tests;
