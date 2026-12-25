//! Reads .NET's pattern syntax, ported from `RegexParser.cs`: the same
//! constructs, errors and error offsets.

use std::collections::HashMap;
use std::sync::Arc;

use rustnet_system::Result;

use crate::RegexOptions;
use crate::char_set::{CharSet, ClassBuilder, Shorthand, boundary_word_chars};
use crate::error::{RegexParseError, parse_exception};
use crate::node::{Assertion, Atom, INFINITE, Node};
use crate::unicode::case_equivalences;

/// How deep groups and character class subtractions may nest. .NET has no
/// limit; here the later stages are recursive, and running out of stack
/// would end the process. This fits in the 1 MB of the main thread on
/// Windows, also in debug builds.
pub(crate) const MAX_DEPTH: usize = 100;

/// A parsed pattern.
pub(crate) struct Tree {
    pub root: Node,
    pub groups: Groups,
}

/// The capture groups. A group's *slot* is its place among the groups in
/// order of their numbers; they differ when the pattern skips numbers.
#[derive(Debug)]
pub(crate) struct Groups {
    /// The group numbers in order, by slot.
    pub numbers: Vec<i32>,
    /// By slot.
    pub names: Vec<Arc<str>>,
    slots_by_name: HashMap<Arc<str>, usize>,
}

impl Groups {
    pub fn count(&self) -> usize {
        self.numbers.len()
    }

    pub fn slot_of_number(&self, number: i32) -> Option<usize> {
        match self.numbers.get(usize::try_from(number).ok()?) {
            // No numbers are skipped up to here.
            Some(&found) if found == number => Some(number as usize),
            _ => self.numbers.binary_search(&number).ok(),
        }
    }

    pub fn slot_of_name(&self, name: &str) -> Option<usize> {
        self.slots_by_name.get(name).copied()
    }
}

/// What a `( )` being read will become.
enum GroupKind {
    Plain,
    Capture { group: Option<usize>, uncapture: Option<usize> },
    Atomic,
    Look { negative: bool },
    GroupConditional { group: usize },
    Conditional,
}

/// A `( )` whose end the parser hasn't reached.
struct OpenGroup {
    kind: GroupKind,
    rtl: bool,
    /// The options to go back to after it.
    outer_options: RegexOptions,
    /// A conditional's test and branches.
    parts: Vec<Node>,
    alternatives: Vec<Node>,
    concatenation: Vec<Node>,
}

impl OpenGroup {
    fn new(kind: GroupKind, rtl: bool, outer_options: RegexOptions) -> Self {
        Self { kind, rtl, outer_options, parts: Vec::new(), alternatives: Vec::new(), concatenation: Vec::new() }
    }

    fn is_conditional(&self) -> bool {
        matches!(self.kind, GroupKind::GroupConditional { .. } | GroupKind::Conditional)
    }

    /// Ends a branch at `|` or `)`.
    fn end_branch(&mut self) {
        let mut nodes = std::mem::take(&mut self.concatenation);
        if self.rtl {
            nodes.reverse();
        }
        let branch = Node::concat(nodes, self.rtl);
        if self.is_conditional() { self.parts.push(branch) } else { self.alternatives.push(branch) }
    }
}

pub(crate) struct Parser<'p> {
    pattern: &'p str,
    chars: Vec<char>,
    pos: usize,
    options: RegexOptions,
    /// Where each group number first occurs.
    numbers: HashMap<i32, usize>,
    names: HashMap<Arc<str>, i32>,
    /// In the order they occur.
    name_list: Vec<Arc<str>>,
    groups: Groups,
    next_number: i32,
    top_number: i32,
    ignore_next_paren: bool,
    class_depth: usize,
}

/// Parses `pattern`.
pub(crate) fn parse(pattern: &str, options: RegexOptions) -> Result<Tree> {
    let mut parser = Parser::new(pattern, options);
    parser.count_groups()?;
    parser.assign_names();
    parser.pos = 0;
    parser.next_number = 1;
    parser.ignore_next_paren = false;
    parser.options = options;
    let root = parser.scan_regex()?;
    Ok(Tree { root, groups: parser.groups })
}

/// `Regex.Unescape`
pub(crate) fn unescape(text: &str) -> Result<String> {
    let mut parser = Parser::new(text, RegexOptions::NONE);
    let mut result = String::with_capacity(text.len());
    while let Some(c) = parser.next() {
        if c != '\\' {
            result.push(c);
        } else if parser.peek().is_some() {
            let code = parser.scan_char_escape()?;
            // Half of a surrogate pair is not a character.
            result.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
    }
    Ok(result)
}

/// `Regex.Escape`
pub(crate) fn escape(text: &str) -> String {
    let mut result = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        let escaped = match c {
            '\n' => 'n',
            '\r' => 'r',
            '\t' => 't',
            '\x0C' => 'f',
            ' ' | '#' | '$' | '(' | ')' | '*' | '+' | '.' | '?' | '[' | '\\' | '^' | '{' | '|' => c,
            _ => {
                result.push(c);
                continue;
            }
        };
        result.push('\\');
        result.push(escaped);
    }
    result
}

fn is_quantifier(c: char) -> bool {
    matches!(c, '*' | '+' | '?' | '{')
}

fn is_special(c: char) -> bool {
    is_quantifier(c) || matches!(c, '$' | '(' | ')' | '.' | '[' | '\\' | '^' | '|')
}

/// The spaces `IgnorePatternWhitespace` ignores.
fn is_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ')
}

/// Whether a group name can have `c`.
pub(crate) fn is_name_char(c: char) -> bool {
    boundary_word_chars().contains(c as u32)
}

/// Reads a decimal number at `pos`. `None` if it is above `i32::MAX`.
pub(crate) fn scan_decimal(chars: &[char], pos: &mut usize) -> Option<i32> {
    let mut value = 0i32;
    while let Some(digit) = chars.get(*pos).and_then(|c| c.to_digit(10)) {
        *pos += 1;
        value = value.checked_mul(10)?.checked_add(digit as i32)?;
    }
    Some(value)
}

const OUT_OF_RANGE: &str = "Quantifier and capture group numbers must be less than or equal to Int32.MaxValue.";
const INVALID_NAME: &str = "Invalid group name: Group names must begin with a word character.";
const NOT_LAST: &str = "A subtraction must be the last element in a character class.";
const REVERSED_RANGE: &str = "[x-y] range in reverse order.";

impl<'p> Parser<'p> {
    fn new(pattern: &'p str, options: RegexOptions) -> Self {
        Self {
            pattern,
            chars: pattern.chars().collect(),
            pos: 0,
            options,
            numbers: HashMap::new(),
            names: HashMap::new(),
            name_list: Vec::new(),
            groups: Groups { numbers: Vec::new(), names: Vec::new(), slots_by_name: HashMap::new() },
            next_number: 1,
            top_number: 0,
            ignore_next_paren: false,
            class_depth: 0,
        }
    }

    fn error<T>(&self, error: RegexParseError, message: &str) -> Result<T> {
        let offset = self.chars[..self.pos.min(self.chars.len())].iter().map(|c| c.len_utf8()).sum();
        Err(parse_exception(error, self.pattern, offset, message))
    }

    fn has(&self, option: RegexOptions) -> bool {
        self.options.has_flag(option)
    }

    fn rtl(&self) -> bool {
        self.has(RegexOptions::RIGHT_TO_LEFT)
    }

    fn peek(&self) -> Option<char> {
        self.peek_at(0)
    }

    fn peek_at(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos + ahead).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn scan_regex(&mut self) -> Result<Node> {
        let root = GroupKind::Capture { group: Some(0), uncapture: None };
        let mut open = vec![OpenGroup::new(root, self.rtl(), self.options)];
        let mut is_quantified = false;
        while self.pos < self.chars.len() {
            let was_quantifier = is_quantified;
            is_quantified = false;
            self.scan_blank()?;

            // Text up to the next special character.
            let start = self.pos;
            let skip_space = self.has(RegexOptions::IGNORE_PATTERN_WHITESPACE);
            while let Some(c) = self.peek() {
                let ends = is_special(c) || (skip_space && (is_space(c) || c == '#'));
                if ends && !(c == '{' && !self.is_true_quantifier()) {
                    break;
                }
                self.pos += 1;
            }
            let end = self.pos;
            self.scan_blank()?;

            let mut special = None;
            if let Some(c) = self.peek().filter(|&c| is_special(c)) {
                special = Some(c);
                is_quantified = is_quantifier(c);
                self.pos += 1;
            }
            let at_end = special.is_none() && self.pos == self.chars.len();

            // A quantifier belongs to the last character only.
            let mut unit = None;
            let group = current(&mut open);
            if start < end {
                let text_end = if is_quantified { end - 1 } else { end };
                for index in start..text_end {
                    group.concatenation.push(self.one(self.chars[index] as u32));
                }
                if is_quantified {
                    unit = Some(self.one(self.chars[end - 1] as u32));
                }
            }
            if at_end {
                break;
            }
            let Some(c) = special else { continue };

            match c {
                '[' => {
                    let set = self.scan_class(false)?;
                    unit = Some(Node::set(Arc::new(set), self.rtl()));
                }
                '(' => {
                    let outer_options = self.options;
                    let in_conditional = matches!(group.kind, GroupKind::Conditional);
                    if let Some(kind) = self.scan_group_open(in_conditional)? {
                        // The first is the whole pattern.
                        if open.len() > MAX_DEPTH {
                            return self.error(RegexParseError::Unknown, "Groups are nested too deeply.");
                        }
                        open.push(OpenGroup::new(kind, self.rtl(), outer_options));
                    }
                    continue;
                }
                '|' => {
                    group.end_branch();
                    continue;
                }
                ')' => {
                    let closed = if open.len() > 1 { open.pop() } else { None };
                    let Some(closed) = closed else {
                        return self.error(RegexParseError::InsufficientOpeningParentheses, "Too many )'s.");
                    };
                    let outer_options = closed.outer_options;
                    let node = self.close_group(closed)?;
                    self.options = outer_options;
                    let group = current(&mut open);
                    if matches!(group.kind, GroupKind::Conditional) && group.parts.is_empty() {
                        group.parts.push(node);
                        continue;
                    }
                    unit = Some(node);
                }
                '\\' => {
                    if self.peek().is_none() {
                        return self.error(RegexParseError::UnescapedEndingBackslash, "Illegal \\ at end of pattern.");
                    }
                    unit = self.scan_backslash(false)?;
                }
                '^' => {
                    let multiline = self.has(RegexOptions::MULTILINE);
                    unit = Some(Node::Assert(if multiline { Assertion::Bol } else { Assertion::Beginning }));
                }
                '$' => {
                    let multiline = self.has(RegexOptions::MULTILINE);
                    unit = Some(Node::Assert(if multiline { Assertion::Eol } else { Assertion::EndZ }));
                }
                '.' => {
                    unit = Some(if self.has(RegexOptions::SINGLELINE) {
                        Node::set(Arc::new(CharSet::any()), self.rtl())
                    } else {
                        Node::Atom { atom: Atom::NotOne('\n' as u32), rtl: self.rtl() }
                    });
                }
                quantifier => {
                    if unit.is_none() {
                        return if was_quantifier && start == end {
                            self.error(
                                RegexParseError::NestedQuantifiersNotParenthesized,
                                &format!("Nested quantifier '{quantifier}'."),
                            )
                        } else {
                            self.error(
                                RegexParseError::QuantifierAfterNothing,
                                &format!("Quantifier '{quantifier}' following nothing."),
                            )
                        };
                    }
                    self.pos -= 1;
                }
            }

            self.scan_blank()?;
            let Some(unit) = unit else { continue };
            is_quantified = self.is_true_quantifier();
            let node = if is_quantified { self.scan_quantifier(unit)? } else { unit };
            current(&mut open).concatenation.push(node);
        }
        match open.pop() {
            Some(root) if open.is_empty() => self.close_group(root),
            _ => self.error(RegexParseError::InsufficientClosingParentheses, "Not enough )'s."),
        }
    }

    /// The quantifier at the current position, applied to `unit`.
    fn scan_quantifier(&mut self, unit: Node) -> Result<Node> {
        let (min, max) = match self.next() {
            Some('*') => (0, INFINITE),
            Some('?') => (0, 1),
            Some('+') => (1, INFINITE),
            // `is_true_quantifier` has seen `{n}`, `{n,}` or `{n,m}`.
            _ => {
                let min = self.scan_decimal()?;
                let mut max = min;
                if self.peek() == Some(',') {
                    self.pos += 1;
                    max = if self.peek() == Some('}') { INFINITE } else { self.scan_decimal()? };
                }
                self.pos += 1;
                (min, max)
            }
        };
        self.scan_blank()?;
        let lazy = self.peek() == Some('?');
        if lazy {
            self.pos += 1;
        }
        if min > max {
            return self.error(RegexParseError::ReversedQuantifierRange, "Illegal {x,y} with x > y.");
        }
        Ok(unit.repeat(lazy, min, max))
    }

    fn close_group(&self, mut group: OpenGroup) -> Result<Node> {
        if matches!(group.kind, GroupKind::Conditional) && group.parts.is_empty() {
            return self
                .error(RegexParseError::AlternationHasMalformedCondition, "Illegal conditional (?(...)) expression.");
        }
        group.end_branch();
        let mut parts = group.parts.into_iter();
        let content = Box::new(Node::alternate(group.alternatives));
        let node = match group.kind {
            GroupKind::Plain => *content,
            GroupKind::Capture { group, uncapture } => Node::Capture { node: content, group, uncapture },
            GroupKind::Atomic => content.atomic(),
            GroupKind::Look { negative } => match (*content, negative) {
                (Node::Empty, false) => Node::Empty,
                (Node::Empty, true) => Node::Nothing,
                (content, negative) => Node::Look { node: Box::new(content), negative },
            },
            GroupKind::GroupConditional { group } => {
                let yes = Box::new(parts.next().unwrap_or(Node::Empty));
                let no = Box::new(parts.next().unwrap_or(Node::Empty));
                Node::GroupConditional { group, yes, no }
            }
            GroupKind::Conditional => {
                let test = Box::new(parts.next().unwrap_or(Node::Empty));
                let yes = Box::new(parts.next().unwrap_or(Node::Empty));
                let no = Box::new(parts.next().unwrap_or(Node::Empty));
                Node::Conditional { test, yes, no }
            }
        };
        if parts.next().is_some() {
            return self.error(RegexParseError::AlternationHasTooManyConditions, "Too many | in (?()|).");
        }
        Ok(node)
    }

    /// One character, in either case under `IgnoreCase`.
    fn one(&self, c: u32) -> Node {
        if self.has(RegexOptions::IGNORE_CASE) {
            let mut chars: Vec<u32> = case_equivalences(c, c).collect();
            if !chars.is_empty() {
                chars.push(c);
                return Node::set(Arc::new(CharSet::from_chars(chars)), self.rtl());
            }
        }
        Node::one(c, self.rtl())
    }

    /// The rest of a `[...]` after its `[`. With `scan_only`, just finds its
    /// end.
    fn scan_class(&mut self, scan_only: bool) -> Result<CharSet> {
        if self.class_depth >= MAX_DEPTH {
            return self.error(RegexParseError::Unknown, "Character classes are nested too deeply.");
        }
        let ecma = self.has(RegexOptions::ECMA_SCRIPT);
        let ignore_case = self.has(RegexOptions::IGNORE_CASE);
        let mut class = ClassBuilder::default();
        let mut previous = 0;
        let mut in_range = false;
        let mut first = true;
        let mut closed = false;
        if self.peek() == Some('^') {
            self.pos += 1;
            class.negate();
            // `[^]` is any character in ECMAScript.
            if ecma && self.peek() == Some(']') {
                first = false;
            }
        }
        while let Some(c) = self.next() {
            let is_first = std::mem::replace(&mut first, false);
            let mut code = c as u32;
            let mut escaped = false;
            if c == ']' && !is_first {
                closed = true;
                break;
            }
            if c == '\\' {
                if let Some(c) = self.next() {
                    let shorthand = match c {
                        'd' | 'D' => Some(Shorthand::Digit),
                        's' | 'S' => Some(Shorthand::Space),
                        'w' | 'W' => Some(Shorthand::Word),
                        _ => None,
                    };
                    if shorthand.is_some() || matches!(c, 'p' | 'P') {
                        if in_range && !scan_only {
                            return self.error(
                                RegexParseError::ShorthandClassInCharacterRange,
                                &format!("Cannot include class \\{c} in character range."),
                            );
                        }
                        match shorthand {
                            Some(shorthand) => class.add_shorthand(shorthand, ecma, c.is_ascii_uppercase()),
                            None => {
                                let name = self.scan_property()?;
                                if !scan_only {
                                    self.add_property(&mut class, &name, c == 'P')?;
                                }
                            }
                        }
                        continue;
                    }
                    if c == '-' {
                        if in_range {
                            if previous > '-' as u32 && !scan_only {
                                return self.error(RegexParseError::ReversedCharacterRange, REVERSED_RANGE);
                            }
                            if !scan_only {
                                class.add_range(previous, '-' as u32);
                                in_range = false;
                            }
                        } else {
                            class.add_range('-' as u32, '-' as u32);
                        }
                        continue;
                    }
                    self.pos -= 1;
                    code = self.scan_char_escape()?;
                    escaped = true;
                }
            }

            if in_range {
                in_range = false;
                if scan_only {
                    continue;
                }
                if c == '[' && !escaped && !is_first {
                    // `[a-[b]]`: a subtraction, not a range.
                    class.add_range(previous, previous);
                    self.scan_subtraction(&mut class, scan_only)?;
                } else {
                    if previous > code {
                        return self.error(RegexParseError::ReversedCharacterRange, REVERSED_RANGE);
                    }
                    class.add_range(previous, code);
                }
            } else if self.peek() == Some('-') && self.peek_at(1).is_some_and(|c| c != ']') {
                previous = code;
                in_range = true;
                self.pos += 1;
            } else if c == '-' && !escaped && !is_first && self.peek() == Some('[') {
                self.pos += 1;
                self.scan_subtraction(&mut class, scan_only)?;
            } else {
                class.add_range(code, code);
            }
        }
        if !closed {
            return self.error(RegexParseError::UnterminatedBracket, "Unterminated [] set.");
        }
        if scan_only {
            return Ok(CharSet::any());
        }
        if ignore_case {
            class.add_case_equivalences();
        }
        Ok(class.build())
    }

    /// The `[b]]` in `[a-[b]]`, after its `[`.
    fn scan_subtraction(&mut self, class: &mut ClassBuilder, scan_only: bool) -> Result<()> {
        self.class_depth += 1;
        let subtraction = self.scan_class(scan_only)?;
        self.class_depth -= 1;
        if !scan_only {
            class.subtract(subtraction);
            if self.peek().is_some_and(|c| c != ']') {
                return self.error(RegexParseError::ExclusionGroupNotLast, NOT_LAST);
            }
        }
        Ok(())
    }

    fn add_property(&self, class: &mut ClassBuilder, name: &str, negate: bool) -> Result<()> {
        if class.add_property(name, negate, self.has(RegexOptions::IGNORE_CASE)) {
            Ok(())
        } else {
            self.error(RegexParseError::UnrecognizedUnicodeProperty, &format!("Unknown property '{name}'."))
        }
    }

    /// What follows a `(`. `None` for `(?i)`, which only sets options.
    fn scan_group_open(&mut self, in_conditional: bool) -> Result<Option<GroupKind>> {
        if self.peek() != Some('?') || self.peek_at(1) == Some(')') {
            if self.has(RegexOptions::EXPLICIT_CAPTURE) || self.ignore_next_paren {
                self.ignore_next_paren = false;
                return Ok(Some(GroupKind::Plain));
            }
            let slot = self.groups.slot_of_number(self.next_number);
            self.next_number += 1;
            return Ok(Some(GroupKind::Capture { group: slot, uncapture: None }));
        }
        self.pos += 1;
        let kind = match self.next() {
            Some(':') => Some(GroupKind::Plain),
            Some('>') => Some(GroupKind::Atomic),
            Some(c @ ('=' | '!')) => {
                self.options &= !RegexOptions::RIGHT_TO_LEFT;
                Some(GroupKind::Look { negative: c == '!' })
            }
            Some('<') => match self.peek() {
                Some(c @ ('=' | '!')) => {
                    self.pos += 1;
                    self.options |= RegexOptions::RIGHT_TO_LEFT;
                    Some(GroupKind::Look { negative: c == '!' })
                }
                _ => self.scan_capture_name('>')?,
            },
            Some('\'') if matches!(self.peek(), Some('=' | '!')) => {
                self.pos += 1;
                None
            }
            Some('\'') => self.scan_capture_name('\'')?,
            Some('(') => Some(self.scan_conditional()?),
            Some(_) => {
                self.pos -= 1;
                if !in_conditional {
                    self.scan_options();
                }
                match self.next() {
                    Some(')') => return Ok(None),
                    Some(':') => Some(GroupKind::Plain),
                    _ => None,
                }
            }
            None => None,
        };
        match kind {
            Some(kind) => Ok(Some(kind)),
            None => self.error(RegexParseError::InvalidGroupingConstruct, "Unrecognized grouping construct."),
        }
    }

    /// `name>`, `1>`, `name-other>` or `-other>` after `(?<`.
    fn scan_capture_name(&mut self, close: char) -> Result<Option<GroupKind>> {
        let Some(c) = self.peek() else { return Ok(None) };
        let mut group = None;
        let mut uncapture = None;
        if c.is_ascii_digit() {
            let number = self.scan_decimal()?;
            group = self.groups.slot_of_number(number);
            self.expect_name_end(close, true)?;
            if number == 0 {
                return self.error(RegexParseError::CaptureGroupOfZero, "Capture number cannot be zero.");
            }
        } else if is_name_char(c) {
            let name = self.scan_name();
            group = self.groups.slot_of_name(&name);
            self.expect_name_end(close, true)?;
        } else if c != '-' {
            return self.error(RegexParseError::CaptureGroupNameInvalid, INVALID_NAME);
        }

        if (group.is_some() || c == '-') && self.peek() == Some('-') {
            if let Some(c) = self.peek_at(1) {
                self.pos += 1;
                if c.is_ascii_digit() {
                    let number = self.scan_decimal()?;
                    uncapture = self.groups.slot_of_number(number);
                    if uncapture.is_none() {
                        return self.undefined_number(number);
                    }
                } else if is_name_char(c) {
                    let name = self.scan_name();
                    uncapture = self.groups.slot_of_name(&name);
                    if uncapture.is_none() {
                        return self.undefined_name(&name);
                    }
                } else {
                    return self.error(RegexParseError::CaptureGroupNameInvalid, INVALID_NAME);
                }
                self.expect_name_end(close, false)?;
            }
        }
        if (group.is_some() || uncapture.is_some()) && self.next() == Some(close) {
            return Ok(Some(GroupKind::Capture { group, uncapture }));
        }
        Ok(None)
    }

    fn expect_name_end(&self, close: char, or_minus: bool) -> Result<()> {
        match self.peek() {
            Some(c) if c != close && !(or_minus && c == '-') => {
                self.error(RegexParseError::CaptureGroupNameInvalid, INVALID_NAME)
            }
            _ => Ok(()),
        }
    }

    fn undefined_number<T>(&self, number: i32) -> Result<T> {
        self.error(
            RegexParseError::UndefinedNumberedReference,
            &format!("Reference to undefined group number {number}."),
        )
    }

    fn undefined_name<T>(&self, name: &str) -> Result<T> {
        self.error(RegexParseError::UndefinedNamedReference, &format!("Reference to undefined group name '{name}'."))
    }

    /// What follows `(?(`.
    fn scan_conditional(&mut self) -> Result<GroupKind> {
        let start = self.pos;
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let number = self.scan_decimal()?;
                if self.next() != Some(')') {
                    return self.error(
                        RegexParseError::AlternationHasMalformedReference,
                        &format!(
                            "Conditional alternation is missing a closing parenthesis after the group number {number}."
                        ),
                    );
                }
                return match self.groups.slot_of_number(number) {
                    Some(group) => Ok(GroupKind::GroupConditional { group }),
                    None => self.error(
                        RegexParseError::AlternationHasUndefinedReference,
                        &format!("Conditional alternation refers to an undefined group number {number}."),
                    ),
                };
            }
            Some(c) if is_name_char(c) => {
                let name = self.scan_name();
                if let Some(group) = self.groups.slot_of_name(&name) {
                    if self.next() == Some(')') {
                        return Ok(GroupKind::GroupConditional { group });
                    }
                }
            }
            _ => {}
        }
        // Not a group's name: an expression to test, which starts at the
        // parenthesis.
        self.pos = start - 1;
        self.ignore_next_paren = true;
        if self.peek_at(1) == Some('?') {
            match self.peek_at(2) {
                Some('#') => {
                    return self
                        .error(RegexParseError::AlternationHasComment, "Alternation conditions cannot be comments.");
                }
                Some(c) if c == '\'' || (c == '<' && !matches!(self.peek_at(3), None | Some('!' | '='))) => {
                    return self.error(
                        RegexParseError::AlternationHasNamedCapture,
                        "Alternation conditions do not capture and cannot be named.",
                    );
                }
                _ => {}
            }
        }
        Ok(GroupKind::Conditional)
    }

    /// Skips comments, and spaces under `IgnorePatternWhitespace`.
    fn scan_blank(&mut self) -> Result<()> {
        let skip_space = self.has(RegexOptions::IGNORE_PATTERN_WHITESPACE);
        loop {
            if skip_space {
                while self.peek().is_some_and(is_space) {
                    self.pos += 1;
                }
            }
            if skip_space && self.peek() == Some('#') {
                while self.peek().is_some_and(|c| c != '\n') {
                    self.pos += 1;
                }
            } else if self.peek() == Some('(') && self.peek_at(1) == Some('?') && self.peek_at(2) == Some('#') {
                while self.peek().is_some_and(|c| c != ')') {
                    self.pos += 1;
                }
                if self.peek().is_none() {
                    return self.error(RegexParseError::UnterminatedComment, "Unterminated (?#...) comment.");
                }
                self.pos += 1;
            } else {
                return Ok(());
            }
        }
    }

    /// The escape after a `\`. `None` when `scan_only`.
    fn scan_backslash(&mut self, scan_only: bool) -> Result<Option<Node>> {
        let ecma = self.has(RegexOptions::ECMA_SCRIPT);
        let rtl = self.rtl();
        let Some(c) = self.peek() else { return Ok(None) };
        let node = match c {
            'b' if ecma => Node::Assert(Assertion::EcmaBoundary),
            'b' => Node::Assert(Assertion::Boundary),
            'B' if ecma => Node::Assert(Assertion::NonEcmaBoundary),
            'B' => Node::Assert(Assertion::NonBoundary),
            'A' => Node::Assert(Assertion::Beginning),
            'G' => Node::Assert(Assertion::Start),
            'Z' => Node::Assert(Assertion::EndZ),
            'z' => Node::Assert(Assertion::End),
            'w' | 'W' => Node::set(Shorthand::Word.set(ecma, c == 'W'), rtl),
            's' | 'S' => Node::set(Shorthand::Space.set(ecma, c == 'S'), rtl),
            'd' | 'D' => Node::set(Shorthand::Digit.set(ecma, c == 'D'), rtl),
            'p' | 'P' => {
                self.pos += 1;
                if scan_only {
                    return Ok(None);
                }
                let name = self.scan_property()?;
                let mut class = ClassBuilder::default();
                self.add_property(&mut class, &name, c == 'P')?;
                if self.has(RegexOptions::IGNORE_CASE) {
                    class.add_case_equivalences();
                }
                return Ok(Some(Node::set(Arc::new(class.build()), rtl)));
            }
            _ => return self.scan_reference_or_escape(scan_only),
        };
        self.pos += 1;
        Ok(Some(node))
    }

    fn backreference(&self, group: usize) -> Node {
        Node::Backreference { group, ignore_case: self.has(RegexOptions::IGNORE_CASE), rtl: self.rtl() }
    }

    fn scan_reference_or_escape(&mut self, scan_only: bool) -> Result<Option<Node>> {
        let start = self.pos;
        let mut close = None;
        let mut c = self.peek();
        let closing = |c: Option<char>| match c {
            Some('<') => Some('>'),
            Some('\'') => Some('\''),
            _ => None,
        };
        if c == Some('k') {
            if self.peek_at(1).is_some() {
                close = closing(self.peek_at(1));
                self.pos += 2;
            }
            if close.is_none() || self.peek().is_none() {
                return self
                    .error(RegexParseError::MalformedNamedReference, "Malformed \\k<...> named back reference.");
            }
            c = self.peek();
        } else if closing(c).is_some() && self.peek_at(1).is_some() {
            close = closing(c);
            self.pos += 1;
            c = self.peek();
        }

        let Some(c) = c else { return Ok(None) };
        if close.is_some() && c.is_ascii_digit() {
            let number = self.scan_decimal()?;
            if self.peek().is_some() && self.next() == close {
                if scan_only {
                    return Ok(None);
                }
                return match self.groups.slot_of_number(number) {
                    Some(group) => Ok(Some(self.backreference(group))),
                    None => self.undefined_number(number),
                };
            }
        } else if close.is_none() && matches!(c, '1'..='9') {
            if self.has(RegexOptions::ECMA_SCRIPT) {
                if let Some(group) = self.scan_ecma_reference() {
                    return Ok((!scan_only).then(|| self.backreference(group)));
                }
            } else {
                let number = self.scan_decimal()?;
                if scan_only {
                    return Ok(None);
                }
                if let Some(group) = self.groups.slot_of_number(number) {
                    return Ok(Some(self.backreference(group)));
                }
                if number <= 9 {
                    return self.undefined_number(number);
                }
            }
        } else if close.is_some() && is_name_char(c) {
            let name = self.scan_name();
            if self.peek().is_some() && self.next() == close {
                if scan_only {
                    return Ok(None);
                }
                return match self.groups.slot_of_name(&name) {
                    Some(group) => Ok(Some(self.backreference(group))),
                    None => self.undefined_name(&name),
                };
            }
        }

        self.pos = start;
        let c = self.scan_char_escape()?;
        Ok((!scan_only).then(|| self.one(c)))
    }

    /// `\10` in ECMAScript: as many digits as make the number of a group
    /// that starts before here.
    fn scan_ecma_reference(&mut self) -> Option<usize> {
        let start = self.pos - 1;
        let mut found = None;
        let mut number = 0i32;
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            number = number.checked_mul(10)?.checked_add(digit as i32)?;
            if number > self.top_number {
                break;
            }
            if self.numbers.get(&number).is_some_and(|&pos| pos < start) {
                found = Some(number);
            }
            self.pos += 1;
        }
        // During the first pass no slots exist yet, and the caller ignores
        // the result.
        found.map(|number| self.groups.slot_of_number(number).unwrap_or(0))
    }

    fn scan_name(&mut self) -> String {
        let start = self.pos;
        while self.peek().is_some_and(is_name_char) {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    fn scan_decimal(&mut self) -> Result<i32> {
        match scan_decimal(&self.chars, &mut self.pos) {
            Some(value) => Ok(value),
            None => self.error(RegexParseError::QuantifierOrCaptureGroupOutOfRange, OUT_OF_RANGE),
        }
    }

    fn scan_octal(&mut self) -> u32 {
        let mut value = 0;
        for _ in 0..3 {
            let Some(digit) = self.peek().and_then(|c| c.to_digit(8)) else { break };
            self.pos += 1;
            value = value * 8 + digit;
            if self.has(RegexOptions::ECMA_SCRIPT) && value >= 0x20 {
                break;
            }
        }
        // The octal codes only go up to 255, whatever the digits say.
        value & 0xFF
    }

    fn scan_hex(&mut self, digits: usize) -> Result<u32> {
        let mut value = 0;
        let mut left = digits;
        if self.pos + digits <= self.chars.len() {
            while left > 0 {
                let digit = self.next().and_then(|c| c.to_digit(16));
                let Some(digit) = digit else { break };
                value = value * 16 + digit;
                left -= 1;
            }
        }
        if left > 0 {
            return self
                .error(RegexParseError::InsufficientOrInvalidHexDigits, "Insufficient or invalid hexadecimal digits.");
        }
        Ok(value)
    }

    /// `\uD83D\uDE00` is one character here, not two.
    fn scan_low_surrogate(&mut self, high: u32) -> u32 {
        if !(0xD800..0xDC00).contains(&high) || self.peek() != Some('\\') || self.peek_at(1) != Some('u') {
            return high;
        }
        let low = (2..6).try_fold(0, |value, ahead| Some(value * 16 + self.peek_at(ahead)?.to_digit(16)?));
        match low {
            Some(low @ 0xDC00..=0xDFFF) => {
                self.pos += 6;
                0x1_0000 + ((high - 0xD800) << 10) + (low - 0xDC00)
            }
            _ => high,
        }
    }

    fn scan_control(&mut self) -> Result<u32> {
        let Some(c) = self.next() else {
            return self.error(RegexParseError::MissingControlCharacter, "Missing control character.");
        };
        match (c.to_ascii_uppercase() as u32).wrapping_sub('@' as u32) {
            code @ 0..=0x1F => Ok(code),
            _ => self.error(RegexParseError::UnrecognizedControlCharacter, "Unrecognized control character."),
        }
    }

    /// The options in `(?imnsx-imnsx)`.
    fn scan_options(&mut self) {
        let mut off = false;
        while let Some(c) = self.peek() {
            let option = match c.to_ascii_lowercase() {
                '-' => {
                    off = true;
                    RegexOptions::NONE
                }
                '+' => {
                    off = false;
                    RegexOptions::NONE
                }
                'i' => RegexOptions::IGNORE_CASE,
                'm' => RegexOptions::MULTILINE,
                'n' => RegexOptions::EXPLICIT_CAPTURE,
                's' => RegexOptions::SINGLELINE,
                'x' => RegexOptions::IGNORE_PATTERN_WHITESPACE,
                _ => return,
            };
            if off {
                self.options &= !option;
            } else {
                self.options |= option;
            }
            self.pos += 1;
        }
    }

    /// The character an escape stands for. The caller has checked that the
    /// pattern doesn't end here.
    fn scan_char_escape(&mut self) -> Result<u32> {
        let Some(c) = self.next() else { return Ok('\\' as u32) };
        Ok(match c {
            '0'..='7' => {
                self.pos -= 1;
                self.scan_octal()
            }
            'x' => self.scan_hex(2)?,
            'u' => {
                let code = self.scan_hex(4)?;
                self.scan_low_surrogate(code)
            }
            'a' => 0x07,
            'b' => 0x08,
            'e' => 0x1B,
            'f' => 0x0C,
            'n' => 0x0A,
            'r' => 0x0D,
            't' => 0x09,
            'v' => 0x0B,
            'c' => self.scan_control()?,
            _ if !self.has(RegexOptions::ECMA_SCRIPT) && is_name_char(c) => {
                return self
                    .error(RegexParseError::UnrecognizedEscape, &format!("Unrecognized escape sequence \\{c}."));
            }
            _ => c as u32,
        })
    }

    /// The name in `\p{name}`.
    fn scan_property(&mut self) -> Result<String> {
        const INCOMPLETE: &str = "Incomplete \\p{X} character escape.";
        if self.pos + 2 >= self.chars.len() {
            return self.error(RegexParseError::InvalidUnicodePropertyEscape, INCOMPLETE);
        }
        if self.next() != Some('{') {
            return self.error(RegexParseError::MalformedUnicodePropertyEscape, "Malformed \\p{X} character escape.");
        }
        let start = self.pos;
        while self.peek().is_some_and(|c| is_name_char(c) || c == '-') {
            self.pos += 1;
        }
        let name = self.chars[start..self.pos].iter().collect();
        if self.next() != Some('}') {
            return self.error(RegexParseError::InvalidUnicodePropertyEscape, INCOMPLETE);
        }
        Ok(name)
    }

    /// Whether a quantifier starts here. A `{` that doesn't start `{n}`,
    /// `{n,}` or `{n,m}` is just a character.
    fn is_true_quantifier(&self) -> bool {
        match self.peek() {
            Some('*' | '+' | '?') => true,
            Some('{') => {
                let digits =
                    |from: usize| (from..).take_while(|&i| self.peek_at(i).is_some_and(|c| c.is_ascii_digit()));
                let min = digits(1).count();
                match self.peek_at(1 + min) {
                    _ if min == 0 => false,
                    Some('}') => true,
                    Some(',') => {
                        let max = digits(2 + min).count();
                        self.peek_at(2 + min + max) == Some('}')
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// The first pass: finds the groups, so that a reference can come before
    /// its group.
    fn count_groups(&mut self) -> Result<()> {
        let mut options_stack = Vec::new();
        self.note_number(0, 0);
        while let Some(c) = self.next() {
            let start = self.pos - 1;
            match c {
                '\\' => {
                    self.scan_backslash(true)?;
                }
                '#' if self.has(RegexOptions::IGNORE_PATTERN_WHITESPACE) => {
                    self.pos -= 1;
                    self.scan_blank()?;
                }
                '[' => {
                    self.scan_class(true)?;
                }
                ')' => {
                    if let Some(options) = options_stack.pop() {
                        self.options = options;
                    }
                }
                '(' if self.peek() == Some('?') && self.peek_at(1) == Some('#') => {
                    self.pos -= 1;
                    self.scan_blank()?;
                    self.ignore_next_paren = false;
                }
                '(' => {
                    options_stack.push(self.options);
                    if self.peek() == Some('?') {
                        self.pos += 1;
                        if matches!(self.peek(), Some('<' | '\'')) && self.peek_at(1).is_some() {
                            self.pos += 1;
                            match self.peek() {
                                Some('1'..='9') => {
                                    let number = self.scan_decimal()?;
                                    self.note_number(number, start);
                                }
                                Some(c) if c != '0' && is_name_char(c) => {
                                    let name = self.scan_name();
                                    self.note_name(&name, start);
                                }
                                _ => {}
                            }
                        } else {
                            self.scan_options();
                            match self.peek() {
                                Some(')') => {
                                    // `(?i)` applies to the rest of the group.
                                    self.pos += 1;
                                    options_stack.pop();
                                }
                                Some('(') => {
                                    // The test of a conditional doesn't capture.
                                    self.ignore_next_paren = true;
                                    continue;
                                }
                                _ => {}
                            }
                        }
                    } else if !self.has(RegexOptions::EXPLICIT_CAPTURE) && !self.ignore_next_paren {
                        self.note_number(self.next_number, start);
                        self.next_number += 1;
                    }
                    self.ignore_next_paren = false;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn note_number(&mut self, number: i32, pos: usize) {
        self.numbers.entry(number).or_insert(pos);
        self.top_number = self.top_number.max(number.saturating_add(1));
    }

    fn note_name(&mut self, name: &str, pos: usize) {
        if !self.names.contains_key(name) {
            let name: Arc<str> = name.into();
            self.name_list.push(name.clone());
            self.names.insert(name, pos as i32);
        }
    }

    /// Named groups get the numbers after the last unnamed one, skipping
    /// numbers the pattern uses.
    fn assign_names(&mut self) {
        let mut name_by_number: HashMap<i32, Arc<str>> = HashMap::new();
        for name in std::mem::take(&mut self.name_list) {
            while self.numbers.contains_key(&self.next_number) {
                self.next_number += 1;
            }
            let pos = self.names.get(&name).copied().unwrap_or(0);
            self.note_number(self.next_number, pos as usize);
            name_by_number.insert(self.next_number, name);
            self.next_number += 1;
        }
        let mut numbers: Vec<i32> = self.numbers.keys().copied().collect();
        numbers.sort_unstable();
        let names: Vec<Arc<str>> = numbers
            .iter()
            .map(|number| name_by_number.remove(number).unwrap_or_else(|| number.to_string().into()))
            .collect();
        let slots_by_name = names.iter().cloned().enumerate().map(|(slot, name)| (name, slot)).collect();
        self.groups = Groups { numbers, names, slots_by_name };
    }
}

/// The group being read. The first one is never closed by a `)`.
fn current(open: &mut [OpenGroup]) -> &mut OpenGroup {
    open.last_mut().expect("the pattern itself is a group")
}
