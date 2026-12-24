//! Looks at a pattern for text and characters every match starts with.

use crate::node::{Assertion, Atom, Node};
use crate::program::ByteSet;
use crate::text::encode;
use crate::unicode::MAX_CHAR;

/// How many alternative texts [`prefixes`] returns at most.
const MAX_PREFIXES: usize = 32;
/// Sets with more characters than this are not spelled out as text.
const MAX_SET_CHARS: u32 = 8;
/// Longer prefixes are no more selective.
const MAX_PREFIX_LEN: usize = 32;

/// Texts one of which every match starts with. `exact` is whether they are
/// all that the node can match, so that more text can be added.
pub(crate) struct Prefixes {
    pub texts: Vec<Vec<u8>>,
    pub exact: bool,
}

impl Prefixes {
    fn none() -> Self {
        Prefixes { texts: vec![Vec::new()], exact: false }
    }

    fn zero_width() -> Self {
        Prefixes { texts: vec![Vec::new()], exact: true }
    }

    /// `self` then `next`.
    pub fn then(self, next: &Prefixes) -> Prefixes {
        let grows = next.texts.iter().any(|text| !text.is_empty());
        if !self.exact || self.texts.len() * next.texts.len() > MAX_PREFIXES {
            return Prefixes { exact: false, ..self };
        }
        if grows && self.texts.iter().any(|text| text.len() >= MAX_PREFIX_LEN) {
            return Prefixes { exact: false, ..self };
        }
        let texts = self
            .texts
            .iter()
            .flat_map(|text| next.texts.iter().map(move |more| [text.as_slice(), more.as_slice()].concat()))
            .collect();
        Prefixes { texts, exact: next.exact }
    }
}

/// `node` consumes left to right.
pub(crate) fn prefixes(node: &Node) -> Prefixes {
    match node {
        Node::Empty | Node::Assert(_) | Node::UpdateBumpalong | Node::Look { .. } => Prefixes::zero_width(),
        Node::Atom { atom, .. } => atom_texts(atom),
        Node::Multi { chars, .. } => match encode(chars) {
            Some(text) => Prefixes { texts: vec![text], exact: true },
            None => Prefixes::none(),
        },
        Node::AtomLoop { atom, min, max, .. } => repeat(atom_texts(atom), *min, min == max),
        Node::Loop { node, min, max, .. } => {
            if *min == 0 {
                Prefixes::none()
            } else {
                repeat(prefixes(node), *min, min == max)
            }
        }
        Node::Concat { nodes, .. } => {
            let mut result = Prefixes::zero_width();
            for node in nodes {
                if !result.exact {
                    break;
                }
                result = result.then(&prefixes(node));
            }
            result
        }
        Node::Alternate(nodes) => {
            let mut result = Prefixes { texts: Vec::new(), exact: true };
            for node in nodes {
                let branch = prefixes(node);
                result.texts.extend(branch.texts);
                result.exact &= branch.exact;
                if result.texts.len() > MAX_PREFIXES {
                    return Prefixes::none();
                }
            }
            result
        }
        Node::Capture { node, .. } | Node::Atomic(node) => prefixes(node),
        Node::Nothing | Node::Backreference { .. } | Node::GroupConditional { .. } | Node::Conditional { .. } => {
            Prefixes::none()
        }
    }
}

fn repeat(once: Prefixes, min: i32, exactly: bool) -> Prefixes {
    if min == 0 {
        return Prefixes::none();
    }
    let mut result = Prefixes::zero_width();
    for _ in 0..min {
        result = result.then(&once);
        if !result.exact {
            break;
        }
        // Nothing but assertions: more rounds change nothing.
        if result.texts.iter().all(Vec::is_empty) {
            break;
        }
    }
    result.exact &= exactly;
    result
}

fn atom_texts(atom: &Atom) -> Prefixes {
    let chars = match atom {
        Atom::One(c) => Some(vec![*c]),
        Atom::NotOne(_) => None,
        Atom::Set(set) => set.chars(MAX_SET_CHARS),
    };
    let texts: Option<Vec<Vec<u8>>> = chars.map(|chars| chars.iter().filter_map(|&c| encode(&[c])).collect());
    match texts {
        Some(texts) if !texts.is_empty() => Prefixes { texts, exact: true },
        _ => Prefixes::none(),
    }
}

/// The bytes a match of `node` can start with. `None` if it may match
/// without consuming anything, or that is not known.
pub(crate) fn first_bytes(node: &Node) -> Option<Box<ByteSet>> {
    let mut set = Box::new([false; 256]);
    collect_first_bytes(node, &mut set).then_some(set)
}

/// Whether `node` always consumes something, starting with a byte in `set`.
fn collect_first_bytes(node: &Node, set: &mut ByteSet) -> bool {
    match node {
        Node::Nothing => true,
        Node::Atom { atom, rtl: false } => {
            atom_bytes(atom, set);
            true
        }
        Node::Multi { chars, rtl: false } => {
            atom_bytes(&Atom::One(chars[0]), set);
            true
        }
        Node::AtomLoop { atom, min, rtl: false, .. } => {
            atom_bytes(atom, set);
            *min > 0
        }
        // At the first node that surely consumes, everything that can come
        // first is in.
        Node::Concat { nodes, rtl: false } => {
            for node in nodes {
                if collect_first_bytes(node, set) {
                    return true;
                }
                if !is_transparent(node) {
                    return false;
                }
            }
            false
        }
        Node::Alternate(nodes) => {
            // Every branch has to add its bytes.
            let mut all = true;
            for node in nodes {
                all &= collect_first_bytes(node, set);
            }
            all
        }
        Node::Loop { node, min, .. } => collect_first_bytes(node, set) && *min > 0,
        Node::Capture { node, .. } | Node::Atomic(node) => collect_first_bytes(node, set),
        _ => false,
    }
}

/// Whether [`collect_first_bytes`] has found all the bytes `node` can start
/// with even when `node` can match nothing.
fn is_transparent(node: &Node) -> bool {
    match node {
        Node::Empty | Node::Nothing | Node::Assert(_) | Node::UpdateBumpalong | Node::Look { .. } => true,
        Node::Atom { rtl, .. } | Node::Multi { rtl, .. } | Node::AtomLoop { rtl, .. } => !rtl,
        Node::Concat { nodes, rtl } => !rtl && nodes.iter().all(is_transparent),
        Node::Alternate(nodes) => nodes.iter().all(is_transparent),
        Node::Loop { node, .. } | Node::Capture { node, .. } | Node::Atomic(node) => is_transparent(node),
        Node::Backreference { .. } | Node::GroupConditional { .. } | Node::Conditional { .. } => false,
    }
}

/// Adds the first bytes of the characters `atom` matches.
fn atom_bytes(atom: &Atom, set: &mut ByteSet) {
    let mut add = |first: u32, last: u32| {
        // The first bytes grow with the characters. Between those of ASCII
        // and the others are the bytes that no character starts with.
        for byte in lead_byte(first)..=lead_byte(last) {
            set[usize::from(byte)] |= !matches!(byte, 0x80..=0xBF);
        }
    };
    match atom {
        Atom::One(c) => add(*c, *c),
        Atom::NotOne(c) => {
            if *c > 0 {
                add(0, c - 1);
            }
            if *c < MAX_CHAR {
                add(c + 1, MAX_CHAR);
            }
        }
        Atom::Set(chars) => chars.ranges().iter().for_each(|&(first, last)| add(first, last)),
    }
}

fn lead_byte(c: u32) -> u8 {
    match c {
        0..=0x7F => c as u8,
        0x80..=0x7FF => 0xC0 | (c >> 6) as u8,
        0x800..=0xFFFF => 0xE0 | (c >> 12) as u8,
        _ => 0xF0 | (c >> 18) as u8,
    }
}

/// The assertion every match starts with, if that limits where it can start.
pub(crate) fn leading_anchor(node: &Node) -> Option<Assertion> {
    match node {
        Node::Assert(
            assertion @ (Assertion::Beginning | Assertion::Start | Assertion::End | Assertion::EndZ | Assertion::Bol),
        ) => Some(*assertion),
        Node::Concat { nodes, .. } => leading_anchor(&nodes[0]),
        Node::Capture { node, .. } | Node::Atomic(node) => leading_anchor(node),
        Node::Alternate(nodes) => {
            let anchor = leading_anchor(&nodes[0])?;
            nodes[1..].iter().all(|node| leading_anchor(node) == Some(anchor)).then_some(anchor)
        }
        _ => None,
    }
}

/// The length in bytes every match has at least.
pub(crate) fn min_length(node: &Node) -> usize {
    match node {
        Node::Atom { atom, .. } => atom_length(atom),
        Node::Multi { chars, .. } => chars.iter().map(|&c| char_length(c)).sum(),
        Node::AtomLoop { atom, min, .. } => atom_length(atom).saturating_mul(*min as usize),
        Node::Concat { nodes, .. } => nodes.iter().fold(0, |total: usize, node| total.saturating_add(min_length(node))),
        Node::Alternate(nodes) => nodes.iter().map(min_length).min().unwrap_or(0),
        Node::Loop { node, min, .. } => min_length(node).saturating_mul(*min as usize),
        Node::Capture { node, .. } | Node::Atomic(node) => min_length(node),
        Node::GroupConditional { yes, no, .. } | Node::Conditional { yes, no, .. } => {
            min_length(yes).min(min_length(no))
        }
        _ => 0,
    }
}

fn atom_length(atom: &Atom) -> usize {
    match atom {
        Atom::One(c) => char_length(*c),
        Atom::NotOne(_) => 1,
        Atom::Set(set) => set.ranges().first().map_or(1, |range| char_length(range.0)),
    }
}

fn char_length(c: u32) -> usize {
    match c {
        0..=0x7F => 1,
        0x80..=0x7FF => 2,
        0x800..=0xFFFF => 3,
        _ => 4,
    }
}
