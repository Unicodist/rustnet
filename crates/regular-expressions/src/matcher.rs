//! Runs a [`Program`] against a text: .NET's backtracking interpreter
//! (`RegexInterpreter.cs`), on UTF-8 and with its loops specialized.
//!
//! Three stacks hold the state. `track` has the places to go back to: the
//! operands an instruction saved, then the instruction, whose `retry` then
//! undoes or varies what it did. `stack` holds the marks of the groups and
//! loops being matched. `crawl` lists the captures made, so that going back
//! can remove them.

use std::time::Instant;

use crate::char_set::boundary_word_chars;
use crate::node::{Assertion, INFINITE};
use crate::program::{Inst, Matcher, Program};
use crate::search::Search;
use crate::text::{decode, next_position, previous_position};
use crate::unicode::equals_ignore_case;

/// The time ran out.
#[derive(Debug)]
pub(crate) struct TimedOut;

/// How many steps are taken between looks at the clock. Whatever can happen
/// again and again counts as one: going back, repeating a group, starting.
const STEPS_PER_CHECK: usize = 256;

/// Going over this many bytes at once counts as a step too.
const BYTES_PER_STEP: usize = 64;

/// The mark of a loop that hasn't started an iteration.
const NO_MARK: usize = usize::MAX;

/// The captures of one group, as .NET keeps them during a match: pairs of
/// start and length. A balancing group adds a pair of negative numbers,
/// which point at the pair that is current after the pop.
type Captures = Vec<isize>;

/// The memory a match needs, kept from one match to the next.
#[derive(Default, Debug)]
pub(crate) struct Runner {
    track: Vec<usize>,
    stack: Vec<usize>,
    crawl: Vec<usize>,
    captures: Vec<Captures>,
    balancing: bool,
    /// Where the last match stopped. The next one starts here.
    pub end: usize,
    /// The steps since the last look at the clock. Kept between matches, as
    /// one deadline can be for many short ones.
    steps: usize,
}

/// Above this many entries the memory of a match is not kept.
const MAX_KEPT: usize = 1 << 16;

impl Runner {
    /// Looks for a match from `pos` on. `start` is where `\G` matches.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        program: &Program,
        search: &Search,
        text: &str,
        mut pos: usize,
        start: usize,
        rtl: bool,
        groups: usize,
        deadline: Option<Instant>,
    ) -> Result<bool, TimedOut> {
        self.captures.resize_with(groups, Vec::new);
        let text = text.as_bytes();
        loop {
            self.steps += 1;
            if rtl {
                if search.is_too_short_before(pos) {
                    return Ok(false);
                }
            } else {
                match search.next(text, pos, start) {
                    Some(next) => {
                        self.steps += (next - pos) / BYTES_PER_STEP;
                        pos = next;
                    }
                    None => return Ok(false),
                }
            }
            self.track.clear();
            self.stack.clear();
            self.crawl.clear();
            self.captures.iter_mut().for_each(Vec::clear);
            self.balancing = false;
            let mut attempt = Attempt { runner: self, program, text, pos, start, deadline, pc: 0 };
            attempt.check_time()?;
            let matched = attempt.run()?;
            // Where a leading loop said to go on, after a failure.
            pos = attempt.pos;
            if matched {
                self.end = pos;
                self.tidy();
                return Ok(true);
            }
            if rtl {
                if pos == 0 {
                    return Ok(false);
                }
                pos = previous_position(text, pos);
            } else {
                if pos == text.len() {
                    return Ok(false);
                }
                pos = next_position(text, pos);
            }
        }
    }

    /// Lets go of the memory of an unusually large match.
    pub fn shrink(&mut self) {
        for stack in [&mut self.track, &mut self.stack, &mut self.crawl] {
            if stack.capacity() > MAX_KEPT {
                *stack = Vec::new();
            }
        }
        for captures in &mut self.captures {
            if captures.capacity() > MAX_KEPT {
                *captures = Vec::new();
            }
        }
    }

    /// The start and length of every capture of `group`, after a match.
    pub fn captures(&self, group: usize) -> impl ExactSizeIterator<Item = (usize, usize)> + DoubleEndedIterator + '_ {
        self.captures[group].chunks_exact(2).map(|pair| (pair[0] as usize, pair[1] as usize))
    }

    /// Start and length of the whole match.
    pub fn bounds(&self) -> (usize, usize) {
        (self.captures[0][0] as usize, self.captures[0][1] as usize)
    }

    /// Removes the captures that balancing groups popped, and their
    /// markers.
    fn tidy(&mut self) {
        if !self.balancing {
            return;
        }
        for captures in &mut self.captures {
            let mut kept = 0;
            for index in 0..captures.len() {
                if captures[index] < 0 {
                    kept -= 1;
                } else {
                    captures[kept] = captures[index];
                    kept += 1;
                }
            }
            captures.truncate(kept);
        }
    }

    fn is_matched(&self, group: usize) -> bool {
        // -2 is the length of a marker with nothing left below it.
        self.captures[group].last().is_some_and(|&length| length != -2)
    }

    /// Start and length of the current capture of `group`, which is
    /// matched.
    fn current(&self, group: usize) -> (usize, usize) {
        let captures = &self.captures[group];
        let resolve = |value: isize| if value >= 0 { value } else { captures[(-3 - value) as usize] };
        (resolve(captures[captures.len() - 2]) as usize, resolve(captures[captures.len() - 1]) as usize)
    }

    fn capture(&mut self, group: usize, start: usize, end: usize) {
        let (start, end) = (start.min(end), start.max(end));
        self.crawl.push(group);
        self.captures[group].extend([start as isize, (end - start) as isize]);
    }

    /// Ends a balancing group: pops `uncapture`, and captures what lies
    /// between that capture and this group. Nothing if the capture lies
    /// ahead, as it can with `RightToLeft` or after a lookahead: .NET stores
    /// a negative length then, and drops it at the end of the match. Returns
    /// whether it has captured.
    fn transfer_capture(&mut self, group: Option<usize>, uncapture: usize, start: usize, end: usize) -> bool {
        let (mut start, mut end) = (start.min(end), start.max(end));
        let (popped_start, length) = self.current(uncapture);
        let popped_end = popped_start + length;
        if start >= popped_end {
            end = start;
            start = popped_end;
        } else if end <= popped_start {
            start = popped_start;
        } else {
            end = end.min(popped_end);
            start = start.max(popped_start);
        }
        self.crawl.push(uncapture);
        self.balance(uncapture);
        match group {
            Some(group) if start <= end => {
                self.crawl.push(group);
                self.captures[group].extend([start as isize, (end - start) as isize]);
                true
            }
            _ => false,
        }
    }

    /// Makes the capture before the current one current, by adding a marker
    /// that points at it.
    fn balance(&mut self, group: usize) {
        self.balancing = true;
        let captures = &mut self.captures[group];
        let mut target = captures.len() as isize - 2;
        if captures[target as usize] < 0 {
            target = -3 - captures[target as usize];
        }
        target -= 2;
        let marker = if target >= 0 && captures[target as usize] < 0 {
            [captures[target as usize], captures[target as usize + 1]]
        } else {
            [-3 - target, -4 - target]
        };
        captures.extend(marker);
    }

    /// Takes back the last capture.
    fn uncapture(&mut self) {
        if let Some(group) = self.crawl.pop() {
            let captures = &mut self.captures[group];
            captures.truncate(captures.len() - 2);
        }
    }

    fn uncapture_to(&mut self, crawl: usize) {
        while self.crawl.len() > crawl {
            self.uncapture();
        }
    }
}

/// One try at one position.
struct Attempt<'a> {
    runner: &'a mut Runner,
    program: &'a Program,
    text: &'a [u8],
    pos: usize,
    start: usize,
    deadline: Option<Instant>,
    pc: usize,
}

/// What an instruction leads to.
enum Flow {
    /// The next instruction.
    Next,
    Jump(usize),
    Fail,
}

impl Attempt<'_> {
    /// Saves the way back to this instruction. `second` picks which of its
    /// two ways of going back.
    #[inline(always)]
    fn save<const N: usize>(&mut self, operands: [usize; N], second: bool) {
        self.runner.track.extend_from_slice(&operands);
        self.runner.track.push(self.pc << 1 | usize::from(second));
    }

    /// The operands of the instruction going back, in the order they were
    /// saved. The stacks are balanced, as each `save` has its `restore`.
    #[inline(always)]
    fn restore<const N: usize>(&mut self) -> [usize; N] {
        take(&mut self.runner.track)
    }

    #[inline(always)]
    fn pop<const N: usize>(&mut self) -> [usize; N] {
        take(&mut self.runner.stack)
    }

    #[inline(always)]
    fn push<const N: usize>(&mut self, marks: [usize; N]) {
        self.runner.stack.extend_from_slice(&marks);
    }

    fn run(&mut self) -> Result<bool, TimedOut> {
        loop {
            let mut flow = match self.program.code[self.pc] {
                Inst::Stop => return Ok(!self.runner.captures[0].is_empty()),
                inst => self.execute(inst),
            };
            loop {
                match flow {
                    Flow::Next => {
                        self.check_time()?;
                        self.pc += 1;
                    }
                    Flow::Jump(target) => {
                        if target <= self.pc {
                            self.runner.steps += 1;
                            self.check_time()?;
                        }
                        self.pc = target;
                    }
                    Flow::Fail => {
                        self.runner.steps += 1;
                        self.check_time()?;
                        let [saved] = self.restore();
                        self.pc = saved >> 1;
                        flow = self.retry(self.program.code[self.pc], saved & 1 != 0);
                        continue;
                    }
                }
                break;
            }
        }
    }

    /// Counts going over `bytes` of the text at once.
    #[inline(always)]
    fn count_bytes(&mut self, bytes: usize) {
        self.runner.steps += bytes / BYTES_PER_STEP;
    }

    #[inline(always)]
    fn check_time(&mut self) -> Result<(), TimedOut> {
        if self.runner.steps < STEPS_PER_CHECK { Ok(()) } else { self.look_at_clock() }
    }

    #[cold]
    fn look_at_clock(&mut self) -> Result<(), TimedOut> {
        self.runner.steps = 0;
        match self.deadline {
            Some(deadline) if Instant::now() >= deadline => Err(TimedOut),
            _ => Ok(()),
        }
    }

    #[inline(always)]
    fn starts_with_one_of(&self, first: Option<usize>) -> bool {
        first.is_none_or(|set| {
            self.text.get(self.pos).is_some_and(|&byte| self.program.byte_sets[set][usize::from(byte)])
        })
    }

    #[inline(always)]
    fn execute(&mut self, inst: Inst) -> Flow {
        match inst {
            Inst::Stop | Inst::Nothing => return Flow::Fail,
            Inst::Goto(target) => return Flow::Jump(target),
            Inst::Lazybranch { other, first } => {
                if !self.starts_with_one_of(first) {
                    return Flow::Jump(other);
                }
                self.save([self.pos], false);
            }
            Inst::TestBackreference(group) => {
                if !self.runner.is_matched(group) {
                    return Flow::Fail;
                }
            }
            Inst::Setmark => {
                self.push([self.pos]);
                self.save([], false);
            }
            Inst::Nullmark => {
                self.push([NO_MARK]);
                self.save([], false);
            }
            Inst::Getmark => {
                let [mark] = self.pop();
                self.save([mark], false);
                self.pos = mark;
            }
            Inst::Capturemark { group, uncapture } => {
                if uncapture.is_some_and(|group| !self.runner.is_matched(group)) {
                    return Flow::Fail;
                }
                let [mark] = self.pop();
                let mut transferred = false;
                match (group, uncapture) {
                    (group, Some(uncapture)) => {
                        transferred = self.runner.transfer_capture(group, uncapture, mark, self.pos);
                    }
                    (Some(group), None) => self.runner.capture(group, mark, self.pos),
                    (None, None) => {}
                }
                self.save([mark], transferred);
            }
            Inst::Branchmark { body, first } => {
                let [mark] = self.pop();
                if self.pos != mark && self.starts_with_one_of(first) {
                    self.save([mark, self.pos], false);
                    self.push([self.pos]);
                    return Flow::Jump(body);
                }
                // An empty iteration ends the loop.
                self.save([mark], true);
            }
            Inst::Lazybranchmark { .. } => {
                let [mark] = self.pop();
                if self.pos != mark {
                    let mark = if mark == NO_MARK { self.pos } else { mark };
                    self.save([mark, self.pos], false);
                } else {
                    // An empty iteration ends the loop.
                    self.save([mark, NO_MARK], false);
                }
            }
            Inst::Setcount(count) => {
                self.push([self.pos, count as usize]);
                self.save([], false);
            }
            Inst::Nullcount(count) => {
                self.push([NO_MARK, count as usize]);
                self.save([], false);
            }
            Inst::Branchcount { body, limit, first } => {
                let [mark, count] = self.pop();
                let iterations = count as i64;
                let ends =
                    iterations >= limit || (iterations >= 0 && (self.pos == mark || !self.starts_with_one_of(first)));
                if !ends {
                    self.save([mark], false);
                    self.push([self.pos, (iterations + 1) as usize]);
                    return Flow::Jump(body);
                }
                self.save([mark, count], true);
            }
            Inst::Lazybranchcount { body, .. } => {
                let [mark, count] = self.pop();
                let iterations = count as i64;
                if iterations < 0 {
                    self.save([mark], true);
                    self.push([self.pos, (iterations + 1) as usize]);
                    return Flow::Jump(body);
                }
                self.save([mark, count, self.pos], false);
            }
            Inst::Setjump => {
                self.push([self.runner.track.len(), self.runner.crawl.len()]);
                self.save([], false);
            }
            Inst::Backjump => {
                let [track, crawl] = self.pop();
                self.runner.track.truncate(track);
                self.runner.uncapture_to(crawl);
                return Flow::Fail;
            }
            Inst::Forejump => {
                let [track, crawl] = self.pop();
                self.runner.track.truncate(track);
                self.save([crawl], false);
            }
            Inst::Assert(assertion) => {
                if !self.holds(assertion) {
                    return Flow::Fail;
                }
            }
            Inst::UpdateBumpalong => {
                // The first entry is where this attempt started.
                let start = &mut self.runner.track[0];
                *start = (*start).max(self.pos);
            }
            Inst::Byte(byte) => {
                if self.text.get(self.pos) != Some(&byte) {
                    return Flow::Fail;
                }
                self.pos += 1;
            }
            Inst::Literal { literal, rtl } => {
                let literal = &*self.program.literals[literal];
                if rtl {
                    if !self.text[..self.pos].ends_with(literal) {
                        return Flow::Fail;
                    }
                    self.pos -= literal.len();
                } else {
                    if !self.text[self.pos..].starts_with(literal) {
                        return Flow::Fail;
                    }
                    self.pos += literal.len();
                }
            }
            Inst::One { matcher, rtl } => {
                let matcher = &self.program.matchers[matcher];
                match self.step(matcher, self.pos, rtl) {
                    Some(pos) => self.pos = pos,
                    None => return Flow::Fail,
                }
            }
            Inst::Repeat { matcher, count, rtl } => {
                let matcher = &self.program.matchers[matcher];
                let from = self.pos;
                for _ in 0..count {
                    match self.step(matcher, self.pos, rtl) {
                        Some(pos) => self.pos = pos,
                        None => {
                            self.count_bytes(from.abs_diff(self.pos));
                            return Flow::Fail;
                        }
                    }
                }
                self.count_bytes(from.abs_diff(self.pos));
            }
            Inst::Loop { matcher, max, atomic, rtl, .. } => {
                let from = self.pos;
                self.pos = self.take_while(&self.program.matchers[matcher], from, max, rtl);
                self.count_bytes(from.abs_diff(self.pos));
                if !atomic && self.pos != from {
                    self.save([from, self.pos], false);
                }
            }
            Inst::Lazy { max, rtl, .. } => {
                let at_end = if rtl { self.pos == 0 } else { self.pos == self.text.len() };
                if !at_end {
                    self.save([max as usize, self.pos], false);
                }
            }
            Inst::Backreference { group, ignore_case, rtl } => {
                if self.runner.is_matched(group) {
                    let (start, length) = self.runner.current(group);
                    self.count_bytes(length);
                    match self.match_text(start, start + length, ignore_case, rtl) {
                        Some(pos) => self.pos = pos,
                        None => return Flow::Fail,
                    }
                } else if !self.program.ecma {
                    return Flow::Fail;
                }
            }
        }
        Flow::Next
    }

    /// Goes back to an instruction to undo it, or to try its other way.
    #[inline(always)]
    fn retry(&mut self, inst: Inst, second: bool) -> Flow {
        match (inst, second) {
            (Inst::Lazybranch { other, .. }, _) => {
                [self.pos] = self.restore();
                Flow::Jump(other)
            }
            (Inst::Setmark | Inst::Nullmark, _) => {
                let [_] = self.pop();
                Flow::Fail
            }
            (Inst::Getmark, _) => {
                let mark: [usize; 1] = self.restore();
                self.push(mark);
                Flow::Fail
            }
            (Inst::Capturemark { .. }, transferred) => {
                let mark: [usize; 1] = self.restore();
                self.push(mark);
                self.runner.uncapture();
                if transferred {
                    self.runner.uncapture();
                }
                Flow::Fail
            }
            (Inst::Branchmark { .. }, false) => {
                let [mark, pos] = self.restore();
                let [_] = self.pop();
                self.pos = pos;
                self.save([mark], true);
                Flow::Next
            }
            (Inst::Branchmark { .. }, true) => {
                let mark: [usize; 1] = self.restore();
                self.push(mark);
                Flow::Fail
            }
            (Inst::Lazybranchmark { body }, false) => {
                let [mark, pos] = self.restore();
                if pos == NO_MARK {
                    self.push([mark]);
                    return Flow::Fail;
                }
                self.save([mark], true);
                self.push([pos]);
                self.pos = pos;
                Flow::Jump(body)
            }
            (Inst::Lazybranchmark { .. }, true) => {
                let [_] = self.pop();
                let mark: [usize; 1] = self.restore();
                self.push(mark);
                Flow::Fail
            }
            (Inst::Setcount(_) | Inst::Nullcount(_) | Inst::Setjump, _) => {
                let [_, _] = self.pop();
                Flow::Fail
            }
            (Inst::Branchcount { .. }, false) => {
                let [mark] = self.restore();
                let [pos, count] = self.pop();
                if count as i64 > 0 {
                    self.pos = pos;
                    self.save([mark, count - 1], true);
                    return Flow::Next;
                }
                self.push([mark, (count as i64 - 1) as usize]);
                Flow::Fail
            }
            (Inst::Branchcount { .. }, true) => {
                let marks: [usize; 2] = self.restore();
                self.push(marks);
                Flow::Fail
            }
            (Inst::Lazybranchcount { body, limit }, false) => {
                let [mark, count, pos] = self.restore();
                if (count as i64) < limit && pos != mark {
                    self.pos = pos;
                    self.push([pos, count + 1]);
                    self.save([mark], true);
                    return Flow::Jump(body);
                }
                self.push([mark, count]);
                Flow::Fail
            }
            (Inst::Lazybranchcount { .. }, true) => {
                let [mark] = self.restore();
                let [_, count] = self.pop();
                self.push([mark, (count as i64 - 1) as usize]);
                Flow::Fail
            }
            (Inst::Forejump, _) => {
                let [crawl] = self.restore();
                self.runner.uncapture_to(crawl);
                Flow::Fail
            }
            (Inst::Loop { rtl, next, .. }, _) => {
                let [from, last] = self.restore();
                let pos = match next {
                    // Straight to where what comes next can match.
                    Some(byte) => {
                        let index = memchr::memrchr(byte, &self.text[from..last]);
                        self.count_bytes(last - index.map_or(from, |index| from + index));
                        match index {
                            Some(index) => from + index,
                            None => return Flow::Fail,
                        }
                    }
                    None if rtl => next_position(self.text, last),
                    None => previous_position(self.text, last),
                };
                if pos != from {
                    self.save([from, pos], false);
                }
                self.pos = pos;
                Flow::Next
            }
            (Inst::Lazy { matcher, rtl, next, .. }, _) => {
                let [mut left, from] = self.restore();
                let mut pos = from;
                let matcher = &self.program.matchers[matcher];
                loop {
                    match self.step(matcher, pos, rtl) {
                        Some(next) => pos = next,
                        None => {
                            self.count_bytes(from.abs_diff(pos));
                            return Flow::Fail;
                        }
                    }
                    if left != INFINITE as usize {
                        left -= 1;
                    }
                    let can_match = next.is_none_or(|byte| self.text.get(pos) == Some(&byte));
                    if left == 0 || can_match {
                        break;
                    }
                }
                self.count_bytes(from.abs_diff(pos));
                let at_end = if rtl { pos == 0 } else { pos == self.text.len() };
                if left > 0 && !at_end {
                    self.save([left, pos], false);
                }
                self.pos = pos;
                Flow::Next
            }
            // The rest never saves a way back.
            _ => Flow::Fail,
        }
    }

    /// Where the character at `pos` ends, if `matcher` matches it.
    #[inline(always)]
    fn step(&self, matcher: &Matcher, pos: usize, rtl: bool) -> Option<usize> {
        if rtl {
            if pos == 0 {
                return None;
            }
            let previous = previous_position(self.text, pos);
            matcher.matches(decode(self.text, previous).0).then_some(previous)
        } else {
            if pos == self.text.len() {
                return None;
            }
            let (c, next) = decode(self.text, pos);
            matcher.matches(c).then_some(next)
        }
    }

    /// Where the run of characters `matcher` matches ends, after at most
    /// `max`.
    #[inline(always)]
    fn take_while(&self, matcher: &Matcher, mut pos: usize, max: i32, rtl: bool) -> usize {
        if !rtl && max == INFINITE {
            let rest = &self.text[pos..];
            match matcher {
                Matcher::Any => return self.text.len(),
                Matcher::NotByte(byte) => {
                    return memchr::memchr(*byte, rest).map_or(self.text.len(), |index| pos + index);
                }
                Matcher::Byte(byte) => {
                    return pos + rest.iter().take_while(|&other| other == byte).count();
                }
                Matcher::Set(set) => {
                    while let Some(&byte) = self.text.get(pos) {
                        if byte < 0x80 {
                            if !set.contains_ascii(byte) {
                                break;
                            }
                            pos += 1;
                        } else {
                            let (c, next) = decode(self.text, pos);
                            if !set.contains(c) {
                                break;
                            }
                            pos = next;
                        }
                    }
                    return pos;
                }
            }
        }
        for _ in 0..max {
            match self.step(matcher, pos, rtl) {
                Some(next) => pos = next,
                None => break,
            }
        }
        pos
    }

    /// Matches the text `start..end` again here.
    fn match_text(&self, start: usize, end: usize, ignore_case: bool, rtl: bool) -> Option<usize> {
        let expected = &self.text[start..end];
        if !ignore_case {
            return if rtl {
                self.text[..self.pos].ends_with(expected).then(|| self.pos - expected.len())
            } else {
                self.text[self.pos..].starts_with(expected).then(|| self.pos + expected.len())
            };
        }
        let mut pos = self.pos;
        if rtl {
            let mut from = end;
            while from > start {
                if pos == 0 {
                    return None;
                }
                from = previous_position(self.text, from);
                pos = previous_position(self.text, pos);
                if !equals_ignore_case(decode(self.text, from).0, decode(self.text, pos).0) {
                    return None;
                }
            }
        } else {
            let mut from = start;
            while from < end {
                if pos == self.text.len() {
                    return None;
                }
                let (expected, next_from) = decode(self.text, from);
                let (actual, next) = decode(self.text, pos);
                if !equals_ignore_case(expected, actual) {
                    return None;
                }
                (from, pos) = (next_from, next);
            }
        }
        Some(pos)
    }

    fn holds(&self, assertion: Assertion) -> bool {
        let (text, pos) = (self.text, self.pos);
        match assertion {
            Assertion::Bol => pos == 0 || text[pos - 1] == b'\n',
            Assertion::Eol => pos == text.len() || text[pos] == b'\n',
            Assertion::Boundary => self.is_boundary(is_word),
            Assertion::NonBoundary => !self.is_boundary(is_word),
            Assertion::EcmaBoundary => self.is_boundary(is_ecma_word),
            Assertion::NonEcmaBoundary => !self.is_boundary(is_ecma_word),
            Assertion::Beginning => pos == 0,
            Assertion::Start => pos == self.start,
            Assertion::EndZ => pos == text.len() || (pos + 1 == text.len() && text[pos] == b'\n'),
            Assertion::End => pos == text.len(),
        }
    }

    #[inline(always)]
    fn is_boundary(&self, is_word: impl Fn(u32) -> bool) -> bool {
        let before = self.pos > 0 && is_word(decode(self.text, previous_position(self.text, self.pos)).0);
        let after = self.pos < self.text.len() && is_word(decode(self.text, self.pos).0);
        before != after
    }
}

#[inline(always)]
fn is_word(c: u32) -> bool {
    if c < 0x80 { (c as u8).is_ascii_alphanumeric() || c == u32::from(b'_') } else { boundary_word_chars().contains(c) }
}

fn is_ecma_word(c: u32) -> bool {
    (c < 0x80 && is_word(c)) || c == 0x130
}

/// Removes the last `N` entries, which are there: pushes and pops are
/// paired.
#[inline(always)]
fn take<const N: usize>(stack: &mut Vec<usize>) -> [usize; N] {
    let rest = stack.len() - N;
    let mut entries = [0; N];
    entries.copy_from_slice(&stack[rest..]);
    stack.truncate(rest);
    entries
}
