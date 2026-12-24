//! Finds loops that never need to give characters back, so that a failing
//! match doesn't try to. This is what keeps `\w+\s` fast, and most real
//! patterns out of trouble.

use crate::char_set::{CharSet, Shorthand, boundary_word_chars};
use crate::node::{Assertion, Atom, INFINITE, LoopMode, Node};

/// How many atoms a [`Follow`] collects before it stops looking.
const FOLLOW_LIMIT: usize = 32;

/// What can match right after some node.
#[derive(Clone, Default)]
struct Follow {
    /// The next character has to match one of these, unless a flag below
    /// says otherwise.
    atoms: Vec<Atom>,
    newline: bool,
    /// `\b` comes next.
    boundary: bool,
    /// The rest of the pattern matches wherever it starts, so the first way
    /// to get here is the one that counts.
    always: bool,
    /// Anything may follow.
    unknown: bool,
}

impl Follow {
    fn unknown() -> Self {
        Follow { unknown: true, ..Follow::default() }
    }

    fn end() -> Self {
        Follow { always: true, ..Follow::default() }
    }

    /// Either `self` or `other` follows.
    fn or(mut self, other: &Follow) -> Self {
        if self.unknown || other.unknown || self.atoms.len() + other.atoms.len() > FOLLOW_LIMIT {
            return Follow::unknown();
        }
        self.atoms.extend_from_slice(&other.atoms);
        self.newline |= other.newline;
        self.boundary |= other.boundary;
        self
    }

    /// Whether what follows fails before any character `atom` matches. A
    /// loop over `atom` then gains nothing by stopping early.
    fn excludes(&self, atom: &Atom, min: i32) -> bool {
        if self.unknown || self.always {
            return false;
        }
        !(self.newline && atom.contains('\n' as u32))
            && (!self.boundary || (min > 0 && is_word(atom)))
            && !self.atoms.iter().any(|next| next.overlaps(atom))
    }
}

/// Whether there is never a `\b` between two characters of `atom`.
fn is_word(atom: &Atom) -> bool {
    match atom {
        Atom::One(c) => boundary_word_chars().contains(*c),
        Atom::NotOne(_) => false,
        Atom::Set(set) => {
            let is_shorthand = std::sync::Arc::ptr_eq(set, &Shorthand::Word.set(false, false));
            is_shorthand || CharSet::is_subset_of(set, boundary_word_chars())
        }
    }
}

/// What can match first in a node, and whether the node also matches
/// without consuming, whatever comes next.
fn first(node: &Node) -> (Follow, bool) {
    // Recursive: the cases with more to them are apart, for small stack
    // frames.
    match node {
        Node::Concat { nodes, rtl: false } => first_of_concat(nodes),
        Node::Alternate(nodes) => first_of_alternate(nodes),
        Node::Loop { node, min, .. } => {
            let mut result = first(node);
            result.1 |= *min == 0;
            result
        }
        Node::Capture { node, uncapture: None, .. } | Node::Atomic(node) => first(node),
        Node::GroupConditional { yes, no, .. } => first_of_conditional(yes, no),
        leaf => first_of_leaf(leaf),
    }
}

fn first_of_concat(nodes: &[Node]) -> (Follow, bool) {
    let mut result = (Follow::default(), true);
    for node in nodes {
        let (next, nullable) = first(node);
        result.0 = result.0.or(&next);
        if !nullable {
            result.1 = false;
            break;
        }
    }
    result
}

fn first_of_alternate(nodes: &[Node]) -> (Follow, bool) {
    let mut result = (Follow::default(), false);
    for node in nodes {
        let (next, nullable) = first(node);
        result.0 = result.0.or(&next);
        result.1 |= nullable;
    }
    result
}

fn first_of_conditional(yes: &Node, no: &Node) -> (Follow, bool) {
    let ((yes, yes_nullable), (no, no_nullable)) = (first(yes), first(no));
    if yes_nullable == no_nullable {
        (yes.or(&no), yes_nullable)
    } else {
        // What comes next can follow, but not always.
        (Follow::unknown(), false)
    }
}

fn first_of_leaf(node: &Node) -> (Follow, bool) {
    let exactly = |atom| Follow { atoms: vec![atom], ..Follow::default() };
    match node {
        Node::Empty | Node::UpdateBumpalong => (Follow::default(), true),
        // No character can follow.
        Node::Nothing | Node::Assert(Assertion::End) => (Follow::default(), false),
        Node::Assert(Assertion::EndZ | Assertion::Eol) => (Follow { newline: true, ..Follow::default() }, false),
        Node::Assert(Assertion::Boundary) => (Follow { boundary: true, ..Follow::default() }, false),
        Node::Atom { atom, rtl: false } => (exactly(atom.clone()), false),
        Node::Multi { chars, rtl: false } => (exactly(Atom::One(chars[0])), false),
        Node::AtomLoop { atom, min, rtl: false, .. } => (exactly(atom.clone()), *min == 0),
        _ => (Follow::unknown(), false),
    }
}

/// Makes loops atomic where that can't change the result.
pub(crate) fn make_loops_atomic(root: &mut Node) {
    visit(root, &Follow::end());
}

fn visit(node: &mut Node, follow: &Follow) {
    match node {
        Node::AtomLoop { .. } => visit_atom_loop(node, follow),
        Node::Concat { nodes, rtl } => visit_concat(nodes, *rtl, follow),
        Node::Alternate(nodes) => nodes.iter_mut().for_each(|node| visit(node, follow)),
        Node::Loop { .. } => visit_loop(node, follow),
        // Popping a group can fail.
        Node::Capture { node, uncapture: Some(_), .. } => visit(node, &Follow::unknown()),
        Node::Capture { node, uncapture: None, .. } => visit(node, follow),
        // Whether these match is decided at their end, without what follows.
        Node::Look { node, .. } => visit(node, &Follow::end()),
        Node::Atomic(content) => {
            visit(content, &Follow::end());
            if matches!(**content, Node::Empty | Node::AtomLoop { mode: LoopMode::Atomic, .. }) {
                replace_with_content(node);
            }
        }
        Node::GroupConditional { yes, no, .. } => {
            visit(yes, follow);
            visit(no, follow);
        }
        Node::Conditional { test, yes, no } => {
            visit(test, &Follow::end());
            visit(yes, follow);
            visit(no, follow);
        }
        Node::Empty
        | Node::Nothing
        | Node::Assert(_)
        | Node::UpdateBumpalong
        | Node::Atom { .. }
        | Node::Multi { .. }
        | Node::Backreference { .. } => {}
    }
}

/// Replaces an atomic group or a loop with what is in it.
fn replace_with_content(node: &mut Node) {
    if let Node::Atomic(content) | Node::Loop { node: content, .. } = node {
        *node = std::mem::replace(&mut **content, Node::Empty);
    }
}

fn visit_atom_loop(node: &mut Node, follow: &Follow) {
    let Node::AtomLoop { atom, min, max, mode, rtl } = node else { return };
    if follow.always {
        // The first attempt is the one that counts: the longest for a greedy
        // loop, the shortest for a lazy one.
        if *mode == LoopMode::Lazy {
            *max = *min;
        }
        *mode = LoopMode::Atomic;
    } else if !*rtl && follow.excludes(atom, *min) {
        *mode = LoopMode::Atomic;
    }
    if *max == 0 {
        *node = Node::Empty;
    }
}

fn visit_concat(nodes: &mut [Node], rtl: bool, follow: &Follow) {
    if rtl {
        if let Some((last, nodes)) = nodes.split_last_mut() {
            visit(last, follow);
            nodes.iter_mut().for_each(|node| visit(node, &Follow::unknown()));
        }
        return;
    }
    let mut follow = follow.clone();
    for node in nodes.iter_mut().rev() {
        let (mut before, nullable) = first(node);
        visit(node, &follow);
        if nullable {
            before = before.or(&follow);
            before.always = follow.always;
        }
        follow = before;
    }
}

fn visit_loop(node: &mut Node, follow: &Follow) {
    let Node::Loop { node: body, min, max, lazy } = node else { return };
    if *lazy && follow.always {
        *max = *min;
    }
    match (*min, *max) {
        (_, 0) => *node = Node::Empty,
        (min, 1) => {
            visit(body, follow);
            if min == 1 {
                replace_with_content(node);
            }
        }
        (min, _) => {
            // The next iteration can follow too.
            let (first, nullable) = first(body);
            let mut next = first.or(follow);
            next.always = follow.always && (min <= 1 || nullable);
            // Otherwise the end follows some iterations and not others.
            next.unknown |= follow.always && !next.always;
            visit(body, &next);
        }
    }
}

/// After a leading `\w*`, moves the start of the next attempt past the
/// characters it took: an attempt that starts among them would only repeat
/// this one's steps. Without this, `\w+@` takes quadratic time on a long
/// word. `uses_groups` is whether the pattern depends on what a group
/// captured, which does differ by where an attempt starts.
pub(crate) fn skip_leading_loop(root: &mut Node, uses_groups: bool) {
    let mut node = root;
    // In an atomic group a lazy loop stops where the group first matches, so
    // it hasn't tried what a later start would try. A greedy one has: it
    // comes back from the end, through the same places.
    let mut atomic = false;
    loop {
        match node {
            Node::Atomic(inner) => {
                atomic = true;
                node = inner;
            }
            Node::Capture { node: inner, group: Some(0), .. } => node = inner,
            Node::Capture { node: inner, uncapture: None, .. } if !uses_groups => node = inner,
            Node::Concat { nodes, rtl: false } => {
                if is_endless_loop(&nodes[0], uses_groups, atomic) {
                    nodes.insert(1, Node::UpdateBumpalong);
                    return;
                }
                node = &mut nodes[0];
            }
            _ => return,
        }
    }
}

fn is_endless_loop(node: &Node, uses_groups: bool, atomic: bool) -> bool {
    match node {
        Node::AtomLoop { max: INFINITE, mode, rtl: false, .. } => !(atomic && *mode == LoopMode::Lazy),
        Node::Atomic(inner) => is_endless_loop(inner, uses_groups, true),
        Node::Capture { node: inner, uncapture: None, .. } if !uses_groups => {
            is_endless_loop(inner, uses_groups, atomic)
        }
        _ => false,
    }
}

/// Whether anything in the pattern reads or pops a group.
pub(crate) fn uses_groups(node: &Node) -> bool {
    match node {
        Node::Backreference { .. } | Node::GroupConditional { .. } | Node::Capture { uncapture: Some(_), .. } => true,
        Node::Concat { nodes, .. } | Node::Alternate(nodes) => nodes.iter().any(uses_groups),
        Node::Loop { node, .. } | Node::Capture { node, .. } | Node::Atomic(node) | Node::Look { node, .. } => {
            uses_groups(node)
        }
        Node::Conditional { test, yes, no } => uses_groups(test) || uses_groups(yes) || uses_groups(no),
        _ => false,
    }
}
