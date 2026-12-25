use std::borrow::Cow;
use std::fmt;
use std::ops::{ControlFlow, Range};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};

use crate::error::timeout_exception;
use crate::match_::Found;
use crate::matcher::Runner;
use crate::parser::{self, Groups};
use crate::program::{Program, compile};
use crate::replacement::Replacement;
use crate::search::Search;
use crate::text::{next_position, previous_position};
use crate::{Match, MatchCollection, RegexOptions, ValueMatch, cache, optimize};

/// `System.Text.RegularExpressions.Regex`: a regular expression, ready to
/// match.
///
/// Creating one takes much longer than using it, so keep it: in a field, or
/// in a `static` with [`LazyLock`](std::sync::LazyLock), which is what
/// `[GeneratedRegex]` is for in .NET. Cloning is cheap, and threads can share
/// one.
///
/// ```
/// use std::sync::LazyLock;
/// use rustnet_text_regular_expressions::Regex;
///
/// static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\w+\b").unwrap());
///
/// assert_eq!(WORD.count("The quick brown fox")?, 4);
/// let shout = WORD.replace_with("hi there", |m| m.value().to_uppercase())?;
/// assert_eq!(shout, "HI THERE");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone)]
pub struct Regex(Arc<Inner>);

struct Inner {
    pattern: String,
    options: RegexOptions,
    timeout: TimeSpan,
    groups: Groups,
    program: Program,
    search: Search,
    /// The memory of the last match, for the next one.
    runner: Mutex<Option<Box<Runner>>>,
    /// The last replacement pattern used.
    replacement: Mutex<Option<Arc<Replacement>>>,
}

const BAD_START: &str = "Start index cannot be less than 0 or greater than input length.";
const BAD_LENGTH: &str = "Length cannot be less than 0 or exceed input length.";
const BAD_COUNT: &str = "Count cannot be less than -1.";
const INSIDE_CHARACTER: &str = "Index is inside a character.";

impl Regex {
    /// `Regex.InfiniteMatchTimeout`: no limit, the default.
    pub const INFINITE_MATCH_TIMEOUT: TimeSpan = TimeSpan::from_ticks(-TimeSpan::TICKS_PER_MILLISECOND);

    /// `new Regex(pattern)`. An invalid pattern fails with
    /// `RegexParseException`; see
    /// [`RegexExceptionExt`](crate::RegexExceptionExt).
    pub fn new(pattern: &str) -> Result<Self> {
        Self::with_options(pattern, RegexOptions::NONE)
    }

    /// `new Regex(pattern, options)`. Fails with
    /// `ArgumentOutOfRangeException` for options that can't be combined.
    pub fn with_options(pattern: &str, options: RegexOptions) -> Result<Self> {
        Self::with_timeout(pattern, options, Self::INFINITE_MATCH_TIMEOUT)
    }

    /// `new Regex(pattern, options, matchTimeout)`: a match that takes longer
    /// than `match_timeout` fails with `RegexMatchTimeoutException`. The
    /// timeout has to be positive, up to `i32::MAX` milliseconds. On
    /// `wasm32-unknown-unknown`, which has no clock, any timeout fails with
    /// `PlatformNotSupportedException`.
    ///
    /// ```
    /// use rustnet_system::{ExceptionKind, TimeSpan};
    /// use rustnet_text_regular_expressions::{Regex, RegexOptions};
    ///
    /// let regex = Regex::with_timeout("(a+)+b", RegexOptions::NONE, TimeSpan::from_milliseconds(20.0)?)?;
    /// let error = regex.is_match(&"a".repeat(100)).unwrap_err();
    /// assert!(error.is(&ExceptionKind::RegexMatchTimeoutException));
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn with_timeout(pattern: &str, options: RegexOptions, match_timeout: TimeSpan) -> Result<Self> {
        const MAX_TIMEOUT: i64 = (i32::MAX as i64 - 1) * TimeSpan::TICKS_PER_MILLISECOND;
        const OUT_OF_RANGE: &str = "Specified argument was out of the range of valid values.";
        if !options.is_valid() {
            return Err(Exception::argument_out_of_range("options", OUT_OF_RANGE));
        }
        if match_timeout != Self::INFINITE_MATCH_TIMEOUT && !(1..=MAX_TIMEOUT).contains(&match_timeout.ticks()) {
            return Err(Exception::argument_out_of_range("matchTimeout", OUT_OF_RANGE));
        }
        if options.has_flag(RegexOptions::NON_BACKTRACKING) {
            return Err(Exception::not_supported("RegexOptions.NonBacktracking is not supported yet."));
        }

        // There is no clock.
        if cfg!(all(target_family = "wasm", target_os = "unknown")) && match_timeout != Self::INFINITE_MATCH_TIMEOUT {
            return Err(Exception::with_default_message(ExceptionKind::PlatformNotSupportedException));
        }

        let rtl = options.has_flag(RegexOptions::RIGHT_TO_LEFT);
        let mut tree = parser::parse(pattern, options)?;
        optimize::make_loops_atomic(&mut tree.root);
        let search = Search::new(&tree.root, rtl);
        let uses_groups = optimize::uses_groups(&tree.root);
        optimize::skip_leading_loop(&mut tree.root, uses_groups);
        let program = compile(&tree.root, options.has_flag(RegexOptions::ECMA_SCRIPT));
        Ok(Self(Arc::new(Inner {
            pattern: pattern.to_owned(),
            options,
            timeout: match_timeout,
            groups: tree.groups,
            program,
            search,
            runner: Mutex::new(None),
            replacement: Mutex::new(None),
        })))
    }

    /// `Options`
    pub fn options(&self) -> RegexOptions {
        self.0.options
    }

    /// `RightToLeft`
    pub fn right_to_left(&self) -> bool {
        self.0.options.has_flag(RegexOptions::RIGHT_TO_LEFT)
    }

    /// `MatchTimeout`: [`INFINITE_MATCH_TIMEOUT`](Self::INFINITE_MATCH_TIMEOUT)
    /// if there is none.
    pub fn match_timeout(&self) -> TimeSpan {
        self.0.timeout
    }

    /// `GetGroupNames()`: in order of their numbers. An unnamed group has its
    /// number as its name.
    pub fn get_group_names(&self) -> Vec<String> {
        self.0.groups.names.iter().map(|name| name.to_string()).collect()
    }

    /// `GetGroupNumbers()`
    pub fn get_group_numbers(&self) -> Vec<i32> {
        self.0.groups.numbers.clone()
    }

    /// `GroupNameFromNumber(i)`: empty if there is no such group.
    pub fn group_name_from_number(&self, number: i32) -> &str {
        self.0.groups.slot_of_number(number).map_or("", |slot| &self.0.groups.names[slot])
    }

    /// `GroupNumberFromName(name)`: -1 if there is no such group.
    pub fn group_number_from_name(&self, name: &str) -> i32 {
        self.0.groups.slot_of_name(name).map_or(-1, |slot| self.0.groups.numbers[slot])
    }

    /// `Regex.Escape(str)`: a pattern that matches `text` itself.
    ///
    /// ```
    /// use rustnet_text_regular_expressions::Regex;
    ///
    /// assert_eq!(Regex::escape("1 + 1 = 2?"), r"1\ \+\ 1\ =\ 2\?");
    /// ```
    pub fn escape(text: &str) -> String {
        parser::escape(text)
    }

    /// `Regex.Unescape(str)`: replaces the escapes in `text` with what they
    /// stand for.
    pub fn unescape(text: &str) -> Result<String> {
        parser::unescape(text)
    }

    /// `Regex.CacheSize`: how many patterns the static methods keep. 15 by
    /// default.
    pub fn cache_size() -> usize {
        cache::size()
    }

    /// `Regex.CacheSize = size`
    pub fn set_cache_size(size: usize) {
        cache::set_size(size);
    }

    /// `IsMatch(input)`: whether the pattern matches anywhere in `input`.
    pub fn is_match(&self, input: &str) -> Result<bool> {
        self.is_match_at(input, self.default_start(input))
    }

    /// `IsMatch(input, startat)`: looks from `startat` on.
    pub fn is_match_at(&self, input: &str, startat: usize) -> Result<bool> {
        check_start(input, startat)?;
        let mut runner = self.rent();
        let matched = self.scan(&mut runner, input, startat, startat, self.deadline())?;
        self.give_back(runner);
        Ok(matched)
    }

    /// `Match(input)`: the first match. If there is none,
    /// [`success`](Match::success) is false.
    pub fn match_<'t>(&self, input: &'t str) -> Result<Match<'t>> {
        self.match_at(input, self.default_start(input))
    }

    /// `Match(input, startat)`: the first match from `startat` on. Unlike
    /// with a slice of `input`, `^`, `\b` and lookbehind see the text before
    /// `startat`, and `\G` matches there.
    pub fn match_at<'t>(&self, input: &'t str, startat: usize) -> Result<Match<'t>> {
        check_start(input, startat)?;
        self.run_single(input, 0..input.len(), startat, false)
    }

    /// `Match(input, beginning, length)`: the first match in a part of
    /// `input`, as if there were nothing around it. [`index`](Match::index)
    /// still counts from the start of `input`.
    pub fn match_range<'t>(&self, input: &'t str, beginning: usize, length: usize) -> Result<Match<'t>> {
        check_start(input, beginning)?;
        let end = beginning.checked_add(length).filter(|&end| end <= input.len());
        let Some(end) = end else {
            return Err(Exception::argument_out_of_range("length", BAD_LENGTH));
        };
        if !input.is_char_boundary(end) {
            return Err(Exception::argument_out_of_range("length", INSIDE_CHARACTER));
        }
        let startat = if self.right_to_left() { end } else { beginning };
        self.run_single(input, beginning..end, startat, false)
    }

    /// `Matches(input)`: every match, none overlapping another.
    pub fn matches<'t>(&self, input: &'t str) -> Result<MatchCollection<'t>> {
        self.matches_at(input, self.default_start(input))
    }

    /// `Matches(input, startat)`: every match from `startat` on.
    pub fn matches_at<'t>(&self, input: &'t str, startat: usize) -> Result<MatchCollection<'t>> {
        let mut matches = Vec::new();
        self.for_each_match(input, startat, true, |runner| {
            matches.push(self.to_match(runner, input, 0..input.len()));
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(MatchCollection(matches))
    }

    /// `EnumerateMatches(input)`: finds the matches one by one, and only
    /// where they are. The fastest way to go over them.
    ///
    /// ```
    /// use rustnet_text_regular_expressions::Regex;
    ///
    /// let text = "10 20 30";
    /// for m in Regex::new(r"\d+")?.enumerate_matches(text) {
    ///     let m = m?;
    ///     println!("{} at {}", &text[m.index()..m.index() + m.length()], m.index());
    /// }
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn enumerate_matches<'r, 't>(&'r self, input: &'t str) -> ValueMatches<'r, 't> {
        let start = self.default_start(input);
        ValueMatches { regex: self, input, start, after_empty: false, done: false }
    }

    /// `EnumerateMatches(input, startat)`
    pub fn enumerate_matches_at<'r, 't>(&'r self, input: &'t str, startat: usize) -> Result<ValueMatches<'r, 't>> {
        check_start(input, startat)?;
        Ok(ValueMatches { regex: self, input, start: startat, after_empty: false, done: false })
    }

    /// `Count(input)`: how many matches there are.
    pub fn count(&self, input: &str) -> Result<usize> {
        self.count_at(input, self.default_start(input))
    }

    /// `Count(input, startat)`
    pub fn count_at(&self, input: &str, startat: usize) -> Result<usize> {
        let mut count = 0;
        self.for_each_match(input, startat, false, |_| {
            count += 1;
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(count)
    }

    /// `Replace(input, replacement)`: replaces every match. In
    /// `replacement`, `$1` and `${name}` stand for groups, `$&` for the
    /// match, `` $` `` and `$'` for the text before and after it, `$+` for
    /// the last group, `$_` for the whole input and `$$` for a dollar sign.
    ///
    /// Borrows `input` if nothing matches.
    ///
    /// ```
    /// use rustnet_text_regular_expressions::Regex;
    ///
    /// let regex = Regex::new(r"(\w+) (\w+)")?;
    /// assert_eq!(regex.replace("Ada Lovelace", "$2, $1")?, "Lovelace, Ada");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn replace<'t>(&self, input: &'t str, replacement: &str) -> Result<Cow<'t, str>> {
        self.replace_count(input, replacement, -1)
    }

    /// `Replace(input, replacement, count)`: replaces at most `count`
    /// matches, or all for -1.
    pub fn replace_count<'t>(&self, input: &'t str, replacement: &str, count: i32) -> Result<Cow<'t, str>> {
        self.replace_count_at(input, replacement, count, self.default_start(input))
    }

    /// `Replace(input, replacement, count, startat)`
    pub fn replace_count_at<'t>(
        &self,
        input: &'t str,
        replacement: &str,
        count: i32,
        startat: usize,
    ) -> Result<Cow<'t, str>> {
        let replacement = self.parse_replacement(replacement)?;
        self.replace_each(input, count, startat, |runner, result| {
            replacement.append(result, input, 0..input.len(), |slot| runner.captures(slot).next_back());
            Ok(())
        })
    }

    /// `Replace(input, evaluator)`: replaces every match with what
    /// `evaluator` returns for it.
    ///
    /// ```
    /// use rustnet_text_regular_expressions::Regex;
    ///
    /// let doubled = Regex::new(r"\d+")?.replace_with("3 apples, 10 pears", |m| {
    ///     (m.value().parse::<i32>().unwrap() * 2).to_string()
    /// })?;
    /// assert_eq!(doubled, "6 apples, 20 pears");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn replace_with<'t, S: AsRef<str>>(
        &self,
        input: &'t str,
        evaluator: impl FnMut(&Match<'t>) -> S,
    ) -> Result<Cow<'t, str>> {
        self.replace_with_count(input, evaluator, -1)
    }

    /// `Replace(input, evaluator, count)`: replaces at most `count` matches,
    /// or all for -1.
    pub fn replace_with_count<'t, S: AsRef<str>>(
        &self,
        input: &'t str,
        evaluator: impl FnMut(&Match<'t>) -> S,
        count: i32,
    ) -> Result<Cow<'t, str>> {
        self.replace_with_count_at(input, evaluator, count, self.default_start(input))
    }

    /// `Replace(input, evaluator, count, startat)`
    pub fn replace_with_count_at<'t, S: AsRef<str>>(
        &self,
        input: &'t str,
        mut evaluator: impl FnMut(&Match<'t>) -> S,
        count: i32,
        startat: usize,
    ) -> Result<Cow<'t, str>> {
        self.replace_each(input, count, startat, |runner, result| {
            let m = self.to_match(runner, input, 0..input.len());
            result.push_str(evaluator(&m).as_ref());
            Ok(())
        })
    }

    /// `Split(input)`: the text between the matches. What the groups of the
    /// pattern captured is in the result too; to leave it out, use `(?:...)`
    /// or [`enumerate_splits`](Self::enumerate_splits).
    ///
    /// ```
    /// use rustnet_text_regular_expressions::Regex;
    ///
    /// assert_eq!(Regex::new("-")?.split("a-b-c")?, ["a", "b", "c"]);
    /// assert_eq!(Regex::new("(-)")?.split("a-b-c")?, ["a", "-", "b", "-", "c"]);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn split<'t>(&self, input: &'t str) -> Result<Vec<&'t str>> {
        self.split_count(input, 0)
    }

    /// `Split(input, count)`: at most `count` pieces, the last with the rest
    /// of the text. 0 for no limit.
    pub fn split_count<'t>(&self, input: &'t str, count: i32) -> Result<Vec<&'t str>> {
        self.split_count_at(input, count, self.default_start(input))
    }

    /// `Split(input, count, startat)`: only splits from `startat` on.
    pub fn split_count_at<'t>(&self, input: &'t str, count: i32, startat: usize) -> Result<Vec<&'t str>> {
        if count < 0 {
            return Err(Exception::argument_out_of_range("count", BAD_COUNT));
        }
        check_start(input, startat)?;
        if count == 1 {
            return Ok(vec![input]);
        }
        let rtl = self.right_to_left();
        let mut pieces = Vec::new();
        let mut previous = if rtl { input.len() } else { 0 };
        let mut left = count - 1;
        self.for_each_match(input, startat, false, |runner| {
            let (index, length) = runner.bounds();
            pieces.push(if rtl { &input[index + length..previous] } else { &input[previous..index] });
            previous = if rtl { index } else { index + length };
            for slot in 1..self.0.groups.count() {
                if let Some((index, length)) = runner.captures(slot).next_back() {
                    pieces.push(&input[index..index + length]);
                }
            }
            left -= 1;
            Ok(if left == 0 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) })
        })?;
        pieces.push(if rtl { &input[..previous] } else { &input[previous..] });
        if rtl {
            pieces.reverse();
        }
        Ok(pieces)
    }

    /// `EnumerateSplits(input)`: finds the pieces of [`split`](Self::split)
    /// one by one, without the groups. From the end of the text to its
    /// beginning with `RightToLeft`.
    pub fn enumerate_splits<'r, 't>(&'r self, input: &'t str) -> ValueSplits<'r, 't> {
        let previous = self.default_start(input);
        ValueSplits { matches: self.enumerate_matches(input), previous, left: usize::MAX }
    }

    /// `EnumerateSplits(input, count)`: at most `count` pieces. 0 for no
    /// limit.
    pub fn enumerate_splits_count<'r, 't>(&'r self, input: &'t str, count: usize) -> ValueSplits<'r, 't> {
        ValueSplits { left: if count == 0 { usize::MAX } else { count }, ..self.enumerate_splits(input) }
    }

    /// `Regex.IsMatch(input, pattern)`
    pub fn is_match_pattern(input: &str, pattern: &str) -> Result<bool> {
        Self::is_match_pattern_options(input, pattern, RegexOptions::NONE)
    }

    /// `Regex.IsMatch(input, pattern, options)`
    pub fn is_match_pattern_options(input: &str, pattern: &str, options: RegexOptions) -> Result<bool> {
        cache::get_or_add(pattern, options)?.is_match(input)
    }

    /// `Regex.Match(input, pattern)`
    pub fn match_pattern<'t>(input: &'t str, pattern: &str) -> Result<Match<'t>> {
        Self::match_pattern_options(input, pattern, RegexOptions::NONE)
    }

    /// `Regex.Match(input, pattern, options)`
    pub fn match_pattern_options<'t>(input: &'t str, pattern: &str, options: RegexOptions) -> Result<Match<'t>> {
        cache::get_or_add(pattern, options)?.match_(input)
    }

    /// `Regex.Matches(input, pattern)`
    pub fn matches_pattern<'t>(input: &'t str, pattern: &str) -> Result<MatchCollection<'t>> {
        Self::matches_pattern_options(input, pattern, RegexOptions::NONE)
    }

    /// `Regex.Matches(input, pattern, options)`
    pub fn matches_pattern_options<'t>(
        input: &'t str,
        pattern: &str,
        options: RegexOptions,
    ) -> Result<MatchCollection<'t>> {
        cache::get_or_add(pattern, options)?.matches(input)
    }

    /// `Regex.Count(input, pattern)`
    pub fn count_pattern(input: &str, pattern: &str) -> Result<usize> {
        Self::count_pattern_options(input, pattern, RegexOptions::NONE)
    }

    /// `Regex.Count(input, pattern, options)`
    pub fn count_pattern_options(input: &str, pattern: &str, options: RegexOptions) -> Result<usize> {
        cache::get_or_add(pattern, options)?.count(input)
    }

    /// `Regex.Replace(input, pattern, replacement)`
    pub fn replace_pattern<'t>(input: &'t str, pattern: &str, replacement: &str) -> Result<Cow<'t, str>> {
        Self::replace_pattern_options(input, pattern, replacement, RegexOptions::NONE)
    }

    /// `Regex.Replace(input, pattern, replacement, options)`
    pub fn replace_pattern_options<'t>(
        input: &'t str,
        pattern: &str,
        replacement: &str,
        options: RegexOptions,
    ) -> Result<Cow<'t, str>> {
        cache::get_or_add(pattern, options)?.replace(input, replacement)
    }

    /// `Regex.Replace(input, pattern, evaluator)`
    pub fn replace_pattern_with<'t, S: AsRef<str>>(
        input: &'t str,
        pattern: &str,
        evaluator: impl FnMut(&Match<'t>) -> S,
    ) -> Result<Cow<'t, str>> {
        Self::replace_pattern_with_options(input, pattern, evaluator, RegexOptions::NONE)
    }

    /// `Regex.Replace(input, pattern, evaluator, options)`
    pub fn replace_pattern_with_options<'t, S: AsRef<str>>(
        input: &'t str,
        pattern: &str,
        evaluator: impl FnMut(&Match<'t>) -> S,
        options: RegexOptions,
    ) -> Result<Cow<'t, str>> {
        cache::get_or_add(pattern, options)?.replace_with(input, evaluator)
    }

    /// `Regex.Split(input, pattern)`
    pub fn split_pattern<'t>(input: &'t str, pattern: &str) -> Result<Vec<&'t str>> {
        Self::split_pattern_options(input, pattern, RegexOptions::NONE)
    }

    /// `Regex.Split(input, pattern, options)`
    pub fn split_pattern_options<'t>(input: &'t str, pattern: &str, options: RegexOptions) -> Result<Vec<&'t str>> {
        cache::get_or_add(pattern, options)?.split(input)
    }

    pub(crate) fn groups(&self) -> &Groups {
        &self.0.groups
    }

    /// Where a search begins unless the caller says so.
    fn default_start(&self, input: &str) -> usize {
        if self.right_to_left() { input.len() } else { 0 }
    }

    fn deadline(&self) -> Option<Instant> {
        if self.0.timeout == Self::INFINITE_MATCH_TIMEOUT {
            return None;
        }
        // Positive, as the constructor has checked.
        let ticks = self.0.timeout.ticks().unsigned_abs();
        Instant::now().checked_add(Duration::from_nanos(ticks.saturating_mul(100)))
    }

    /// The kept runner, or a new one if another thread or an outer call has
    /// it.
    fn rent(&self) -> Box<Runner> {
        self.0.runner.try_lock().ok().and_then(|mut runner| runner.take()).unwrap_or_default()
    }

    fn give_back(&self, mut runner: Box<Runner>) {
        runner.shrink();
        if let Ok(mut kept) = self.0.runner.try_lock() {
            *kept = Some(runner);
        }
    }

    /// Looks for a match from `pos` on.
    fn scan(
        &self,
        runner: &mut Runner,
        text: &str,
        pos: usize,
        start: usize,
        deadline: Option<Instant>,
    ) -> Result<bool> {
        let inner = &*self.0;
        runner
            .run(&inner.program, &inner.search, text, pos, start, self.right_to_left(), inner.groups.count(), deadline)
            .map_err(|_| timeout_exception(&inner.pattern, inner.timeout))
    }

    /// Where to look for the match after an empty one at `pos`: one
    /// character further. `None` at the end of the text.
    fn after_empty(&self, text: &str, pos: usize) -> Option<usize> {
        if self.right_to_left() {
            (pos > 0).then(|| previous_position(text.as_bytes(), pos))
        } else {
            (pos < text.len()).then(|| next_position(text.as_bytes(), pos))
        }
    }

    /// The first match in `bounds` from `startat` on. `after_empty` is
    /// whether the match before it was empty and ended there.
    pub(crate) fn run_single<'t>(
        &self,
        input: &'t str,
        bounds: Range<usize>,
        startat: usize,
        after_empty: bool,
    ) -> Result<Match<'t>> {
        let text = &input[bounds.clone()];
        let start = startat - bounds.start;
        let mut pos = start;
        if after_empty {
            match self.after_empty(text, start) {
                Some(next) => pos = next,
                None => return Ok(Match::empty()),
            }
        }
        let mut runner = self.rent();
        let matched = self.scan(&mut runner, text, pos, start, self.deadline())?;
        let result = if matched { self.to_match(&runner, input, bounds) } else { Match::empty() };
        self.give_back(runner);
        Ok(result)
    }

    /// The match `runner` has found in `bounds` of `input`.
    fn to_match<'t>(&self, runner: &Runner, input: &'t str, bounds: Range<usize>) -> Match<'t> {
        let (index, length) = runner.bounds();
        let mut spans = Vec::new();
        let mut ends = Vec::new();
        let groups = self.0.groups.count();
        if groups > 1 {
            spans.reserve_exact((1..groups).map(|slot| runner.captures(slot).len()).sum());
            ends.reserve_exact(groups - 1);
            for slot in 1..groups {
                spans.extend(runner.captures(slot).map(|(index, length)| (index + bounds.start, length)));
                ends.push(spans.len());
            }
        }
        Match::new(Found {
            regex: self.clone(),
            text: input,
            beginning: bounds.start,
            end: bounds.end,
            index: index + bounds.start,
            length,
            next: runner.end + bounds.start,
            spans,
            ends,
        })
    }

    /// Calls `action` after each match, with the runner that has it. The
    /// timeout is for all of them together, or for `each`.
    fn for_each_match(
        &self,
        input: &str,
        startat: usize,
        each: bool,
        mut action: impl FnMut(&Runner) -> Result<ControlFlow<()>>,
    ) -> Result<()> {
        check_start(input, startat)?;
        let mut runner = self.rent();
        let mut deadline = self.deadline();
        let mut start = startat;
        let mut pos = startat;
        while self.scan(&mut runner, input, pos, start, deadline)? {
            if action(&runner)?.is_break() {
                break;
            }
            start = runner.end;
            pos = start;
            if runner.bounds().1 == 0 {
                match self.after_empty(input, start) {
                    Some(next) => pos = next,
                    None => break,
                }
            }
            if each {
                deadline = self.deadline();
            }
        }
        self.give_back(runner);
        Ok(())
    }

    /// Replaces up to `count` matches with what `append` adds for each.
    fn replace_each<'t>(
        &self,
        input: &'t str,
        count: i32,
        startat: usize,
        mut append: impl FnMut(&Runner, &mut String) -> Result<()>,
    ) -> Result<Cow<'t, str>> {
        if count < -1 {
            return Err(Exception::argument_out_of_range("count", BAD_COUNT));
        }
        check_start(input, startat)?;
        if count == 0 {
            return Ok(Cow::Borrowed(input));
        }
        let mut left = count;
        let mut next = || {
            left = left.wrapping_sub(1);
            Ok(if left == 0 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) })
        };
        if !self.right_to_left() {
            let mut result = String::new();
            let mut previous = None;
            self.for_each_match(input, startat, false, |runner| {
                let (index, length) = runner.bounds();
                if previous.is_none() {
                    result.reserve(input.len());
                }
                result.push_str(&input[previous.unwrap_or(0)..index]);
                previous = Some(index + length);
                append(runner, &mut result)?;
                next()
            })?;
            let Some(previous) = previous else { return Ok(Cow::Borrowed(input)) };
            result.push_str(&input[previous..]);
            return Ok(Cow::Owned(result));
        }

        // From the end: each replacement, with where it goes.
        let mut replacements: Vec<(String, Range<usize>)> = Vec::new();
        self.for_each_match(input, startat, false, |runner| {
            let (index, length) = runner.bounds();
            let mut replacement = String::new();
            append(runner, &mut replacement)?;
            replacements.push((replacement, index..index + length));
            next()
        })?;
        if replacements.is_empty() {
            return Ok(Cow::Borrowed(input));
        }
        let mut result = String::with_capacity(input.len());
        let mut previous = 0;
        for (replacement, range) in replacements.iter().rev() {
            result.push_str(&input[previous..range.start]);
            result.push_str(replacement);
            previous = range.end;
        }
        result.push_str(&input[previous..]);
        Ok(Cow::Owned(result))
    }

    pub(crate) fn parse_replacement(&self, pattern: &str) -> Result<Arc<Replacement>> {
        if let Ok(kept) = self.0.replacement.try_lock() {
            if let Some(replacement) = kept.as_ref().filter(|replacement| replacement.pattern == pattern) {
                return Ok(replacement.clone());
            }
        }
        let replacement = Arc::new(Replacement::parse(pattern, &self.0.groups, self.0.options)?);
        if let Ok(mut kept) = self.0.replacement.try_lock() {
            *kept = Some(replacement.clone());
        }
        Ok(replacement)
    }
}

fn check_start(input: &str, startat: usize) -> Result<()> {
    if startat > input.len() {
        Err(Exception::argument_out_of_range("startat", BAD_START))
    } else if !input.is_char_boundary(startat) {
        Err(Exception::argument_out_of_range("startat", INSIDE_CHARACTER))
    } else {
        Ok(())
    }
}

/// `ToString()`: the pattern.
impl fmt::Display for Regex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0.pattern)
    }
}

impl fmt::Debug for Regex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Regex").field("pattern", &self.0.pattern).field("options", &self.0.options).finish()
    }
}

impl FromStr for Regex {
    type Err = Exception;
    fn from_str(pattern: &str) -> Result<Self> {
        Self::new(pattern)
    }
}

/// `Regex.ValueMatchEnumerator`: see [`Regex::enumerate_matches`]. Ends
/// after an error.
#[derive(Debug, Clone)]
pub struct ValueMatches<'r, 't> {
    regex: &'r Regex,
    input: &'t str,
    start: usize,
    after_empty: bool,
    done: bool,
}

impl ValueMatches<'_, '_> {
    fn find(&mut self) -> Result<Option<ValueMatch>> {
        let mut pos = self.start;
        if self.after_empty {
            match self.regex.after_empty(self.input, pos) {
                Some(next) => pos = next,
                None => return Ok(None),
            }
        }
        let mut runner = self.regex.rent();
        let matched = self.regex.scan(&mut runner, self.input, pos, self.start, self.regex.deadline())?;
        let found = matched.then(|| {
            let (index, length) = runner.bounds();
            self.start = runner.end;
            self.after_empty = length == 0;
            ValueMatch { index, length }
        });
        self.regex.give_back(runner);
        Ok(found)
    }
}

impl Iterator for ValueMatches<'_, '_> {
    type Item = Result<ValueMatch>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let found = self.find().transpose();
        self.done = !matches!(found, Some(Ok(_)));
        found
    }
}

impl std::iter::FusedIterator for ValueMatches<'_, '_> {}

/// `Regex.ValueSplitEnumerator`: see [`Regex::enumerate_splits`]. Ends after
/// an error.
#[derive(Debug, Clone)]
pub struct ValueSplits<'r, 't> {
    matches: ValueMatches<'r, 't>,
    /// The end of the last match that the next piece begins or ends at.
    previous: usize,
    left: usize,
}

impl Iterator for ValueSplits<'_, '_> {
    type Item = Result<Range<usize>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let rtl = self.matches.regex.right_to_left();
        let found = if self.left == 0 { None } else { self.matches.next() };
        Some(match found {
            Some(Ok(ValueMatch { index, length })) => {
                let end = index + length;
                let piece = if rtl { end..self.previous } else { self.previous..index };
                self.previous = if rtl { index } else { end };
                Ok(piece)
            }
            Some(Err(error)) => {
                self.left = 0;
                Err(error)
            }
            None => {
                self.left = 0;
                Ok(if rtl { 0..self.previous } else { self.previous..self.matches.input.len() })
            }
        })
    }
}

impl std::iter::FusedIterator for ValueSplits<'_, '_> {}
