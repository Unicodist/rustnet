//! Turns the tree into the instructions the matcher runs, like .NET's
//! `RegexWriter`.

use std::sync::Arc;

use crate::char_set::CharSet;
use crate::literals::first_bytes;
use crate::node::{Assertion, Atom, INFINITE, LoopMode, Node};
use crate::text::encode;

/// Matches one character of the text.
#[derive(Debug)]
pub(crate) enum Matcher {
    Any,
    /// One ASCII character.
    Byte(u8),
    /// Any character but this ASCII one.
    NotByte(u8),
    Set(Arc<CharSet>),
}

impl Matcher {
    pub fn new(atom: &Atom) -> Matcher {
        match atom {
            Atom::One(c @ 0..=0x7F) => Matcher::Byte(*c as u8),
            Atom::NotOne(c @ 0..=0x7F) => Matcher::NotByte(*c as u8),
            Atom::Set(set) if set.is_any() => Matcher::Any,
            Atom::Set(set) => Matcher::Set(set.clone()),
            other => Matcher::Set(Arc::new(CharSet::union(std::iter::once(other)))),
        }
    }

    #[inline(always)]
    pub fn matches(&self, c: u32) -> bool {
        match self {
            Matcher::Any => true,
            Matcher::Byte(byte) => c == u32::from(*byte),
            Matcher::NotByte(byte) => c != u32::from(*byte),
            Matcher::Set(set) => set.contains(c),
        }
    }
}

/// The bytes a part of the pattern can start with.
pub(crate) type ByteSet = [bool; 256];

/// The names follow .NET's `RegexOpcode`. A `usize` operand of a jump is an
/// index into [`Program::code`]; `matcher`, `literal` and `first` are
/// indexes into its tables.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Inst {
    Stop,
    Nothing,
    Goto(usize),
    /// Tries the next instruction, then `other`. Goes straight to `other`
    /// when the next byte is not in `first`.
    Lazybranch {
        other: usize,
        first: Option<usize>,
    },
    TestBackreference(usize),
    Setmark,
    Nullmark,
    Getmark,
    Capturemark {
        group: Option<usize>,
        uncapture: Option<usize>,
    },
    Branchmark {
        body: usize,
        first: Option<usize>,
    },
    Lazybranchmark {
        body: usize,
    },
    Setcount(i64),
    Nullcount(i64),
    /// `limit` counts from when the minimum is reached.
    Branchcount {
        body: usize,
        limit: i64,
        first: Option<usize>,
    },
    Lazybranchcount {
        body: usize,
        limit: i64,
    },
    Setjump,
    Backjump,
    Forejump,
    Assert(Assertion),
    UpdateBumpalong,
    Byte(u8),
    Literal {
        literal: usize,
        rtl: bool,
    },
    One {
        matcher: usize,
        rtl: bool,
    },
    Repeat {
        matcher: usize,
        count: i32,
        rtl: bool,
    },
    /// `next` is the byte that has to follow, when there is only one.
    Loop {
        matcher: usize,
        max: i32,
        atomic: bool,
        rtl: bool,
        next: Option<u8>,
    },
    Lazy {
        matcher: usize,
        max: i32,
        rtl: bool,
        next: Option<u8>,
    },
    Backreference {
        group: usize,
        ignore_case: bool,
        rtl: bool,
    },
}

#[derive(Debug)]
pub(crate) struct Program {
    pub code: Vec<Inst>,
    pub matchers: Vec<Matcher>,
    pub literals: Vec<Box<[u8]>>,
    pub byte_sets: Vec<Box<ByteSet>>,
    /// Whether a backreference to a group that hasn't captured matches, as
    /// in ECMAScript.
    pub ecma: bool,
}

pub(crate) fn compile(root: &Node, ecma: bool) -> Program {
    let mut compiler = Compiler {
        program: Program { code: Vec::new(), matchers: Vec::new(), literals: Vec::new(), byte_sets: Vec::new(), ecma },
    };
    let start = compiler.emit(Inst::Lazybranch { other: 0, first: None });
    compiler.node(root);
    compiler.patch(start);
    compiler.emit(Inst::Stop);
    compiler.find_next_bytes();
    compiler.program
}

struct Compiler {
    program: Program,
}

impl Compiler {
    fn emit(&mut self, inst: Inst) -> usize {
        self.program.code.push(inst);
        self.program.code.len() - 1
    }

    fn here(&self) -> usize {
        self.program.code.len()
    }

    /// Makes the jump at `index` go to the next instruction.
    fn patch(&mut self, index: usize) {
        let here = self.here();
        match &mut self.program.code[index] {
            Inst::Goto(target) | Inst::Lazybranch { other: target, .. } => *target = here,
            other => unreachable!("{other:?} is not a jump"),
        }
    }

    fn matcher(&mut self, atom: &Atom) -> usize {
        let matcher = Matcher::new(atom);
        let existing = self.program.matchers.iter().rposition(|other| match (other, &matcher) {
            (Matcher::Set(a), Matcher::Set(b)) => Arc::ptr_eq(a, b),
            _ => false,
        });
        existing.unwrap_or_else(|| {
            self.program.matchers.push(matcher);
            self.program.matchers.len() - 1
        })
    }

    /// The bytes `node` can start with, if that rules any out.
    fn first(&mut self, node: &Node) -> Option<usize> {
        let set = first_bytes(node)?;
        if set.iter().all(|&possible| possible) {
            return None;
        }
        self.program.byte_sets.push(set);
        Some(self.program.byte_sets.len() - 1)
    }

    fn literal(&mut self, chars: &[u32], rtl: bool) {
        match encode(chars) {
            Some(bytes) if bytes.len() == 1 && !rtl => {
                self.emit(Inst::Byte(bytes[0]));
            }
            Some(bytes) => {
                self.program.literals.push(bytes.into_boxed_slice());
                self.emit(Inst::Literal { literal: self.program.literals.len() - 1, rtl });
            }
            None => {
                self.emit(Inst::Nothing);
            }
        }
    }

    fn node(&mut self, node: &Node) {
        // Recursive: the cases with more to them are apart, for small stack
        // frames.
        match node {
            Node::Concat { nodes, .. } => nodes.iter().for_each(|node| self.node(node)),
            Node::Alternate(nodes) => self.alternate(nodes),
            Node::Loop { node, min, max, lazy } => self.repeat(node, *min, *max, *lazy),
            Node::Capture { node, group, uncapture } => {
                self.emit(Inst::Setmark);
                self.node(node);
                self.emit(Inst::Capturemark { group: *group, uncapture: *uncapture });
            }
            Node::Atomic(node) => {
                self.emit(Inst::Setjump);
                self.node(node);
                self.emit(Inst::Forejump);
            }
            Node::Look { node, negative: false } => {
                self.emit(Inst::Setjump);
                self.emit(Inst::Setmark);
                self.node(node);
                self.emit(Inst::Getmark);
                self.emit(Inst::Forejump);
            }
            Node::Look { node, negative: true } => {
                self.emit(Inst::Setjump);
                let branch = self.emit(Inst::Lazybranch { other: 0, first: None });
                self.node(node);
                self.emit(Inst::Backjump);
                self.patch(branch);
                self.emit(Inst::Forejump);
            }
            Node::GroupConditional { group, yes, no } => self.group_conditional(*group, yes, no),
            Node::Conditional { test, yes, no } => self.conditional(test, yes, no),
            leaf => self.leaf(leaf),
        }
    }

    fn leaf(&mut self, node: &Node) {
        match node {
            Node::Empty => {}
            Node::Nothing => {
                self.emit(Inst::Nothing);
            }
            Node::Assert(assertion) => {
                self.emit(Inst::Assert(*assertion));
            }
            Node::UpdateBumpalong => {
                self.emit(Inst::UpdateBumpalong);
            }
            Node::Atom { atom: Atom::One(c), rtl } => self.literal(&[*c], *rtl),
            Node::Atom { atom, rtl } => {
                let matcher = self.matcher(atom);
                self.emit(Inst::One { matcher, rtl: *rtl });
            }
            Node::Multi { chars, rtl } => self.literal(chars, *rtl),
            Node::AtomLoop { atom, min, max, mode, rtl } => {
                let matcher = self.matcher(atom);
                let rtl = *rtl;
                if *min > 0 {
                    self.emit(Inst::Repeat { matcher, count: *min, rtl });
                }
                if max > min {
                    let max = if *max == INFINITE { INFINITE } else { max - min };
                    self.emit(match mode {
                        LoopMode::Lazy => Inst::Lazy { matcher, max, rtl, next: None },
                        mode => Inst::Loop { matcher, max, atomic: *mode == LoopMode::Atomic, rtl, next: None },
                    });
                }
            }
            Node::Backreference { group, ignore_case, rtl } => {
                self.emit(Inst::Backreference { group: *group, ignore_case: *ignore_case, rtl: *rtl });
            }
            // The others are not leaves.
            _ => {}
        }
    }

    fn alternate(&mut self, nodes: &[Node]) {
        let mut ends = Vec::with_capacity(nodes.len());
        for (index, node) in nodes.iter().enumerate() {
            if index + 1 == nodes.len() {
                self.node(node);
            } else {
                let first = self.first(node);
                let branch = self.emit(Inst::Lazybranch { other: 0, first });
                self.node(node);
                ends.push(self.emit(Inst::Goto(0)));
                self.patch(branch);
            }
        }
        ends.into_iter().for_each(|end| self.patch(end));
    }

    fn repeat(&mut self, node: &Node, min: i32, max: i32, lazy: bool) {
        let counted = max < INFINITE || min > 1;
        self.emit(match (counted, min == 0) {
            (true, true) => Inst::Nullcount(0),
            (true, false) => Inst::Setcount(1 - i64::from(min)),
            (false, true) => Inst::Nullmark,
            (false, false) => Inst::Setmark,
        });
        let skip = (min == 0).then(|| self.emit(Inst::Goto(0)));
        let body = self.here();
        self.node(node);
        if let Some(skip) = skip {
            self.patch(skip);
        }
        let limit = if max == INFINITE { i64::MAX } else { i64::from(max - min) };
        let first = if lazy { None } else { self.first(node) };
        self.emit(match (counted, lazy) {
            (true, false) => Inst::Branchcount { body, limit, first },
            (true, true) => Inst::Lazybranchcount { body, limit },
            (false, false) => Inst::Branchmark { body, first },
            (false, true) => Inst::Lazybranchmark { body },
        });
    }

    fn group_conditional(&mut self, group: usize, yes: &Node, no: &Node) {
        self.emit(Inst::Setjump);
        let branch = self.emit(Inst::Lazybranch { other: 0, first: None });
        self.emit(Inst::TestBackreference(group));
        self.emit(Inst::Forejump);
        self.node(yes);
        let end = self.emit(Inst::Goto(0));
        self.patch(branch);
        self.emit(Inst::Forejump);
        self.node(no);
        self.patch(end);
    }

    fn conditional(&mut self, test: &Node, yes: &Node, no: &Node) {
        self.emit(Inst::Setjump);
        self.emit(Inst::Setmark);
        let branch = self.emit(Inst::Lazybranch { other: 0, first: None });
        self.node(test);
        self.emit(Inst::Getmark);
        self.emit(Inst::Forejump);
        self.node(yes);
        let end = self.emit(Inst::Goto(0));
        self.patch(branch);
        self.emit(Inst::Getmark);
        self.emit(Inst::Forejump);
        self.node(no);
        self.patch(end);
    }

    /// Fills in `next` for the loops before a literal.
    fn find_next_bytes(&mut self) {
        let mut byte = None;
        for index in (0..self.program.code.len()).rev() {
            byte = match &mut self.program.code[index] {
                Inst::Loop { rtl: false, next, .. } | Inst::Lazy { rtl: false, next, .. } => {
                    *next = byte;
                    None
                }
                Inst::Byte(first) => Some(*first),
                Inst::Literal { literal, rtl: false } => Some(self.program.literals[*literal][0]),
                // These neither move nor jump.
                Inst::Setmark | Inst::Capturemark { .. } | Inst::UpdateBumpalong => byte,
                _ => None,
            };
        }
    }
}
