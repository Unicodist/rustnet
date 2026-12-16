//! The time zone engine: a zone is a timeline of [`Period`]s, each a UTC
//! range with one UTC offset. Recorded history (TZif transitions) is stored
//! as periods; recurring rules (a POSIX TZ footer, Windows registry data or
//! a custom zone's adjustment rules) generate periods per year on demand,
//! which are cached like .NET's `TimeZoneInfo.Cache`.
//!
//! The local-time queries follow .NET 11's `TimeZoneInfo.Cache.cs`: for a
//! local time `L`, a period matches when `L - offset` lies inside it; two
//! matches mean an ambiguous time (standard time is preferred), none means an
//! invalid time.

use crate::date_time::{MAX_TICKS, date_to_days};
use crate::{DateTime, TimeSpan};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, RwLock};

const TICKS_PER_DAY: i64 = TimeSpan::TICKS_PER_DAY;

/// A UTC range `[start, end]` (both inclusive) with one offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Period {
    pub start: i64,
    pub end: i64,
    /// The full UTC offset in ticks.
    pub offset: i64,
    pub dst: bool,
}

impl Period {
    fn contains(&self, ticks: i64) -> bool {
        self.start <= ticks && ticks <= self.end
    }
}

/// Which day of a year a recurring transition falls on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
pub(crate) enum DateRule {
    /// The `week`th (1–4, or 5 for last) `day_of_week` (0 = Sunday) of `month`.
    Floating { month: u32, week: u32, day_of_week: u32 },
    /// `day` of `month`, clamped to the month's length.
    Fixed { month: u32, day: u32 },
    /// POSIX `Jn`: day 1–365, February 29 never counted.
    JulianNoLeap(u32),
    /// POSIX `n`: zero-based day of the year, February 29 counted.
    JulianZero(u32),
    /// January 1 of the year (Windows "starts in DST" marker).
    YearStart,
    /// January 1 of the next year (Windows "ends in DST" marker).
    NextYearStart,
}

/// A transition: a day plus a wall-clock time that may be negative or past
/// 24 hours (POSIX allows −167…167 hours).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RuleTime {
    pub date: DateRule,
    pub time: i64,
}

impl RuleTime {
    /// The local ticks of this transition in `year`.
    pub fn resolve(&self, year: i32) -> i64 {
        let days = |y: i32, m: u32, d: u32| date_to_days(y, m, d).unwrap_or(0);
        let day_ticks = match self.date {
            DateRule::Fixed { month, day } => {
                let dim = DateTime::days_in_month(year, month).unwrap_or(28);
                days(year, month, day.min(dim)) * TICKS_PER_DAY
            }
            DateRule::Floating { month, week, day_of_week } => {
                if week <= 4 {
                    let first = days(year, month, 1);
                    // 0001-01-01 is a Monday.
                    let dow = (first + 1).rem_euclid(7) as u32;
                    let delta = (day_of_week + 7 - dow) % 7 + 7 * (week - 1);
                    (first + delta as i64) * TICKS_PER_DAY
                } else {
                    let dim = DateTime::days_in_month(year, month).unwrap_or(28);
                    let last = days(year, month, dim);
                    let dow = (last + 1).rem_euclid(7) as u32;
                    let delta = (dow + 7 - day_of_week) % 7;
                    (last - delta as i64) * TICKS_PER_DAY
                }
            }
            DateRule::JulianNoLeap(n) => {
                let mut day_of_year = n as i64;
                if DateTime::is_leap_year(year) && n >= 60 {
                    day_of_year += 1;
                }
                (days(year, 1, 1) + day_of_year - 1) * TICKS_PER_DAY
            }
            DateRule::JulianZero(n) => (days(year, 1, 1) + n as i64) * TICKS_PER_DAY,
            DateRule::YearStart => days(year, 1, 1) * TICKS_PER_DAY,
            DateRule::NextYearStart => year_end(year),
        };
        day_ticks + self.time
    }
}

/// The local ticks of January 1 of `year + 1` (one past the end of 9999).
fn year_end(year: i32) -> i64 {
    if year >= 9999 { MAX_TICKS + 1 } else { date_to_days(year + 1, 1, 1).unwrap_or(0) * TICKS_PER_DAY }
}

fn year_start(year: i32) -> i64 {
    date_to_days(year.clamp(1, 9999), 1, 1).unwrap_or(0) * TICKS_PER_DAY
}

/// The daylight part of a recurring rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DaylightRule {
    /// Added to the standard offset during daylight time.
    pub delta: i64,
    /// When daylight time starts, in local standard time.
    pub start: RuleTime,
    /// When daylight time ends, in local daylight time.
    pub end: RuleTime,
}

/// A rule that applies to local dates `[start_local, end_local)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecurringRule {
    pub start_local: i64,
    pub end_local: i64,
    /// The full standard offset while the rule applies.
    pub standard_offset: i64,
    pub daylight: Option<DaylightRule>,
}

/// One change of offset: from `start` (UTC) on, `offset` applies.
#[derive(Debug, Clone, Copy)]
struct Event {
    start: i64,
    offset: i64,
    dst: bool,
}

/// A zone's complete timeline.
#[derive(Debug)]
pub(crate) struct ZoneRules {
    base_offset: i64,
    /// Recorded periods in order, the first starting at `i64::MIN`.
    history: Vec<Period>,
    /// Recurring rules for times after the last recorded transition, sorted.
    rules: Vec<RecurringRule>,
    cache: RwLock<HashMap<i32, Arc<[Period]>, BuildHasherDefault<YearHasher>>>,
}

/// Years are small distinct integers: hash them as themselves.
#[derive(Default)]
struct YearHasher(u64);

impl Hasher for YearHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 << 8) | u64::from(b);
        }
    }
    fn write_i32(&mut self, value: i32) {
        // Spread the bits so hashbrown's top-7-bit control bytes differ.
        self.0 = u64::from(value as u32).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

impl Clone for ZoneRules {
    fn clone(&self) -> Self {
        Self::new(self.base_offset, self.history.clone(), self.rules.clone())
    }
}

impl PartialEq for ZoneRules {
    fn eq(&self, other: &Self) -> bool {
        self.base_offset == other.base_offset && self.history == other.history && self.rules == other.rules
    }
}

impl ZoneRules {
    /// `history` must be sorted and contiguous; `rules` sorted and disjoint.
    pub fn new(base_offset: i64, history: Vec<Period>, rules: Vec<RecurringRule>) -> Self {
        Self { base_offset, history, rules, cache: RwLock::new(HashMap::default()) }
    }

    /// A zone with one offset forever.
    pub fn fixed(offset: i64) -> Self {
        Self::new(offset, Vec::new(), Vec::new())
    }

    pub fn base_offset(&self) -> i64 {
        self.base_offset
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn history(&self) -> &[Period] {
        &self.history
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn rules(&self) -> &[RecurringRule] {
        &self.rules
    }

    pub fn supports_daylight_saving_time(&self) -> bool {
        self.history.iter().any(|p| p.dst)
            || self.rules.iter().any(|r| r.daylight.is_some())
            || self.history.windows(2).any(|w| w[0].offset != w[1].offset)
            || self.rules.iter().any(|r| r.standard_offset != self.base_offset)
    }

    fn history_end(&self) -> Option<i64> {
        self.history.last().map(|p| p.start)
    }

    /// The offset changes of rule-based `year`, in UTC order.
    fn year_events(&self, year: i32, out: &mut Vec<Event>) {
        if !(1..=9999).contains(&year) {
            return;
        }
        let ys = year_start(year);
        let ye = year_end(year);
        let base = self.base_offset;
        let mut cursor = ys;
        for rule in self.rules.iter().filter(|r| r.start_local < ye && r.end_local > ys) {
            let a = rule.start_local.max(ys);
            let b = rule.end_local.min(ye);
            if a > cursor {
                out.push(Event { start: cursor - base, offset: base, dst: false });
            }
            let std = rule.standard_offset;
            match rule.daylight {
                None => out.push(Event { start: a - std, offset: std, dst: false }),
                Some(d) => {
                    let dst_offset = std + d.delta;
                    let s = d.start.resolve(year) - std;
                    let e = d.end.resolve(year) - dst_offset;
                    let a_utc = a - std;
                    let b_utc = b - std;
                    let in_dst = if s < e { s <= a_utc && a_utc < e } else { a_utc < e || a_utc >= s };
                    let first_offset = if in_dst { dst_offset } else { std };
                    out.push(Event { start: a - first_offset, offset: first_offset, dst: in_dst });
                    let mut changes = [(s, dst_offset, true), (e, std, false)];
                    changes.sort_by_key(|c| c.0);
                    for (start, offset, dst) in changes {
                        if start > a_utc && start < b_utc {
                            out.push(Event { start, offset, dst });
                        }
                    }
                }
            }
            cursor = b;
        }
        if cursor < ye {
            out.push(Event { start: cursor - base, offset: base, dst: false });
        }
    }

    /// The periods that cover every UTC and local time of `year`.
    /// Runs `f` on the periods around rule-based `year` (cached per year).
    pub fn with_periods<R>(&self, year: i32, f: impl FnOnce(&[Period]) -> R) -> R {
        if let Some(periods) = self.cache.read().unwrap_or_else(|e| e.into_inner()).get(&year) {
            return f(periods);
        }
        let periods: Arc<[Period]> = self.build_periods(year).into();
        self.cache.write().unwrap_or_else(|e| e.into_inner()).entry(year).or_insert_with(|| periods.clone());
        f(&periods)
    }

    /// The periods to search for an instant or local time near `ticks`:
    /// recorded history directly (no cache) well before its end, else the
    /// cached periods of the year.
    fn with_periods_near<R>(&self, ticks: i64, f: impl FnOnce(&[Period]) -> R) -> R {
        if let Some(end) = self.history_end() {
            // Two days of slack cover any local/UTC offset difference.
            if ticks < end.saturating_sub(2 * TICKS_PER_DAY) {
                let i = self.history.partition_point(|p| p.end < ticks.saturating_sub(2 * TICKS_PER_DAY));
                let j = self.history.partition_point(|p| p.start <= ticks.saturating_add(2 * TICKS_PER_DAY));
                return f(&self.history[i..j.max(i)]);
            }
        }
        self.with_periods(year_of(ticks), f)
    }

    fn build_periods(&self, year: i32) -> Vec<Period> {
        let lo = year_start(year) - 2 * TICKS_PER_DAY;
        let hi = year_end(year) + 2 * TICKS_PER_DAY;
        let mut events = Vec::new();
        if !self.history.is_empty() {
            let first = self.history.partition_point(|p| p.start <= lo).saturating_sub(1);
            for p in self.history[first..].iter().take_while(|p| p.start <= hi) {
                events.push(Event { start: p.start, offset: p.offset, dst: p.dst });
            }
        }
        let history_end = self.history_end();
        if !self.rules.is_empty() && history_end.is_none_or(|end| end < hi) {
            let mut generated = Vec::new();
            for y in year - 1..=year + 1 {
                self.year_events(y, &mut generated);
            }
            events.extend(generated.into_iter().filter(|e| history_end.is_none_or(|end| e.start > end)));
        }
        if events.is_empty() {
            return vec![Period { start: i64::MIN, end: i64::MAX, offset: self.base_offset, dst: false }];
        }
        events.sort_by_key(|e| e.start);
        let mut merged: Vec<Event> = Vec::with_capacity(events.len());
        for e in events {
            match merged.last_mut() {
                Some(last) if last.start == e.start => *last = e,
                Some(last) if last.offset == e.offset && last.dst == e.dst => {}
                _ => merged.push(e),
            }
        }
        // The same offset can meet again after a replaced event.
        merged.dedup_by(|b, a| a.offset == b.offset && a.dst == b.dst);
        let mut periods = Vec::with_capacity(merged.len());
        for (i, e) in merged.iter().enumerate() {
            let end = merged.get(i + 1).map_or(i64::MAX, |n| n.start - 1);
            periods.push(Period { start: e.start, end, offset: e.offset, dst: e.dst });
        }
        if let Some(first) = periods.first_mut() {
            // Anything earlier keeps the first offset.
            first.start = first.start.min(lo);
        }
        periods
    }

    /// `GetOffsetForUtcDate`: the offset and DST flag at a UTC instant.
    pub fn offset_for_utc(&self, utc: i64) -> (i64, bool) {
        self.with_periods_near(utc, |periods| {
            periods.iter().find(|p| p.contains(utc)).map_or((self.base_offset, false), |p| (p.offset, p.dst))
        })
    }

    /// `TryGetUtcOffset`: the offset of a local time, `None` when the time is
    /// invalid. In an ambiguous time standard time wins unless
    /// `prefer_daylight` (a `Local` value that was created in daylight time).
    pub fn try_get_utc_offset(&self, local: i64, prefer_daylight: bool) -> Option<i64> {
        self.with_periods_near(local, |periods| {
            for (i, p) in periods.iter().enumerate() {
                if p.contains(clamp(local - p.offset)) {
                    if p.dst && !prefer_daylight {
                        if let Some(next) = periods.get(i + 1) {
                            if next.contains(clamp(local - next.offset)) {
                                return Some(next.offset);
                            }
                        }
                    }
                    return Some(p.offset);
                }
            }
            None
        })
    }

    /// The offsets an ambiguous local time can have, smallest first; empty
    /// when the time is not ambiguous.
    pub fn ambiguous_offsets(&self, local: i64) -> Vec<i64> {
        self.with_periods_near(local, |periods| {
            let mut offsets: Vec<i64> =
                periods.iter().filter(|p| p.contains(clamp(local - p.offset))).map(|p| p.offset).collect();
            if offsets.len() < 2 {
                return Vec::new();
            }
            offsets.sort_unstable();
            offsets.dedup();
            offsets
        })
    }

    /// Whether a local time is ambiguous, without allocating.
    pub fn is_ambiguous(&self, local: i64) -> bool {
        self.with_periods_near(local, |periods| {
            let mut matches = periods.iter().filter(|p| p.contains(clamp(local - p.offset)));
            matches.next().is_some_and(|first| matches.any(|p| p.offset != first.offset))
        })
    }

    /// `IsDaylightSavingOn`: ambiguous times report standard time.
    pub fn is_daylight_local(&self, local: i64) -> bool {
        self.with_periods_near(local, |periods| {
            for (i, p) in periods.iter().enumerate() {
                if p.contains(clamp(local - p.offset)) {
                    if p.dst {
                        if let Some(next) = periods.get(i + 1) {
                            if next.contains(clamp(local - next.offset)) {
                                return false;
                            }
                        }
                    }
                    return p.dst;
                }
            }
            false
        })
    }

    /// `GetStandardUtcOffsetTicks`: the offset .NET applies to an invalid
    /// local time, the standard offset around the gap.
    pub fn standard_offset_for_local(&self, local: i64) -> i64 {
        self.with_periods_near(local, |periods| {
            for pair in periods.windows(2) {
                let (before, after) = (pair[0], pair[1]);
                if local - before.offset > before.end && local - after.offset < after.start {
                    return match (before.dst, after.dst) {
                        (true, false) => after.offset,
                        (false, true) => before.offset,
                        _ => after.offset,
                    };
                }
            }
            self.base_offset
        })
    }
}

/// The calendar year of a tick count, clamped into 1–9999.
pub(crate) fn year_of(ticks: i64) -> i32 {
    crate::date_time::days_to_date(clamp(ticks) / TICKS_PER_DAY).0
}

/// `SafeCreateDateTimeFromTicks`: clamps into the `DateTime` range.
pub(crate) fn clamp(ticks: i64) -> i64 {
    ticks.clamp(0, MAX_TICKS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = TimeSpan::TICKS_PER_HOUR;

    fn local(y: i32, m: u32, d: u32, h: i64) -> i64 {
        date_to_days(y, m, d).unwrap() * TICKS_PER_DAY + h * H
    }

    /// US Eastern since 2007: second Sunday of March to first Sunday of November.
    fn eastern() -> ZoneRules {
        ZoneRules::new(
            -5 * H,
            Vec::new(),
            vec![RecurringRule {
                start_local: 0,
                end_local: MAX_TICKS + 1,
                standard_offset: -5 * H,
                daylight: Some(DaylightRule {
                    delta: H,
                    start: RuleTime { date: DateRule::Floating { month: 3, week: 2, day_of_week: 0 }, time: 2 * H },
                    end: RuleTime { date: DateRule::Floating { month: 11, week: 1, day_of_week: 0 }, time: 2 * H },
                }),
            }],
        )
    }

    #[test]
    fn floating_rules_resolve() {
        let second_sunday_march = RuleTime { date: DateRule::Floating { month: 3, week: 2, day_of_week: 0 }, time: 0 };
        assert_eq!(second_sunday_march.resolve(2026), local(2026, 3, 8, 0));
        let last_sunday_oct = RuleTime { date: DateRule::Floating { month: 10, week: 5, day_of_week: 0 }, time: 0 };
        assert_eq!(last_sunday_oct.resolve(2026), local(2026, 10, 25, 0));
        assert_eq!(RuleTime { date: DateRule::JulianNoLeap(60), time: 0 }.resolve(2024), local(2024, 3, 1, 0));
        assert_eq!(RuleTime { date: DateRule::JulianZero(59), time: 0 }.resolve(2024), local(2024, 2, 29, 0));
        assert_eq!(
            RuleTime { date: DateRule::Fixed { month: 2, day: 31 }, time: 0 }.resolve(2023),
            local(2023, 2, 28, 0)
        );
    }

    #[test]
    fn northern_hemisphere_rules() {
        let z = eastern();
        // 2026-03-08 07:00 UTC is 03:00 EDT.
        assert_eq!(z.offset_for_utc(local(2026, 3, 8, 6) + H / 2), (-5 * H, false));
        assert_eq!(z.offset_for_utc(local(2026, 3, 8, 7)), (-4 * H, true));
        assert_eq!(z.offset_for_utc(local(2026, 11, 1, 5) + H / 2), (-4 * H, true));
        assert_eq!(z.offset_for_utc(local(2026, 11, 1, 6)), (-5 * H, false));
        // 02:30 on the spring-forward day does not exist.
        assert_eq!(z.try_get_utc_offset(local(2026, 3, 8, 2) + H / 2, false), None);
        assert_eq!(z.standard_offset_for_local(local(2026, 3, 8, 2) + H / 2), -5 * H);
        // 01:30 on the fall-back day happens twice; standard time wins.
        let ambiguous = local(2026, 11, 1, 1) + H / 2;
        assert_eq!(z.try_get_utc_offset(ambiguous, false), Some(-5 * H));
        assert_eq!(z.try_get_utc_offset(ambiguous, true), Some(-4 * H));
        assert_eq!(z.ambiguous_offsets(ambiguous), vec![-5 * H, -4 * H]);
        assert!(!z.is_daylight_local(ambiguous));
        assert!(z.is_daylight_local(local(2026, 7, 1, 12)));
        assert!(z.ambiguous_offsets(local(2026, 7, 1, 12)).is_empty());
    }

    #[test]
    fn southern_hemisphere_and_year_edges() {
        // Sydney: +10, DST from first Sunday of October to first Sunday of April at 03:00 DST.
        let z = ZoneRules::new(
            10 * H,
            Vec::new(),
            vec![RecurringRule {
                start_local: 0,
                end_local: MAX_TICKS + 1,
                standard_offset: 10 * H,
                daylight: Some(DaylightRule {
                    delta: H,
                    start: RuleTime { date: DateRule::Floating { month: 10, week: 1, day_of_week: 0 }, time: 2 * H },
                    end: RuleTime { date: DateRule::Floating { month: 4, week: 1, day_of_week: 0 }, time: 3 * H },
                }),
            }],
        );
        assert_eq!(z.offset_for_utc(local(2026, 1, 1, 0)), (11 * H, true));
        assert_eq!(z.offset_for_utc(local(2026, 12, 31, 20)), (11 * H, true));
        assert_eq!(z.offset_for_utc(local(2026, 6, 1, 0)), (10 * H, false));
        assert_eq!(z.try_get_utc_offset(local(1, 1, 1, 0), false), Some(11 * H));
        assert_eq!(z.offset_for_utc(MAX_TICKS), (11 * H, true));
    }
}
