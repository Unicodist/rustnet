//! Finds where the next match could start, without running the pattern, like
//! .NET's `RegexFindOptimizations`. It may stop at places where nothing
//! matches but never passes one where something does.

use aho_corasick::{AhoCorasick, MatchKind};
use memchr::memmem::Finder;

use crate::literals::{Prefixes, first_bytes, leading_anchor, min_length, prefixes};
use crate::node::{Assertion, INFINITE, Node};
use crate::program::{ByteSet, Matcher};
use crate::text::{decode, previous_position};

#[derive(Debug)]
enum Strategy {
    /// Every position.
    All,
    Anchor(Assertion),
    /// One of the texts every match starts with.
    Texts(TextFinder),
    /// A first byte in the set.
    Bytes(Box<ByteSet>),
    /// The pattern starts with an endless loop over `matcher`, then one of
    /// `texts`: finds the text, then goes back over the loop.
    AfterLoop {
        matcher: Matcher,
        min: usize,
        texts: TextFinder,
    },
}

#[derive(Debug)]
enum TextFinder {
    One(u8),
    Two(u8, u8),
    Three(u8, u8, u8),
    Text(Box<Finder<'static>>),
    Any(Box<AhoCorasick>),
}

impl TextFinder {
    fn new(prefixes: Prefixes) -> Option<Self> {
        let mut texts = prefixes.texts;
        if texts.is_empty() || texts.iter().any(Vec::is_empty) {
            return None;
        }
        texts.sort_unstable();
        texts.dedup();
        // `ab` finds everything `abc` does.
        texts.dedup_by(|longer, shorter| longer.starts_with(shorter));
        if let [text] = texts.as_slice() {
            if text.len() > 1 {
                return Some(Self::Text(Box::new(Finder::new(text).into_owned())));
            }
        }
        if texts.iter().all(|text| text.len() == 1) {
            match *texts.iter().map(|text| text[0]).collect::<Vec<u8>>() {
                [a] => return Some(Self::One(a)),
                [a, b] => return Some(Self::Two(a, b)),
                [a, b, c] => return Some(Self::Three(a, b, c)),
                _ => return None,
            }
        }
        AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostFirst)
            .build(&texts)
            .ok()
            .map(|finder| Self::Any(Box::new(finder)))
    }

    #[inline]
    fn find(&self, text: &[u8], pos: usize) -> Option<usize> {
        let rest = &text[pos..];
        let found = match self {
            Self::One(a) => memchr::memchr(*a, rest),
            Self::Two(a, b) => memchr::memchr2(*a, *b, rest),
            Self::Three(a, b, c) => memchr::memchr3(*a, *b, *c, rest),
            Self::Text(finder) => finder.find(rest),
            Self::Any(finder) => finder.find(rest).map(|found| found.start()),
        };
        found.map(|index| pos + index)
    }
}

#[derive(Debug)]
pub(crate) struct Search {
    strategy: Strategy,
    /// In bytes.
    min_length: usize,
}

impl Search {
    pub fn new(root: &Node, rtl: bool) -> Self {
        let min_length = min_length(root);
        if rtl {
            return Search { strategy: Strategy::All, min_length };
        }
        let strategy = if let Some(anchor) = leading_anchor(root) {
            Strategy::Anchor(anchor)
        } else if let Some(texts) = TextFinder::new(prefixes(root)) {
            Strategy::Texts(texts)
        } else if let Some(strategy) = after_loop(root) {
            strategy
        } else {
            match first_bytes(root) {
                Some(set) if set.iter().take(128).any(|&possible| !possible) => Strategy::Bytes(set),
                _ => Strategy::All,
            }
        };
        Search { strategy, min_length }
    }

    /// The first place a match can start, from `pos` on. `start` is where
    /// `\G` matches.
    #[inline]
    pub fn next(&self, text: &[u8], pos: usize, start: usize) -> Option<usize> {
        if text.len() - pos < self.min_length {
            return None;
        }
        match &self.strategy {
            Strategy::All => Some(pos),
            Strategy::Texts(texts) => texts.find(text, pos),
            Strategy::Bytes(set) => text[pos..].iter().position(|&byte| set[usize::from(byte)]).map(|i| pos + i),
            Strategy::Anchor(anchor) => match anchor {
                Assertion::Beginning => (pos == 0).then_some(0),
                Assertion::Start => (pos <= start).then_some(start),
                Assertion::End => Some(text.len()),
                Assertion::EndZ => {
                    let last_line_break = text.len() - usize::from(text.last() == Some(&b'\n'));
                    Some(if pos <= last_line_break { last_line_break } else { text.len() })
                }
                Assertion::Bol if pos > 0 && text[pos - 1] != b'\n' => {
                    memchr::memchr(b'\n', &text[pos..]).map(|index| pos + index + 1)
                }
                _ => Some(pos),
            },
            Strategy::AfterLoop { matcher, min, texts } => {
                let mut from = pos;
                // The last text found, and what was before it. A later run
                // that reaches it continues there, so that none of the text
                // is gone over twice.
                let mut last: Option<(usize, usize, usize)> = None;
                loop {
                    let found = texts.find(text, from)?;
                    let mut start = found;
                    let mut count = 0;
                    while start > pos {
                        if let Some((_, first, before)) = last.filter(|&(at, ..)| at == start) {
                            start = first;
                            count += before;
                            break;
                        }
                        let previous = previous_position(text, start);
                        if !matcher.matches(decode(text, previous).0) {
                            break;
                        }
                        start = previous;
                        count += 1;
                    }
                    if count >= *min {
                        return Some(start);
                    }
                    last = Some((found, start, count));
                    from = found + 1;
                }
            }
        }
    }

    /// Whether there is not enough text left of `pos` for a match that
    /// reads right to left.
    pub fn is_too_short_before(&self, pos: usize) -> bool {
        pos < self.min_length
    }
}

/// Handles patterns like `\w+@`.
fn after_loop(root: &Node) -> Option<Strategy> {
    let mut node = root;
    let nodes = loop {
        match node {
            Node::Capture { node: inner, .. } | Node::Atomic(inner) => node = inner,
            Node::Concat { nodes, rtl: false } => break nodes,
            _ => return None,
        }
    };
    let mut first = &nodes[0];
    let (atom, min) = loop {
        match first {
            Node::Capture { node: inner, uncapture: None, .. } | Node::Atomic(inner) => first = inner,
            Node::AtomLoop { atom, min, max: INFINITE, rtl: false, .. } => break (atom, *min),
            _ => return None,
        }
    };
    let mut rest = Prefixes { texts: vec![Vec::new()], exact: true };
    for node in &nodes[1..] {
        if !rest.exact {
            break;
        }
        rest = rest.then(&prefixes(node));
    }
    Some(Strategy::AfterLoop { matcher: Matcher::new(atom), min: min as usize, texts: TextFinder::new(rest)? })
}
