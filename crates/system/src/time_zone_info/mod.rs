//! `System.TimeZoneInfo`, with its nested `AdjustmentRule` and
//! `TransitionTime` types.
//!
//! System time zones come from the operating system like in .NET: the IANA
//! database (`/usr/share/zoneinfo`, or `$TZDIR`) on Linux, macOS and other
//! Unix systems, and the registry on Windows. Elsewhere (for example
//! `wasm32-unknown-unknown`) only UTC is available and the local zone is UTC.

mod rules;
#[cfg_attr(not(unix), allow(dead_code))]
mod tzif;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use crate::date_time::MAX_TICKS;
use crate::{DateTime, DateTimeKind, DateTimeOffset, DayOfWeek, Exception, Result, TimeSpan};
use rules::{DateRule, DaylightRule, Period, RecurringRule, RuleTime, ZoneRules, clamp};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, LazyLock, Mutex, RwLock};

const H: i64 = TimeSpan::TICKS_PER_HOUR;
const MAX_OFFSET: i64 = 14 * H;

/// `TimeZoneInfo.TransitionTime`: when a daylight saving change happens,
/// either on a fixed date or on the nth weekday of a month.
#[derive(Debug, Clone, Copy)]
pub struct TransitionTime {
    time_of_day: DateTime,
    month: u32,
    week: u32,
    day: u32,
    day_of_week: DayOfWeek,
    is_fixed_date_rule: bool,
}

impl TransitionTime {
    /// `TransitionTime.CreateFixedDateRule(timeOfDay, month, day)`
    pub fn create_fixed_date_rule(time_of_day: DateTime, month: u32, day: u32) -> Result<TransitionTime> {
        Self::new(time_of_day, month, 1, day, DayOfWeek::Sunday, true)
    }

    /// `TransitionTime.CreateFloatingDateRule(timeOfDay, month, week, dayOfWeek)`:
    /// week 5 means the last such weekday of the month.
    pub fn create_floating_date_rule(
        time_of_day: DateTime,
        month: u32,
        week: u32,
        day_of_week: DayOfWeek,
    ) -> Result<TransitionTime> {
        Self::new(time_of_day, month, week, 1, day_of_week, false)
    }

    fn new(
        time_of_day: DateTime,
        month: u32,
        week: u32,
        day: u32,
        day_of_week: DayOfWeek,
        is_fixed_date_rule: bool,
    ) -> Result<TransitionTime> {
        if time_of_day.kind() != DateTimeKind::Unspecified {
            return Err(Exception::argument(
                "timeOfDay",
                "The supplied DateTime must have the Kind property set to DateTimeKind.Unspecified.",
            ));
        }
        if !(1..=12).contains(&month) {
            return Err(Exception::argument_out_of_range(
                "month",
                "The Month parameter must be in the range 1 through 12.",
            ));
        }
        if !(1..=31).contains(&day) {
            return Err(Exception::argument_out_of_range(
                "day",
                "The Day parameter must be in the range 1 through 31.",
            ));
        }
        if !(1..=5).contains(&week) {
            return Err(Exception::argument_out_of_range(
                "week",
                "The Week parameter must be in the range 1 through 5.",
            ));
        }
        if time_of_day.ticks() >= TimeSpan::TICKS_PER_DAY || time_of_day.ticks() % TimeSpan::TICKS_PER_MILLISECOND != 0
        {
            return Err(Exception::argument(
                "timeOfDay",
                "The supplied DateTime must have the Year, Month, and Day properties set to 1.  The time cannot be specified more precisely than whole milliseconds.",
            ));
        }
        Ok(TransitionTime { time_of_day, month, week, day, day_of_week, is_fixed_date_rule })
    }

    /// `TimeOfDay`: a time on 0001-01-01.
    pub fn time_of_day(&self) -> DateTime {
        self.time_of_day
    }
    /// `Month`
    pub fn month(&self) -> u32 {
        self.month
    }
    /// `Week` (floating rules; 5 is the last week)
    pub fn week(&self) -> u32 {
        self.week
    }
    /// `Day` (fixed rules)
    pub fn day(&self) -> u32 {
        self.day
    }
    /// `DayOfWeek` (floating rules)
    pub fn day_of_week(&self) -> DayOfWeek {
        self.day_of_week
    }
    /// `IsFixedDateRule`
    pub fn is_fixed_date_rule(&self) -> bool {
        self.is_fixed_date_rule
    }

    /// The year-start and year-end markers Windows data uses.
    fn is_year_marker(&self) -> bool {
        self.month == 1 && self.day == 1 && self.time_of_day.ticks() < TimeSpan::TICKS_PER_SECOND
    }

    fn rule_time(&self) -> RuleTime {
        let date = if self.is_fixed_date_rule {
            DateRule::Fixed { month: self.month, day: self.day }
        } else {
            DateRule::Floating { month: self.month, week: self.week, day_of_week: self.day_of_week as u32 }
        };
        RuleTime { date, time: self.time_of_day.ticks() }
    }
}

impl PartialEq for TransitionTime {
    /// .NET compares the day for fixed rules and week and weekday for floating ones.
    fn eq(&self, other: &Self) -> bool {
        self.is_fixed_date_rule == other.is_fixed_date_rule
            && self.time_of_day.ticks() == other.time_of_day.ticks()
            && self.month == other.month
            && if other.is_fixed_date_rule {
                self.day == other.day
            } else {
                self.week == other.week && self.day_of_week == other.day_of_week
            }
    }
}
impl Eq for TransitionTime {}

/// `TimeZoneInfo.AdjustmentRule`: the daylight saving rule (and standard
/// offset change) for a range of dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdjustmentRule {
    date_start: DateTime,
    date_end: DateTime,
    daylight_delta: TimeSpan,
    daylight_transition_start: TransitionTime,
    daylight_transition_end: TransitionTime,
    base_utc_offset_delta: TimeSpan,
    /// .NET's internal `NoDaylightTransitions`: the whole `[date_start,
    /// date_end]` range (UTC) is one period, as for recorded TZif history.
    no_daylight_transitions: bool,
}

impl AdjustmentRule {
    /// `AdjustmentRule.CreateAdjustmentRule(dateStart, dateEnd, daylightDelta, start, end)`
    pub fn create_adjustment_rule(
        date_start: DateTime,
        date_end: DateTime,
        daylight_delta: TimeSpan,
        daylight_transition_start: TransitionTime,
        daylight_transition_end: TransitionTime,
    ) -> Result<AdjustmentRule> {
        Self::create_adjustment_rule_with_base_utc_offset_delta(
            date_start,
            date_end,
            daylight_delta,
            daylight_transition_start,
            daylight_transition_end,
            TimeSpan::ZERO,
        )
    }

    /// `AdjustmentRule.CreateAdjustmentRule(…, baseUtcOffsetDelta)`
    pub fn create_adjustment_rule_with_base_utc_offset_delta(
        date_start: DateTime,
        date_end: DateTime,
        daylight_delta: TimeSpan,
        daylight_transition_start: TransitionTime,
        daylight_transition_end: TransitionTime,
        base_utc_offset_delta: TimeSpan,
    ) -> Result<AdjustmentRule> {
        const KIND: &str =
            "The supplied DateTime must have the Kind property set to DateTimeKind.Unspecified or DateTimeKind.Utc.";
        const TIME_OF_DAY: &str = "The supplied DateTime includes a TimeOfDay setting.   This is not supported.";
        if date_start.kind() == DateTimeKind::Local {
            return Err(Exception::argument("dateStart", KIND));
        }
        if date_end.kind() == DateTimeKind::Local {
            return Err(Exception::argument("dateEnd", KIND));
        }
        if daylight_transition_start == daylight_transition_end {
            return Err(Exception::argument(
                "daylightTransitionEnd",
                "The DaylightTransitionStart property must not equal the DaylightTransitionEnd property.",
            ));
        }
        if date_start > date_end {
            return Err(Exception::argument(
                "dateStart",
                "The DateStart property must come before the DateEnd property.",
            ));
        }
        let delta = daylight_delta.ticks();
        if !(-23 * H..=14 * H).contains(&delta) {
            return Err(Exception::argument_out_of_range(
                "daylightDelta",
                "The TimeSpan parameter must be within plus or minus 14.0 hours.",
            ));
        }
        if delta % TimeSpan::TICKS_PER_MINUTE != 0 {
            return Err(Exception::argument(
                "daylightDelta",
                "The TimeSpan parameter cannot be specified more precisely than whole minutes.",
            ));
        }
        if date_start != DateTime::MIN_VALUE
            && date_start.kind() == DateTimeKind::Unspecified
            && date_start.time_of_day() != TimeSpan::ZERO
        {
            return Err(Exception::argument("dateStart", TIME_OF_DAY));
        }
        if date_end != DateTime::MAX_VALUE
            && date_end.kind() == DateTimeKind::Unspecified
            && date_end.time_of_day() != TimeSpan::ZERO
        {
            return Err(Exception::argument("dateEnd", TIME_OF_DAY));
        }
        // .NET keeps the daylight delta within ±12 hours by moving whole days into the base delta.
        let (mut daylight_delta, mut base_delta) = (delta, base_utc_offset_delta.ticks());
        if daylight_delta > 12 * H {
            daylight_delta -= 24 * H;
            base_delta += 24 * H;
        } else if daylight_delta < -12 * H {
            daylight_delta += 24 * H;
            base_delta -= 24 * H;
        }
        Ok(AdjustmentRule {
            date_start,
            date_end,
            daylight_delta: TimeSpan::from_ticks(daylight_delta),
            daylight_transition_start,
            daylight_transition_end,
            base_utc_offset_delta: TimeSpan::from_ticks(base_delta),
            no_daylight_transitions: false,
        })
    }

    /// A rule for one recorded history period `[start, end]` (UTC ticks),
    /// like the rules .NET builds from TZif data.
    #[cfg_attr(not(unix), allow(dead_code))]
    fn for_period(start: i64, end: i64, daylight_delta: i64, base_utc_offset_delta: i64) -> AdjustmentRule {
        let date = |ticks: i64| DateTime::from_raw(ticks.clamp(0, MAX_TICKS), DateTimeKind::Utc);
        let marker = TransitionTime {
            time_of_day: DateTime::MIN_VALUE,
            month: 1,
            week: 1,
            day: 1,
            day_of_week: DayOfWeek::Sunday,
            is_fixed_date_rule: true,
        };
        AdjustmentRule {
            date_start: if start <= 0 { DateTime::MIN_VALUE } else { date(start) },
            date_end: if end >= MAX_TICKS { DateTime::MAX_VALUE } else { date(end) },
            daylight_delta: TimeSpan::from_ticks(daylight_delta),
            daylight_transition_start: marker,
            daylight_transition_end: marker,
            base_utc_offset_delta: TimeSpan::from_ticks(base_utc_offset_delta),
            no_daylight_transitions: true,
        }
    }

    /// `DateStart`
    pub fn date_start(&self) -> DateTime {
        self.date_start
    }
    /// `DateEnd` (inclusive)
    pub fn date_end(&self) -> DateTime {
        self.date_end
    }
    /// `DaylightDelta`
    pub fn daylight_delta(&self) -> TimeSpan {
        self.daylight_delta
    }
    /// `DaylightTransitionStart`
    pub fn daylight_transition_start(&self) -> TransitionTime {
        self.daylight_transition_start
    }
    /// `DaylightTransitionEnd`
    pub fn daylight_transition_end(&self) -> TransitionTime {
        self.daylight_transition_end
    }
    /// `BaseUtcOffsetDelta`
    pub fn base_utc_offset_delta(&self) -> TimeSpan {
        self.base_utc_offset_delta
    }

    fn has_daylight_saving(&self) -> bool {
        self.daylight_delta != TimeSpan::ZERO
    }

    fn to_recurring(self, base_offset: i64) -> RecurringRule {
        let standard_offset = base_offset + self.base_utc_offset_delta.ticks();
        if self.no_daylight_transitions {
            // One period: daylight (or standard) time for the whole range.
            let end = if self.date_end == DateTime::MAX_VALUE { MAX_TICKS + 1 } else { self.date_end.ticks() + 1 };
            return RecurringRule {
                start_local: self.date_start.ticks(),
                end_local: end,
                standard_offset,
                daylight: self.has_daylight_saving().then(|| DaylightRule {
                    delta: self.daylight_delta.ticks(),
                    start: RuleTime { date: DateRule::YearStart, time: 0 },
                    end: RuleTime { date: DateRule::NextYearStart, time: 0 },
                }),
            };
        }
        let end_local = if self.date_end.date() == DateTime::MAX_VALUE.date() {
            MAX_TICKS + 1
        } else {
            self.date_end.date().ticks() + TimeSpan::TICKS_PER_DAY
        };
        let daylight = self.has_daylight_saving().then(|| DaylightRule {
            delta: self.daylight_delta.ticks(),
            start: if self.daylight_transition_start.is_year_marker() {
                RuleTime { date: DateRule::YearStart, time: 0 }
            } else {
                self.daylight_transition_start.rule_time()
            },
            end: if self.daylight_transition_end.is_year_marker() {
                RuleTime { date: DateRule::NextYearStart, time: 0 }
            } else {
                self.daylight_transition_end.rule_time()
            },
        });
        RecurringRule {
            start_local: self.date_start.date().ticks(),
            end_local,
            standard_offset: base_offset + self.base_utc_offset_delta.ticks(),
            daylight,
        }
    }
}

/// `System.TimeZoneInfo`: a time zone's offsets over time, and conversions
/// between zones. Cloning is cheap (the data is shared).
///
/// ```
/// use rustnet_system::{DateTime, DateTimeKind, TimeSpan, TimeZoneInfo};
/// let utc = TimeZoneInfo::utc();
/// assert_eq!(utc.id(), "UTC");
/// let tokyo = TimeZoneInfo::create_custom_time_zone("Tokyo", TimeSpan::from_hours(9.0)?, "(UTC+09:00) Tokyo", "JST")?;
/// let noon_utc = DateTime::new_hms(2026, 6, 1, 12, 0, 0)?.specify_kind(DateTimeKind::Utc);
/// let local = TimeZoneInfo::convert_time(noon_utc, &tokyo)?;
/// assert_eq!(local.hour(), 21);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone)]
pub struct TimeZoneInfo(Arc<Inner>);

struct Inner {
    id: String,
    display_name: String,
    standard_name: String,
    daylight_name: String,
    base_utc_offset: TimeSpan,
    supports_daylight_saving_time: bool,
    has_iana_id: bool,
    rules: ZoneRules,
    adjustment_rules: Vec<AdjustmentRule>,
}

static UTC: LazyLock<TimeZoneInfo> = LazyLock::new(new_utc);

/// A UTC zone instance. `Local` gets its own instance when the machine is on
/// UTC, so `Local` values are not mistaken for `Utc` ones (as in .NET).
fn new_utc() -> TimeZoneInfo {
    TimeZoneInfo::from_parts(
        "UTC".into(),
        "(UTC) Coordinated Universal Time".into(),
        "Coordinated Universal Time".into(),
        "Coordinated Universal Time".into(),
        ZoneRules::fixed(0),
        Vec::new(),
        true,
    )
}
static LOCAL: RwLock<Option<TimeZoneInfo>> = RwLock::new(None);
static SYSTEM_ZONES: LazyLock<Mutex<HashMap<String, TimeZoneInfo>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// `(UTC±hh:mm) name`, the display name .NET builds without culture data.
#[cfg_attr(not(unix), allow(dead_code))]
fn display_name_for(offset: i64, name: &str) -> String {
    if offset == 0 {
        return format!("(UTC) {name}");
    }
    let sign = if offset < 0 { '-' } else { '+' };
    let minutes = offset.abs() / TimeSpan::TICKS_PER_MINUTE;
    format!("(UTC{sign}{:02}:{:02}) {name}", minutes / 60, minutes % 60)
}

fn check_offset(offset: TimeSpan, param: &str) -> Result<()> {
    if offset.ticks().abs() > MAX_OFFSET {
        return Err(Exception::argument_out_of_range(
            param,
            "The TimeSpan parameter must be within plus or minus 14.0 hours.",
        ));
    }
    if offset.ticks() % TimeSpan::TICKS_PER_MINUTE != 0 {
        return Err(Exception::argument(
            param,
            "The TimeSpan parameter cannot be specified more precisely than whole minutes.",
        ));
    }
    Ok(())
}

fn not_found(id: &str) -> Exception {
    Exception::time_zone_not_found(format!("The time zone ID '{id}' was not found on the local computer."))
}

/// The `DateTime` and `DateTimeOffset` overloads of `TimeZoneInfo` methods.
///
/// `DateTime` conversions can fail (`ConvertTime` throws for invalid times),
/// so they return [`Result`]; `DateTimeOffset` conversions cannot.
pub trait ZonedTime: sealed::Sealed + Copy {
    /// `DateTime` → `Result<DateTime>`, `DateTimeOffset` → `DateTimeOffset`.
    type Converted;
    #[doc(hidden)]
    fn utc_offset_in(time: Self, zone: &TimeZoneInfo) -> TimeSpan;
    #[doc(hidden)]
    fn is_daylight_saving_time_in(time: Self, zone: &TimeZoneInfo) -> bool;
    #[doc(hidden)]
    fn ambiguous_offsets_in(time: Self, zone: &TimeZoneInfo) -> Vec<i64>;
    #[doc(hidden)]
    fn not_ambiguous() -> Exception;
    #[doc(hidden)]
    fn convert_to(time: Self, zone: &TimeZoneInfo) -> Self::Converted;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for crate::DateTime {}
    impl Sealed for crate::DateTimeOffset {}
}

impl ZonedTime for DateTime {
    type Converted = Result<DateTime>;
    fn utc_offset_in(time: Self, zone: &TimeZoneInfo) -> TimeSpan {
        zone.utc_offset_of_date_time(time)
    }
    fn is_daylight_saving_time_in(time: Self, zone: &TimeZoneInfo) -> bool {
        zone.is_daylight_saving_time_of_date_time(time)
    }
    fn ambiguous_offsets_in(time: Self, zone: &TimeZoneInfo) -> Vec<i64> {
        if !zone.supports_daylight_saving_time() {
            return Vec::new();
        }
        let local = match time.kind() {
            DateTimeKind::Local => convert(time, &TimeZoneInfo::local(), zone, false),
            DateTimeKind::Utc => convert(time, TimeZoneInfo::utc_ref(), zone, false),
            DateTimeKind::Unspecified => Ok(time),
        };
        local.map_or_else(|_| Vec::new(), |t| zone.0.rules.ambiguous_offsets(t.ticks()))
    }
    fn not_ambiguous() -> Exception {
        Exception::argument("dateTime", "The supplied DateTime is not in an ambiguous time range.")
    }
    fn convert_to(time: Self, zone: &TimeZoneInfo) -> Result<DateTime> {
        let source = if time.kind() == DateTimeKind::Utc { TimeZoneInfo::utc() } else { TimeZoneInfo::local() };
        convert(time, &source, zone, true)
    }
}

impl ZonedTime for DateTimeOffset {
    type Converted = DateTimeOffset;
    fn utc_offset_in(time: Self, zone: &TimeZoneInfo) -> TimeSpan {
        TimeSpan::from_ticks(zone.0.rules.offset_for_utc(time.utc_ticks()).0)
    }
    fn is_daylight_saving_time_in(time: Self, zone: &TimeZoneInfo) -> bool {
        zone.0.rules.offset_for_utc(time.utc_ticks()).1
    }
    fn ambiguous_offsets_in(time: Self, zone: &TimeZoneInfo) -> Vec<i64> {
        if !zone.supports_daylight_saving_time() {
            return Vec::new();
        }
        let local = TimeZoneInfo::convert_time(time, zone);
        zone.0.rules.ambiguous_offsets(local.date_time().ticks())
    }
    fn not_ambiguous() -> Exception {
        Exception::argument("dateTimeOffset", "The supplied DateTimeOffset is not in an ambiguous time range.")
    }
    fn convert_to(time: Self, zone: &TimeZoneInfo) -> DateTimeOffset {
        let utc = time.utc_ticks();
        let offset = zone.0.rules.offset_for_utc(utc).0;
        let ticks = utc + offset;
        if ticks > MAX_TICKS {
            DateTimeOffset::MAX_VALUE
        } else if ticks < 0 {
            DateTimeOffset::MIN_VALUE
        } else {
            DateTimeOffset::from_parts(ticks, offset)
        }
    }
}

/// `ConvertTime(dateTime, source, destination, flags)`.
fn convert(dt: DateTime, source: &TimeZoneInfo, destination: &TimeZoneInfo, throw: bool) -> Result<DateTime> {
    let source_kind = source.corresponding_kind();
    if throw && dt.kind() != DateTimeKind::Unspecified && dt.kind() != source_kind {
        return Err(Exception::argument(
            "sourceTimeZone",
            "The conversion could not be completed because the supplied DateTime did not have the Kind property set correctly.  For example, when the Kind property is DateTimeKind.Local, the source time zone must be TimeZoneInfo.Local.",
        ));
    }
    let prefer_daylight = dt.kind() == DateTimeKind::Local && dt.is_ambiguous_daylight_saving_time();
    let utc_ticks = match source.0.rules.try_get_utc_offset(dt.ticks(), prefer_daylight) {
        Some(offset) => dt.ticks() - offset,
        None if throw => {
            return Err(Exception::argument(
                "dateTime",
                "The supplied DateTime represents an invalid time.  For example, when the clock is adjusted forward, any time in the period that is skipped is invalid.",
            ));
        }
        None => {
            let utc = dt.ticks() - source.0.rules.standard_offset_for_local(dt.ticks());
            DateTime::from_ticks(utc, DateTimeKind::Utc)?.ticks()
        }
    };
    let target_kind = destination.corresponding_kind();
    if dt.kind() != DateTimeKind::Unspecified && source_kind != DateTimeKind::Unspecified && source_kind == target_kind
    {
        return Ok(dt);
    }
    let (offset, is_dst) = destination.0.rules.offset_for_utc(clamp(utc_ticks));
    let local = clamp(utc_ticks + offset);
    Ok(if target_kind == DateTimeKind::Local {
        let ambiguous = is_dst && !destination.0.rules.ambiguous_offsets(local).is_empty();
        DateTime::local_with_ambiguity(local, ambiguous)
    } else {
        DateTime::from_raw(local, target_kind)
    })
}

impl TimeZoneInfo {
    fn from_parts(
        id: String,
        display_name: String,
        standard_name: String,
        daylight_name: String,
        rules: ZoneRules,
        adjustment_rules: Vec<AdjustmentRule>,
        has_iana_id: bool,
    ) -> TimeZoneInfo {
        TimeZoneInfo(Arc::new(Inner {
            id,
            display_name,
            standard_name,
            daylight_name,
            base_utc_offset: TimeSpan::from_ticks(rules.base_offset()),
            supports_daylight_saving_time: rules.supports_daylight_saving_time(),
            has_iana_id,
            rules,
            adjustment_rules,
        }))
    }

    /// `TimeZoneInfo.Utc`
    pub fn utc() -> TimeZoneInfo {
        UTC.clone()
    }

    fn utc_ref() -> &'static TimeZoneInfo {
        &UTC
    }

    /// `TimeZoneInfo.Local`: the operating system's zone, read once and
    /// cached until [`clear_cached_data`](Self::clear_cached_data).
    pub fn local() -> TimeZoneInfo {
        if let Some(local) = LOCAL.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return local.clone();
        }
        // Load outside the lock; a racing loader's zone wins harmlessly.
        let mut loaded = platform::load_local();
        if Arc::ptr_eq(&loaded.0, &UTC.0) {
            loaded = new_utc();
        }
        LOCAL.write().unwrap_or_else(|e| e.into_inner()).get_or_insert(loaded).clone()
    }

    /// Runs `f` on the local zone. The lock is released first, so `f` may
    /// use `TimeZoneInfo::local()` again.
    fn with_local<R>(f: impl FnOnce(&TimeZoneInfo) -> R) -> R {
        f(&Self::local())
    }

    /// `TimeZoneInfo.ClearCachedData()`: forget the local zone and the
    /// system zones read so far.
    pub fn clear_cached_data() {
        *LOCAL.write().unwrap_or_else(|e| e.into_inner()) = None;
        SYSTEM_ZONES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// `TimeZoneInfo.FindSystemTimeZoneById(id)`: IANA ids such as
    /// `America/New_York` on Unix, registry ids such as
    /// `Eastern Standard Time` on Windows. `UTC` works everywhere.
    pub fn find_system_time_zone_by_id(id: &str) -> Result<TimeZoneInfo> {
        if id.is_empty() || id.contains('\0') {
            return Err(Exception::argument("id", format!("The specified ID parameter '{id}' is not supported.")));
        }
        if id.eq_ignore_ascii_case("UTC") || (cfg!(unix) && is_utc_alias(id)) {
            return Ok(Self::utc());
        }
        let key = id.to_ascii_lowercase();
        if let Some(zone) = SYSTEM_ZONES.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(zone.clone());
        }
        let zone = platform::load_system(id)?;
        SYSTEM_ZONES.lock().unwrap_or_else(|e| e.into_inner()).insert(key, zone.clone());
        Ok(zone)
    }

    /// `TimeZoneInfo.TryFindSystemTimeZoneById(id, out zone)`
    pub fn try_find_system_time_zone_by_id(id: &str) -> Option<TimeZoneInfo> {
        Self::find_system_time_zone_by_id(id).ok()
    }

    /// `TimeZoneInfo.GetSystemTimeZones()`: every zone the system lists,
    /// sorted by base offset and then display name.
    pub fn get_system_time_zones() -> Vec<TimeZoneInfo> {
        let mut zones: Vec<TimeZoneInfo> = vec![Self::utc()];
        for id in platform::system_ids() {
            if id.eq_ignore_ascii_case("UTC") {
                continue;
            }
            if let Ok(zone) = Self::find_system_time_zone_by_id(&id) {
                zones.push(zone);
            }
        }
        zones.sort_by(|a, b| {
            a.base_utc_offset().cmp(&b.base_utc_offset()).then_with(|| a.display_name().cmp(b.display_name()))
        });
        zones
    }

    /// `TimeZoneInfo.CreateCustomTimeZone(id, baseUtcOffset, displayName, standardDisplayName)`
    pub fn create_custom_time_zone(
        id: &str,
        base_utc_offset: TimeSpan,
        display_name: &str,
        standard_display_name: &str,
    ) -> Result<TimeZoneInfo> {
        Self::create_custom_time_zone_with_rules(
            id,
            base_utc_offset,
            display_name,
            standard_display_name,
            standard_display_name,
            &[],
            false,
        )
    }

    /// `TimeZoneInfo.CreateCustomTimeZone(id, baseUtcOffset, displayName,
    /// standardDisplayName, daylightDisplayName, adjustmentRules, disableDaylightSavingTime)`
    pub fn create_custom_time_zone_with_rules(
        id: &str,
        base_utc_offset: TimeSpan,
        display_name: &str,
        standard_display_name: &str,
        daylight_display_name: &str,
        adjustment_rules: &[AdjustmentRule],
        disable_daylight_saving_time: bool,
    ) -> Result<TimeZoneInfo> {
        if id.is_empty() {
            return Err(Exception::argument("id", "The value cannot be an empty string."));
        }
        check_offset(base_utc_offset, "baseUtcOffset")?;
        let rules: &[AdjustmentRule] = if disable_daylight_saving_time { &[] } else { adjustment_rules };
        let base = base_utc_offset.ticks();
        for (i, rule) in rules.iter().enumerate() {
            let offset = base + rule.base_utc_offset_delta.ticks() + rule.daylight_delta.ticks();
            if offset.abs() > MAX_OFFSET || (base + rule.base_utc_offset_delta.ticks()).abs() > MAX_OFFSET {
                return Err(Exception::invalid_time_zone(
                    "The sum of the BaseUtcOffset and DaylightDelta properties must within plus or minus 14.0 hours.",
                ));
            }
            if i > 0 && rule.date_start <= rules[i - 1].date_end {
                return Err(Exception::invalid_time_zone(
                    "The elements of the AdjustmentRule array must be in chronological order and must not overlap.",
                ));
            }
        }
        let recurring = rules.iter().map(|r| r.to_recurring(base)).collect();
        Ok(Self::from_parts(
            id.to_owned(),
            display_name.to_owned(),
            standard_display_name.to_owned(),
            if disable_daylight_saving_time { standard_display_name } else { daylight_display_name }.to_owned(),
            ZoneRules::new(base, Vec::new(), recurring),
            rules.to_vec(),
            false,
        ))
    }

    /// `Id`
    pub fn id(&self) -> &str {
        &self.0.id
    }
    /// `DisplayName`, e.g. `(UTC-05:00) America/New_York`.
    pub fn display_name(&self) -> &str {
        &self.0.display_name
    }
    /// `StandardName` (the abbreviation, such as `EST`, on Unix).
    pub fn standard_name(&self) -> &str {
        &self.0.standard_name
    }
    /// `DaylightName`
    pub fn daylight_name(&self) -> &str {
        &self.0.daylight_name
    }
    /// `BaseUtcOffset`: the current standard offset.
    pub fn base_utc_offset(&self) -> TimeSpan {
        self.0.base_utc_offset
    }
    /// `SupportsDaylightSavingTime`
    pub fn supports_daylight_saving_time(&self) -> bool {
        self.0.supports_daylight_saving_time
    }
    /// `HasIanaId`
    pub fn has_iana_id(&self) -> bool {
        self.0.has_iana_id
    }

    /// `GetAdjustmentRules()`. For custom and Windows zones these are the
    /// rules the zone was built from; for IANA zones, the rule for future
    /// years when the data has one (recorded history is kept as exact
    /// transitions instead).
    pub fn get_adjustment_rules(&self) -> Vec<AdjustmentRule> {
        self.0.adjustment_rules.clone()
    }

    /// `HasSameRules(other)`
    pub fn has_same_rules(&self, other: &TimeZoneInfo) -> bool {
        self.0.base_utc_offset == other.0.base_utc_offset
            && self.0.supports_daylight_saving_time == other.0.supports_daylight_saving_time
            && self.0.rules == other.0.rules
    }

    fn corresponding_kind(&self) -> DateTimeKind {
        if Arc::ptr_eq(&self.0, &UTC.0) {
            return DateTimeKind::Utc;
        }
        match LOCAL.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            Some(local) if Arc::ptr_eq(&self.0, &local.0) => DateTimeKind::Local,
            _ => DateTimeKind::Unspecified,
        }
    }

    /// `GetUtcOffset(dateTime)` / `GetUtcOffset(dateTimeOffset)`
    pub fn get_utc_offset<T: ZonedTime>(&self, time: T) -> TimeSpan {
        T::utc_offset_in(time, self)
    }

    fn utc_offset_of_date_time(&self, dt: DateTime) -> TimeSpan {
        let kind = self.corresponding_kind();
        match dt.kind() {
            DateTimeKind::Local if kind != DateTimeKind::Local => {
                let utc = convert(dt, &TimeZoneInfo::local(), &UTC, false).map_or(dt.ticks(), |u| u.ticks());
                return TimeSpan::from_ticks(self.0.rules.offset_for_utc(utc).0);
            }
            DateTimeKind::Utc => {
                return if kind == DateTimeKind::Utc {
                    self.0.base_utc_offset
                } else {
                    TimeSpan::from_ticks(self.0.rules.offset_for_utc(dt.ticks()).0)
                };
            }
            _ => {}
        }
        let prefer_daylight = dt.kind() == DateTimeKind::Local && dt.is_ambiguous_daylight_saving_time();
        let offset = self
            .0
            .rules
            .try_get_utc_offset(dt.ticks(), prefer_daylight)
            .unwrap_or_else(|| self.0.rules.standard_offset_for_local(dt.ticks()));
        TimeSpan::from_ticks(offset)
    }

    /// `IsDaylightSavingTime(dateTime)` / `IsDaylightSavingTime(dateTimeOffset)`.
    /// Ambiguous and invalid local times report `false`.
    pub fn is_daylight_saving_time<T: ZonedTime>(&self, time: T) -> bool {
        T::is_daylight_saving_time_in(time, self)
    }

    fn is_daylight_saving_time_of_date_time(&self, dt: DateTime) -> bool {
        if !self.supports_daylight_saving_time() {
            return false;
        }
        let local = match dt.kind() {
            DateTimeKind::Local => match convert(dt, &TimeZoneInfo::local(), self, false) {
                Ok(t) => t,
                Err(_) => return false,
            },
            DateTimeKind::Utc => {
                if self.corresponding_kind() == DateTimeKind::Utc {
                    return false;
                }
                return self.0.rules.offset_for_utc(dt.ticks()).1;
            }
            DateTimeKind::Unspecified => dt,
        };
        // A Local value in the repeated hour remembers which pass it was made in.
        if dt.kind() == DateTimeKind::Local
            && self.corresponding_kind() == DateTimeKind::Local
            && self.0.rules.is_ambiguous(local.ticks())
        {
            return dt.is_ambiguous_daylight_saving_time();
        }
        self.0.rules.is_daylight_local(local.ticks())
    }

    /// `IsAmbiguousTime(dateTime)` / `IsAmbiguousTime(dateTimeOffset)`: the
    /// local time happens twice (the hour repeated when clocks go back).
    pub fn is_ambiguous_time<T: ZonedTime>(&self, time: T) -> bool {
        !T::ambiguous_offsets_in(time, self).is_empty()
    }

    /// `GetAmbiguousTimeOffsets(dateTime)`: the possible offsets, smallest first.
    pub fn get_ambiguous_time_offsets<T: ZonedTime>(&self, time: T) -> Result<Vec<TimeSpan>> {
        let offsets = T::ambiguous_offsets_in(time, self);
        if offsets.is_empty() {
            return Err(T::not_ambiguous());
        }
        Ok(offsets.into_iter().map(TimeSpan::from_ticks).collect())
    }

    /// `IsInvalidTime(dateTime)`: the local time is skipped (the hour lost
    /// when clocks go forward).
    pub fn is_invalid_time(&self, date_time: DateTime) -> bool {
        let applies = date_time.kind() == DateTimeKind::Unspecified
            || (date_time.kind() == DateTimeKind::Local && self.corresponding_kind() == DateTimeKind::Local);
        applies && self.0.rules.try_get_utc_offset(date_time.ticks(), false).is_none()
    }

    /// `TimeZoneInfo.ConvertTime(dateTime, destinationTimeZone)` /
    /// `ConvertTime(dateTimeOffset, destinationTimeZone)`. A `Utc` value is
    /// converted from UTC, any other `DateTime` from the local zone.
    pub fn convert_time<T: ZonedTime>(time: T, destination_time_zone: &TimeZoneInfo) -> T::Converted {
        T::convert_to(time, destination_time_zone)
    }

    /// `TimeZoneInfo.ConvertTime(dateTime, sourceTimeZone, destinationTimeZone)`
    pub fn convert_time_between(
        date_time: DateTime,
        source_time_zone: &TimeZoneInfo,
        destination_time_zone: &TimeZoneInfo,
    ) -> Result<DateTime> {
        convert(date_time, source_time_zone, destination_time_zone, true)
    }

    /// `TimeZoneInfo.ConvertTimeFromUtc(dateTime, destinationTimeZone)`
    pub fn convert_time_from_utc(date_time: DateTime, destination_time_zone: &TimeZoneInfo) -> Result<DateTime> {
        convert(date_time, &UTC, destination_time_zone, true)
    }

    /// `TimeZoneInfo.ConvertTimeToUtc(dateTime)`: from the local zone unless
    /// the value is already `Utc`.
    pub fn convert_time_to_utc(date_time: DateTime) -> Result<DateTime> {
        if date_time.kind() == DateTimeKind::Utc {
            return Ok(date_time);
        }
        convert(date_time, &TimeZoneInfo::local(), &UTC, true)
    }

    /// `TimeZoneInfo.ConvertTimeToUtc(dateTime, sourceTimeZone)`
    pub fn convert_time_to_utc_from(date_time: DateTime, source_time_zone: &TimeZoneInfo) -> Result<DateTime> {
        convert(date_time, source_time_zone, &UTC, true)
    }

    /// `TimeZoneInfo.ConvertTimeBySystemTimeZoneId(value, destinationTimeZoneId)`
    pub fn convert_time_by_system_time_zone_id<T: ZonedTime>(
        time: T,
        destination_time_zone_id: &str,
    ) -> Result<T::Converted> {
        Ok(T::convert_to(time, &Self::find_system_time_zone_by_id(destination_time_zone_id)?))
    }

    /// `TimeZoneInfo.ConvertTimeBySystemTimeZoneId(dateTime, sourceId, destinationId)`
    pub fn convert_time_by_system_time_zone_id_between(
        date_time: DateTime,
        source_time_zone_id: &str,
        destination_time_zone_id: &str,
    ) -> Result<DateTime> {
        let source = Self::find_system_time_zone_by_id(source_time_zone_id)?;
        let destination = Self::find_system_time_zone_by_id(destination_time_zone_id)?;
        if date_time.kind() == DateTimeKind::Local && source.corresponding_kind() != DateTimeKind::Local {
            // .NET converts from Local first when the source is not the local zone.
            let local = TimeZoneInfo::local();
            let unspecified = convert(date_time, &local, &source, true)?.specify_kind(DateTimeKind::Unspecified);
            return convert(unspecified, &source, &destination, true);
        }
        convert(date_time, &source, &destination, true)
    }

    /// The local zone's offset for a `DateTime`, as `DateTime` formatting and
    /// `DateTimeOffset` construction need it.
    pub(crate) fn local_utc_offset(date_time: DateTime) -> TimeSpan {
        Self::with_local(|local| local.utc_offset_of_date_time(date_time))
    }

    /// Converts UTC ticks to the local zone: (local ticks, ambiguous DST).
    pub(crate) fn utc_to_local_ticks(utc: i64) -> (i64, bool) {
        Self::with_local(|local| {
            let (offset, dst) = local.0.rules.offset_for_utc(utc);
            let ticks = clamp(utc + offset);
            (ticks, dst && local.0.rules.is_ambiguous(ticks))
        })
    }

    /// Converts local ticks to UTC without failing on invalid times, like
    /// `DateTime.ToUniversalTime`.
    pub(crate) fn local_to_utc_ticks(date_time: DateTime) -> i64 {
        let prefer_daylight = date_time.kind() == DateTimeKind::Local && date_time.is_ambiguous_daylight_saving_time();
        let offset = Self::with_local(|local| {
            local
                .0
                .rules
                .try_get_utc_offset(date_time.ticks(), prefer_daylight)
                .unwrap_or_else(|| local.0.rules.standard_offset_for_local(date_time.ticks()))
        });
        clamp(date_time.ticks() - offset)
    }
}

/// UTC and its aliases (`Etc/UTC`, `Zulu`, …), which .NET treats as UTC on Unix.
fn is_utc_alias(id: &str) -> bool {
    ["Etc/UTC", "Etc/UCT", "Etc/Universal", "Etc/Zulu", "UCT", "UTC", "Universal", "Zulu"]
        .iter()
        .any(|a| a.eq_ignore_ascii_case(id))
}

impl PartialEq for TimeZoneInfo {
    /// `Equals(other)`: same id (ignoring case) and same rules.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || (self.0.id.eq_ignore_ascii_case(&other.0.id) && self.has_same_rules(other))
    }
}

impl fmt::Display for TimeZoneInfo {
    /// `ToString()`: the display name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.display_name)
    }
}

impl fmt::Debug for TimeZoneInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimeZoneInfo")
            .field("id", &self.0.id)
            .field("base_utc_offset", &self.0.base_utc_offset)
            .field("supports_daylight_saving_time", &self.0.supports_daylight_saving_time)
            .finish()
    }
}

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

#[cfg(not(any(unix, windows)))]
mod platform {
    use super::*;
    pub(super) fn load_local() -> TimeZoneInfo {
        TimeZoneInfo::utc()
    }
    pub(super) fn load_system(id: &str) -> Result<TimeZoneInfo> {
        Err(not_found(id))
    }
    pub(super) fn system_ids() -> Vec<String> {
        Vec::new()
    }
}

/// Builds a zone from TZif bytes (used by the Unix loader and tests).
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn from_tzif(id: &str, data: &[u8]) -> Option<TimeZoneInfo> {
    let zone = tzif::parse(data)?;
    let base = zone.rules.base_offset();
    let mut adjustment_rules = history_adjustment_rules(zone.rules.history(), base, !zone.rules.rules().is_empty());
    for rule in zone.rules.rules().iter().filter_map(|r| recurring_to_adjustment(r, base)) {
        // Rules must not overlap: start the footer the day after the
        // recorded history it continues, when they share a day.
        let rule = match adjustment_rules.last() {
            Some(previous) if previous.date_end >= rule.date_start => AdjustmentRule {
                date_start: previous.date_end.date().add_days(1.0).unwrap_or(DateTime::MAX_VALUE.date()),
                ..rule
            },
            _ => rule,
        };
        adjustment_rules.push(rule);
    }
    Some(TimeZoneInfo::from_parts(
        id.to_owned(),
        display_name_for(base, id),
        zone.standard_name,
        zone.daylight_name,
        zone.rules,
        adjustment_rules,
        true,
    ))
}

/// Builds a zone from a POSIX TZ string such as `EST5EDT,M3.2.0,M11.1.0`.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn from_posix(id: &str, tz: &str) -> Option<TimeZoneInfo> {
    let posix = tzif::parse_posix(tz)?;
    let standard_name = posix.standard_name.clone();
    let daylight_name = posix.daylight.as_ref().map_or_else(|| standard_name.clone(), |d| d.0.clone());
    let base = posix.standard_offset;
    let rule = posix.into_rule();
    let adjustment_rules = recurring_to_adjustment(&rule, base).into_iter().collect();
    Some(TimeZoneInfo::from_parts(
        id.to_owned(),
        display_name_for(base, id),
        standard_name,
        daylight_name,
        ZoneRules::new(base, Vec::new(), vec![rule]),
        adjustment_rules,
        false,
    ))
}

/// The adjustment rules for recorded history, one per period that differs
/// from the base offset, as .NET's TZif loader produces them. The last
/// period is left out when recurring rules take over from it.
#[cfg_attr(not(unix), allow(dead_code))]
fn history_adjustment_rules(history: &[Period], base: i64, has_footer: bool) -> Vec<AdjustmentRule> {
    let count = if has_footer { history.len().saturating_sub(1) } else { history.len() };
    let mut standard = history.first().map_or(base, |p| p.offset);
    let mut rules = Vec::new();
    for period in &history[..count] {
        if !period.dst {
            standard = period.offset;
        }
        let daylight_delta = if period.dst { period.offset - standard } else { 0 };
        let base_delta = standard - base;
        if !period.dst && base_delta == 0 {
            continue;
        }
        rules.push(AdjustmentRule::for_period(period.start, period.end, daylight_delta, base_delta));
    }
    rules
}

/// The public `AdjustmentRule` for a recurring rule, when its transitions
/// fit .NET's `TransitionTime` (a time of day within one day).
#[cfg_attr(not(unix), allow(dead_code))]
fn recurring_to_adjustment(rule: &RecurringRule, base: i64) -> Option<AdjustmentRule> {
    let d = rule.daylight?;
    let to_transition = |t: RuleTime| -> Option<TransitionTime> {
        if !(0..TimeSpan::TICKS_PER_DAY).contains(&t.time) {
            return None;
        }
        let time = DateTime::from_raw(t.time - t.time % TimeSpan::TICKS_PER_MILLISECOND, DateTimeKind::Unspecified);
        match t.date {
            DateRule::Floating { month, week, day_of_week } => {
                TransitionTime::create_floating_date_rule(time, month, week, DayOfWeek::from_number(day_of_week)).ok()
            }
            DateRule::Fixed { month, day } => TransitionTime::create_fixed_date_rule(time, month, day).ok(),
            DateRule::JulianNoLeap(n) => {
                let (_, month, day) = crate::date_time::days_to_date(i64::from(n) - 1 + 365);
                TransitionTime::create_fixed_date_rule(time, month, day).ok()
            }
            _ => None,
        }
    };
    let start = to_transition(d.start)?;
    let end = to_transition(d.end)?;
    let date_start = if rule.start_local <= 0 {
        DateTime::MIN_VALUE
    } else {
        DateTime::from_raw(rule.start_local.min(MAX_TICKS), DateTimeKind::Unspecified).date()
    };
    AdjustmentRule::create_adjustment_rule_with_base_utc_offset_delta(
        date_start,
        DateTime::MAX_VALUE,
        TimeSpan::from_ticks(d.delta),
        start,
        end,
        TimeSpan::from_ticks(rule.standard_offset - base),
    )
    .ok()
}

#[cfg(test)]
mod tests;
