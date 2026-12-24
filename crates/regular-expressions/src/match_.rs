//! The results of a match.

use std::fmt;
use std::ops::{Deref, Index};
use std::sync::{Arc, OnceLock};

use rustnet_system::{Exception, Result};

use crate::Regex;

/// `System.Text.RegularExpressions.Capture`: a piece of the text that a
/// group matched.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Capture<'t> {
    text: &'t str,
    index: usize,
    length: usize,
}

impl<'t> Capture<'t> {
    /// `Index`: where the piece starts, in bytes.
    pub fn index(&self) -> usize {
        self.index
    }

    /// `Length`, in bytes.
    pub fn length(&self) -> usize {
        self.length
    }

    /// `Value`
    pub fn value(&self) -> &'t str {
        &self.text[self.index..self.index + self.length]
    }
}

impl fmt::Display for Capture<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.value())
    }
}

impl fmt::Debug for Capture<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        debug(f, "Capture", self.index, self.value()).finish()
    }
}

/// Without the text, which can be large.
fn debug<'a, 'b>(f: &'a mut fmt::Formatter<'b>, name: &str, index: usize, value: &str) -> fmt::DebugStruct<'a, 'b> {
    let mut debug = f.debug_struct(name);
    debug.field("index", &index).field("value", &value);
    debug
}

/// `System.Text.RegularExpressions.CaptureCollection`: every capture a group
/// made, in the order it made them. A slice, with the methods of one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureCollection<'t>(Vec<Capture<'t>>);

impl CaptureCollection<'_> {
    /// `Count`
    pub fn count(&self) -> usize {
        self.0.len()
    }
}

impl<'t> Deref for CaptureCollection<'t> {
    type Target = [Capture<'t>];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'c, 't> IntoIterator for &'c CaptureCollection<'t> {
    type Item = &'c Capture<'t>;
    type IntoIter = std::slice::Iter<'c, Capture<'t>>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// `System.Text.RegularExpressions.Group`: what a capture group matched. Its
/// value is that of its last capture.
#[derive(Clone)]
pub struct Group<'t> {
    name: Option<Arc<str>>,
    captures: CaptureCollection<'t>,
}

/// What asking for a group that doesn't exist gives.
static NO_GROUP: Group<'static> = Group { name: None, captures: CaptureCollection(Vec::new()) };

impl<'t> Group<'t> {
    /// `Success`: whether the group took part in the match.
    pub fn success(&self) -> bool {
        !self.captures.is_empty()
    }

    /// `Name`: the group's name, or its number if it has none. Empty for a
    /// group the pattern doesn't have.
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or_default()
    }

    /// `Index`: where the last capture starts, in bytes. 0 without one.
    pub fn index(&self) -> usize {
        self.captures.last().map_or(0, Capture::index)
    }

    /// `Length` of the last capture, in bytes. 0 without one.
    pub fn length(&self) -> usize {
        self.captures.last().map_or(0, Capture::length)
    }

    /// `Value` of the last capture. Empty without one.
    pub fn value(&self) -> &'t str {
        self.captures.last().map_or("", Capture::value)
    }

    /// `Captures`: all captures the group made, more than one if it is in a
    /// quantifier.
    pub fn captures(&self) -> &CaptureCollection<'t> {
        &self.captures
    }
}

impl fmt::Display for Group<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.value())
    }
}

impl fmt::Debug for Group<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Group").field("name", &self.name()).field("captures", &self.captures.0).finish()
    }
}

/// `System.Text.RegularExpressions.GroupCollection`: the groups of a match,
/// by number or by name. Group 0 is the whole match.
///
/// A group the pattern doesn't have is not an error: like in .NET, indexing
/// gives a group whose [`success`](Group::success) is false. To tell the two
/// apart, use [`get`](Self::get) or [`try_get_value`](Self::try_get_value).
///
/// ```
/// use rustnet_text_regular_expressions::Regex;
///
/// let m = Regex::new(r"(?<key>\w+)=(\d+)?")?.match_("size=")?;
/// let groups = m.groups();
/// assert_eq!(groups["key"].value(), "size");
/// assert!(!groups[1].success());
/// assert!(!groups["nothing"].success());
/// assert!(groups.try_get_value("nothing").is_none());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone)]
pub struct GroupCollection<'t> {
    /// `None` for `Match.Empty`.
    regex: Option<Regex>,
    /// By slot.
    groups: Vec<Group<'t>>,
}

impl<'t> GroupCollection<'t> {
    /// `Count`
    pub fn count(&self) -> usize {
        self.groups.len()
    }

    /// The group with this number, if the pattern has it.
    pub fn get(&self, number: usize) -> Option<&Group<'t>> {
        let slot = match &self.regex {
            Some(regex) => regex.groups().slot_of_number(i32::try_from(number).ok()?)?,
            None => return None,
        };
        self.groups.get(slot)
    }

    /// `TryGetValue`: the group with this name, if the pattern has it. The
    /// name of an unnamed group is its number.
    pub fn try_get_value(&self, name: &str) -> Option<&Group<'t>> {
        self.groups.get(self.regex.as_ref()?.groups().slot_of_name(name)?)
    }

    /// `ContainsKey`
    pub fn contains_key(&self, name: &str) -> bool {
        self.try_get_value(name).is_some()
    }

    /// The groups in order of their numbers.
    pub fn iter(&self) -> std::slice::Iter<'_, Group<'t>> {
        self.groups.iter()
    }

    /// `Keys`: the names of the groups.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().map(Group::name)
    }

    /// `Values`: the same as [`iter`](Self::iter).
    pub fn values(&self) -> std::slice::Iter<'_, Group<'t>> {
        self.iter()
    }
}

impl<'t> Index<usize> for GroupCollection<'t> {
    type Output = Group<'t>;
    fn index(&self, number: usize) -> &Group<'t> {
        self.get(number).unwrap_or(&NO_GROUP)
    }
}

impl<'t> Index<&str> for GroupCollection<'t> {
    type Output = Group<'t>;
    fn index(&self, name: &str) -> &Group<'t> {
        self.try_get_value(name).unwrap_or(&NO_GROUP)
    }
}

impl<'c, 't> IntoIterator for &'c GroupCollection<'t> {
    type Item = &'c Group<'t>;
    type IntoIter = std::slice::Iter<'c, Group<'t>>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for GroupCollection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(&self.groups).finish()
    }
}

/// `System.Text.RegularExpressions.Match`: the result of looking for a
/// match. When nothing matched, [`success`](Self::success) is false and the
/// rest is empty.
#[derive(Clone)]
pub struct Match<'t> {
    pub(crate) found: Option<Found<'t>>,
    groups: OnceLock<GroupCollection<'t>>,
    captures: OnceLock<CaptureCollection<'t>>,
}

/// The details of a successful match.
#[derive(Clone)]
pub(crate) struct Found<'t> {
    pub regex: Regex,
    pub text: &'t str,
    /// The part of the text that was searched.
    pub beginning: usize,
    pub end: usize,
    pub index: usize,
    pub length: usize,
    /// Where the next match can start.
    pub next: usize,
    /// Start and length of the captures of all groups but 0, one group after
    /// the other.
    pub spans: Vec<(usize, usize)>,
    /// Where each of these groups ends in `spans`.
    pub ends: Vec<usize>,
}

impl Found<'_> {
    /// The captures of the group in `slot`, which is not 0.
    fn spans(&self, slot: usize) -> &[(usize, usize)] {
        let start = if slot == 1 { 0 } else { self.ends[slot - 2] };
        &self.spans[start..self.ends[slot - 1]]
    }

    /// Start and length of the last capture of the group in `slot`.
    pub fn last_span(&self, slot: usize) -> Option<(usize, usize)> {
        if slot == 0 { Some((self.index, self.length)) } else { self.spans(slot).last().copied() }
    }
}

impl<'t> Match<'t> {
    /// `Match.Empty`: no match.
    pub fn empty() -> Self {
        Self { found: None, groups: OnceLock::new(), captures: OnceLock::new() }
    }

    pub(crate) fn new(found: Found<'t>) -> Self {
        Self { found: Some(found), ..Self::empty() }
    }

    /// `Success`: whether there is a match.
    pub fn success(&self) -> bool {
        self.found.is_some()
    }

    /// `Index`: where the match starts, in bytes.
    pub fn index(&self) -> usize {
        self.found.as_ref().map_or(0, |found| found.index)
    }

    /// `Length`, in bytes.
    pub fn length(&self) -> usize {
        self.found.as_ref().map_or(0, |found| found.length)
    }

    /// `Value`: the text that matched.
    pub fn value(&self) -> &'t str {
        self.found.as_ref().map_or("", |found| &found.text[found.index..found.index + found.length])
    }

    /// `Name`: a match is group `0`.
    pub fn name(&self) -> &'static str {
        "0"
    }

    /// `Captures`: the match itself, as its only capture.
    pub fn captures(&self) -> &CaptureCollection<'t> {
        self.captures.get_or_init(|| self.whole())
    }

    fn whole(&self) -> CaptureCollection<'t> {
        let whole = self.found.iter().map(|m| Capture { text: m.text, index: m.index, length: m.length });
        CaptureCollection(whole.collect())
    }

    /// `Groups`: what the groups of the pattern matched.
    pub fn groups(&self) -> &GroupCollection<'t> {
        self.groups.get_or_init(|| {
            let Some(found) = &self.found else {
                let whole = Group { name: Some("0".into()), captures: CaptureCollection::default() };
                return GroupCollection { regex: None, groups: vec![whole] };
            };
            let text = found.text;
            let groups = found.regex.groups().names.iter().enumerate().map(|(slot, name)| {
                let captures = if slot == 0 {
                    self.whole()
                } else {
                    let captures = found.spans(slot).iter().map(|&(index, length)| Capture { text, index, length });
                    CaptureCollection(captures.collect())
                };
                Group { name: Some(name.clone()), captures }
            });
            GroupCollection { groups: groups.collect(), regex: Some(found.regex.clone()) }
        })
    }

    /// `NextMatch()`: looks for the next match, from where this one ended.
    ///
    /// ```
    /// use rustnet_text_regular_expressions::Regex;
    ///
    /// let regex = Regex::new(r"\d+")?;
    /// let mut m = regex.match_("1, 22, 333")?;
    /// let mut total = 0;
    /// while m.success() {
    ///     total += m.length();
    ///     m = m.next_match()?;
    /// }
    /// assert_eq!(total, 6);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn next_match(&self) -> Result<Match<'t>> {
        match &self.found {
            Some(found) => {
                let bounds = found.beginning..found.end;
                found.regex.run_single(found.text, bounds, found.next, found.length == 0)
            }
            None => Ok(Match::empty()),
        }
    }

    /// `Result(replacement)`: a replacement pattern such as `$1` with what
    /// this match has for it. Fails with `NotSupportedException` when there
    /// is no match.
    pub fn result(&self, replacement: &str) -> Result<String> {
        let Some(found) = &self.found else {
            return Err(Exception::not_supported("Result cannot be called on a failed Match."));
        };
        let replacement = found.regex.parse_replacement(replacement)?;
        let mut result = String::new();
        let bounds = found.beginning..found.end;
        replacement.append(&mut result, found.text, bounds, |slot| found.last_span(slot));
        Ok(result)
    }
}

impl fmt::Display for Match<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.value())
    }
}

impl fmt::Debug for Match<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.found.is_none() {
            return f.write_str("Match(none)");
        }
        debug(f, "Match", self.index(), self.value()).finish()
    }
}

/// `System.Text.RegularExpressions.MatchCollection`: every match in a text.
/// A slice, with the methods of one.
#[derive(Debug, Clone, Default)]
pub struct MatchCollection<'t>(pub(crate) Vec<Match<'t>>);

impl MatchCollection<'_> {
    /// `Count`
    pub fn count(&self) -> usize {
        self.0.len()
    }
}

impl<'t> Deref for MatchCollection<'t> {
    type Target = [Match<'t>];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'t> IntoIterator for MatchCollection<'t> {
    type Item = Match<'t>;
    type IntoIter = std::vec::IntoIter<Match<'t>>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'c, 't> IntoIterator for &'c MatchCollection<'t> {
    type Item = &'c Match<'t>;
    type IntoIter = std::slice::Iter<'c, Match<'t>>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// `System.Text.RegularExpressions.ValueMatch`: where a match is, without
/// its groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueMatch {
    pub(crate) index: usize,
    pub(crate) length: usize,
}

impl ValueMatch {
    /// `Index`, in bytes.
    pub fn index(&self) -> usize {
        self.index
    }

    /// `Length`, in bytes.
    pub fn length(&self) -> usize {
        self.length
    }
}
