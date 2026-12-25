//! The syntax tree. The constructors simplify as they build, so the tree
//! the later stages see has no empty, nested or splittable parts that
//! would only cost time; none of it changes what a pattern matches.

use std::sync::Arc;

use crate::char_set::CharSet;

/// No upper limit in a quantifier: .NET's `int.MaxValue`.
pub(crate) const INFINITE: i32 = i32::MAX;

/// Matches exactly one character.
#[derive(Clone, Debug)]
pub(crate) enum Atom {
    One(u32),
    NotOne(u32),
    Set(Arc<CharSet>),
}

impl Atom {
    /// The simplest atom for a set, or `None` if nothing is in it.
    pub fn from_set(set: Arc<CharSet>) -> Option<Atom> {
        if set.is_empty() {
            None
        } else if let Some(c) = set.single() {
            Some(Atom::One(c))
        } else if let Some(c) = set.single_missing() {
            Some(Atom::NotOne(c))
        } else {
            Some(Atom::Set(set))
        }
    }

    pub fn contains(&self, c: u32) -> bool {
        match self {
            Atom::One(one) => *one == c,
            Atom::NotOne(one) => *one != c,
            Atom::Set(set) => set.contains(c),
        }
    }

    /// Whether some character matches both.
    pub fn overlaps(&self, other: &Atom) -> bool {
        match (self, other) {
            (Atom::One(c), other) | (other, Atom::One(c)) => other.contains(*c),
            // A set with one character is `One`, so `Set` has at least two.
            (Atom::NotOne(_), _) | (_, Atom::NotOne(_)) => true,
            (Atom::Set(a), Atom::Set(b)) => a.overlaps(b),
        }
    }

    fn matches_the_same(&self, other: &Atom) -> bool {
        match (self, other) {
            (Atom::One(a), Atom::One(b)) | (Atom::NotOne(a), Atom::NotOne(b)) => a == b,
            (Atom::Set(a), Atom::Set(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LoopMode {
    Greedy,
    Lazy,
    /// Takes as much as it can and never gives any back.
    Atomic,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Assertion {
    /// `^` with `Multiline`
    Bol,
    /// `$` with `Multiline`
    Eol,
    /// `\b`
    Boundary,
    /// `\B`
    NonBoundary,
    EcmaBoundary,
    NonEcmaBoundary,
    /// `\A`, or `^`
    Beginning,
    /// `\G`
    Start,
    /// `\Z`, or `$`
    EndZ,
    /// `\z`
    End,
}

/// `rtl` nodes consume text towards its beginning.
#[derive(Debug)]
pub(crate) enum Node {
    /// Matches without consuming.
    Empty,
    /// Never matches.
    Nothing,
    Assert(Assertion),
    /// See [`crate::optimize`].
    UpdateBumpalong,
    Atom {
        atom: Atom,
        rtl: bool,
    },
    /// Two or more characters in a row.
    Multi {
        chars: Vec<u32>,
        rtl: bool,
    },
    AtomLoop {
        atom: Atom,
        min: i32,
        max: i32,
        mode: LoopMode,
        rtl: bool,
    },
    Backreference {
        group: usize,
        ignore_case: bool,
        rtl: bool,
    },
    /// In the order they run: reversed if `rtl`.
    Concat {
        nodes: Vec<Node>,
        rtl: bool,
    },
    Alternate(Vec<Node>),
    Loop {
        node: Box<Node>,
        min: i32,
        max: i32,
        lazy: bool,
    },
    /// `group` is where to capture, `uncapture` the group a balancing group
    /// pops.
    Capture {
        node: Box<Node>,
        group: Option<usize>,
        uncapture: Option<usize>,
    },
    Atomic(Box<Node>),
    Look {
        node: Box<Node>,
        negative: bool,
    },
    /// `(?(1)yes|no)`
    GroupConditional {
        group: usize,
        yes: Box<Node>,
        no: Box<Node>,
    },
    /// `(?(test)yes|no)`
    Conditional {
        test: Box<Node>,
        yes: Box<Node>,
        no: Box<Node>,
    },
}

impl Node {
    pub fn one(c: u32, rtl: bool) -> Node {
        Node::Atom { atom: Atom::One(c), rtl }
    }

    pub fn set(set: Arc<CharSet>, rtl: bool) -> Node {
        Atom::from_set(set).map_or(Node::Nothing, |atom| Node::Atom { atom, rtl })
    }

    /// `nodes` in the order they run.
    pub fn concat(nodes: Vec<Node>, rtl: bool) -> Node {
        let mut result: Vec<Node> = Vec::with_capacity(nodes.len());
        for node in nodes {
            match node {
                Node::Concat { nodes, rtl: inner } if inner == rtl => {
                    nodes.into_iter().for_each(|node| push_joined(&mut result, node));
                }
                node => push_joined(&mut result, node),
            }
        }
        if result.iter().any(|node| matches!(node, Node::Nothing)) {
            return Node::Nothing;
        }
        match result.len() {
            0 => Node::Empty,
            1 => result.remove(0),
            _ => Node::Concat { nodes: result, rtl },
        }
    }

    pub fn alternate(nodes: Vec<Node>) -> Node {
        let mut result: Vec<Node> = Vec::with_capacity(nodes.len());
        for node in nodes {
            match node {
                Node::Alternate(nodes) => result.extend(nodes),
                node => result.push(node),
            }
        }
        result.retain(|node| !matches!(node, Node::Nothing));
        join_single_characters(&mut result);
        match result.len() {
            0 => Node::Nothing,
            1 => result.remove(0),
            _ => Node::Alternate(result),
        }
    }

    /// `self{min,max}`
    pub fn repeat(self, lazy: bool, min: i32, max: i32) -> Node {
        if max == 0 {
            return Node::Empty;
        }
        if min == 1 && max == 1 {
            return self;
        }
        match self {
            Node::Empty => Node::Empty,
            Node::Nothing => {
                if min == 0 {
                    Node::Empty
                } else {
                    Node::Nothing
                }
            }
            Node::Atom { atom, rtl } => {
                let mode = if lazy { LoopMode::Lazy } else { LoopMode::Greedy };
                Node::AtomLoop { atom, min, max, mode, rtl }
            }
            // An assertion holds as often as it is asked.
            assertion @ (Node::Assert(_) | Node::Look { negative: true, .. }) => {
                if min == 0 {
                    Node::Empty
                } else {
                    assertion
                }
            }
            // (?:a+)* is a*, but (?:a{2,3})* can't be a single loop.
            Node::AtomLoop { atom, min: inner_min, max: inner_max, mode, rtl }
                if (mode == LoopMode::Lazy) == lazy
                    && mode != LoopMode::Atomic
                    && can_multiply(min, inner_min, inner_max) =>
            {
                Node::AtomLoop { atom, min: multiply(inner_min, min), max: multiply(inner_max, max), mode, rtl }
            }
            Node::Loop { node, min: inner_min, max: inner_max, lazy: inner_lazy }
                if inner_lazy == lazy && can_multiply(min, inner_min, inner_max) =>
            {
                Node::Loop { node, min: multiply(inner_min, min), max: multiply(inner_max, max), lazy }
            }
            node => Node::Loop { node: Box::new(node), min, max, lazy },
        }
    }

    pub fn atomic(self) -> Node {
        match self {
            node @ (Node::Empty | Node::Nothing | Node::Atomic(_)) => node,
            node => Node::Atomic(Box::new(node)),
        }
    }
}

/// Whether every number of repetitions that nested loops allow is also
/// allowed by one loop with their bounds multiplied.
fn can_multiply(outer_min: i32, inner_min: i32, inner_max: i32) -> bool {
    !(outer_min == 0 && inner_min > 1) && i64::from(inner_max) >= i64::from(inner_min) * 2
}

fn multiply(a: i32, b: i32) -> i32 {
    a.saturating_mul(b)
}

/// Adds `a + b` for loop bounds, where `INFINITE` stays infinite. `None` if
/// a finite sum is too large.
fn add_bounds(a: i32, b: i32) -> Option<i32> {
    if a == INFINITE || b == INFINITE {
        return Some(INFINITE);
    }
    a.checked_add(b).filter(|&sum| sum < INFINITE)
}

/// Appends `node`, joining it to the one before it where one node can do
/// the work of both.
fn push_joined(nodes: &mut Vec<Node>, node: Node) {
    if matches!(node, Node::Empty) {
        return;
    }
    let Some(last) = nodes.last_mut() else {
        nodes.push(node);
        return;
    };
    // Text: `a` then `b` is `ab`.
    if let (Some((_, rtl)), Some((next, next_rtl))) = (as_text(last), as_text(&node)) {
        if rtl == next_rtl {
            let next = next.to_vec();
            if let Node::Atom { atom: Atom::One(c), .. } = *last {
                *last = Node::Multi { chars: vec![c], rtl };
            }
            if let Node::Multi { chars, .. } = last {
                let at = if rtl { 0 } else { chars.len() };
                chars.splice(at..at, next);
            }
            return;
        }
    }
    // The same character again: `\d\d*` is `\d+`.
    if let (Some(a), Some(b)) = (as_loop(last), as_loop(&node)) {
        let mode = match (a.mode, b.mode) {
            (Some(x), Some(y)) if x == y => Some(x),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => Some(LoopMode::Greedy),
            _ => None,
        };
        if let Some(mode) = mode.filter(|&mode| mode != LoopMode::Atomic) {
            if a.rtl == b.rtl && a.atom.matches_the_same(b.atom) {
                if let (Some(min), Some(max)) = (add_bounds(a.min, b.min), add_bounds(a.max, b.max)) {
                    if min != INFINITE {
                        *last = Node::AtomLoop { atom: a.atom.clone(), min, max, mode, rtl: a.rtl };
                        return;
                    }
                }
            }
        }
    }
    nodes.push(node);
}

fn as_text(node: &Node) -> Option<(&[u32], bool)> {
    match node {
        Node::Atom { atom: Atom::One(c), rtl } => Some((std::slice::from_ref(c), *rtl)),
        Node::Multi { chars, rtl } => Some((chars, *rtl)),
        _ => None,
    }
}

struct AsLoop<'a> {
    atom: &'a Atom,
    min: i32,
    max: i32,
    /// `None` if it is a plain atom, which can join either kind of loop.
    mode: Option<LoopMode>,
    rtl: bool,
}

fn as_loop(node: &Node) -> Option<AsLoop<'_>> {
    match node {
        Node::Atom { atom, rtl } => Some(AsLoop { atom, min: 1, max: 1, mode: None, rtl: *rtl }),
        Node::AtomLoop { atom, min, max, mode, rtl } => {
            Some(AsLoop { atom, min: *min, max: *max, mode: Some(*mode), rtl: *rtl })
        }
        _ => None,
    }
}

/// `a|b|[c-e]` is `[a-e]`.
fn join_single_characters(nodes: &mut Vec<Node>) {
    let mut result: Vec<Node> = Vec::with_capacity(nodes.len());
    let mut run: Vec<Atom> = Vec::new();
    let mut run_rtl = false;
    for node in nodes.drain(..) {
        match node {
            Node::Atom { atom, rtl } => {
                if !run.is_empty() && rtl != run_rtl {
                    flush_run(&mut result, &mut run, run_rtl);
                }
                run_rtl = rtl;
                run.push(atom);
            }
            node => {
                flush_run(&mut result, &mut run, run_rtl);
                result.push(node);
            }
        }
    }
    flush_run(&mut result, &mut run, run_rtl);
    *nodes = result;
}

fn flush_run(result: &mut Vec<Node>, run: &mut Vec<Atom>, rtl: bool) {
    if run.len() < 2 {
        result.extend(run.pop().map(|atom| Node::Atom { atom, rtl }));
        return;
    }
    result.push(Node::set(Arc::new(CharSet::union(run.iter())), rtl));
    run.clear();
}
