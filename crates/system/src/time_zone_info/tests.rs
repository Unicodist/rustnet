use super::*;
use crate::ExceptionKind;

fn hours(h: i64) -> TimeSpan {
    TimeSpan::from_hms(h, 0, 0)
}

fn hm(h: i64, m: i64) -> TimeSpan {
    TimeSpan::from_hms(h, m, 0)
}

fn dt(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime {
    DateTime::new_hms(y, mo, d, h, mi, 0).unwrap()
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime {
    dt(y, mo, d, h, mi).specify_kind(DateTimeKind::Utc)
}

/// A custom Central-European-style zone: UTC+1, DST +1h from the last
/// Sunday of March 02:00 to the last Sunday of October 03:00.
fn custom_cet() -> TimeZoneInfo {
    let start = TransitionTime::create_floating_date_rule(dt(1, 1, 1, 2, 0), 3, 5, DayOfWeek::Sunday).unwrap();
    let end = TransitionTime::create_floating_date_rule(dt(1, 1, 1, 3, 0), 10, 5, DayOfWeek::Sunday).unwrap();
    let rule = AdjustmentRule::create_adjustment_rule(
        DateTime::new(1, 1, 1).unwrap(),
        DateTime::new(9999, 12, 31).unwrap(),
        hours(1),
        start,
        end,
    )
    .unwrap();
    TimeZoneInfo::create_custom_time_zone_with_rules(
        "Custom CET",
        hours(1),
        "(UTC+01:00) Custom",
        "Custom Standard Time",
        "Custom Daylight Time",
        &[rule],
        false,
    )
    .unwrap()
}

#[test]
fn utc_zone() {
    let zone = TimeZoneInfo::utc();
    assert_eq!(zone.id(), "UTC");
    assert_eq!(zone.base_utc_offset(), TimeSpan::ZERO);
    assert!(!zone.supports_daylight_saving_time());
    assert_eq!(zone.get_utc_offset(dt(2026, 7, 1, 0, 0)), TimeSpan::ZERO);
    assert!(zone.get_adjustment_rules().is_empty());
    assert_eq!(TimeZoneInfo::utc(), TimeZoneInfo::utc());
    let found = TimeZoneInfo::find_system_time_zone_by_id("UTC").unwrap();
    assert!(found.has_same_rules(&zone));
}

#[test]
fn transition_time_validation() {
    let time = dt(1, 1, 1, 2, 0);
    assert!(TransitionTime::create_fixed_date_rule(time, 3, 31).unwrap().is_fixed_date_rule());
    let floating = TransitionTime::create_floating_date_rule(time, 3, 2, DayOfWeek::Sunday).unwrap();
    assert!(!floating.is_fixed_date_rule());
    assert_eq!((floating.month(), floating.week(), floating.day_of_week()), (3, 2, DayOfWeek::Sunday));
    for (month, day) in [(0, 1), (13, 1), (3, 0), (3, 32)] {
        let err = TransitionTime::create_fixed_date_rule(time, month, day).unwrap_err();
        assert_eq!(*err.kind(), ExceptionKind::ArgumentOutOfRangeException, "{month}/{day}");
    }
    let err = TransitionTime::create_floating_date_rule(time, 3, 6, DayOfWeek::Sunday).unwrap_err();
    assert_eq!(*err.kind(), ExceptionKind::ArgumentOutOfRangeException);
    // TimeOfDay must have no date component and whole milliseconds.
    assert!(TransitionTime::create_fixed_date_rule(dt(2026, 1, 1, 2, 0), 3, 1).is_err());
    assert!(TransitionTime::create_fixed_date_rule(time.add_ticks(1).unwrap(), 3, 1).is_err());
    assert!(TransitionTime::create_fixed_date_rule(time.specify_kind(DateTimeKind::Utc), 3, 1).is_err());
}

#[test]
fn adjustment_rule_validation() {
    let start = TransitionTime::create_fixed_date_rule(dt(1, 1, 1, 2, 0), 4, 1).unwrap();
    let end = TransitionTime::create_fixed_date_rule(dt(1, 1, 1, 2, 0), 10, 1).unwrap();
    let d = |y| DateTime::new(y, 1, 1).unwrap();
    assert!(AdjustmentRule::create_adjustment_rule(d(2000), d(2010), hours(1), start, end).is_ok());
    // end before start
    assert!(AdjustmentRule::create_adjustment_rule(d(2010), d(2000), hours(1), start, end).is_err());
    // equal transitions
    assert!(AdjustmentRule::create_adjustment_rule(d(2000), d(2010), hours(1), start, start).is_err());
    // local kind
    let local = d(2000).specify_kind(DateTimeKind::Local);
    assert!(AdjustmentRule::create_adjustment_rule(local, d(2010), hours(1), start, end).is_err());
    // time-of-day component
    assert!(AdjustmentRule::create_adjustment_rule(dt(2000, 1, 1, 1, 0), d(2010), hours(1), start, end).is_err());
    // delta out of range / not whole minutes
    assert!(AdjustmentRule::create_adjustment_rule(d(2000), d(2010), hours(15), start, end).is_err());
    assert!(AdjustmentRule::create_adjustment_rule(d(2000), d(2010), TimeSpan::from_ticks(1), start, end).is_err());
}

#[test]
fn custom_zone_offsets_and_transitions() {
    let zone = custom_cet();
    assert!(zone.supports_daylight_saving_time());
    assert_eq!(zone.base_utc_offset(), hours(1));
    assert_eq!(zone.get_utc_offset(dt(2026, 1, 15, 12, 0)), hours(1));
    assert_eq!(zone.get_utc_offset(dt(2026, 7, 15, 12, 0)), hours(2));
    // 2026-03-29 is the last Sunday of March: 02:00-03:00 does not exist.
    assert!(zone.is_invalid_time(dt(2026, 3, 29, 2, 30)));
    assert!(!zone.is_invalid_time(dt(2026, 3, 29, 3, 0)));
    assert!(!zone.is_invalid_time(dt(2026, 3, 29, 1, 59)));
    // 2026-10-25 is the last Sunday of October: 02:00-03:00 happens twice.
    let ambiguous = dt(2026, 10, 25, 2, 30);
    assert!(zone.is_ambiguous_time(ambiguous));
    assert!(!zone.is_daylight_saving_time(ambiguous));
    assert_eq!(zone.get_utc_offset(ambiguous), hours(1));
    assert_eq!(zone.get_ambiguous_time_offsets(ambiguous).unwrap(), vec![hours(1), hours(2)]);
    assert!(zone.get_ambiguous_time_offsets(dt(2026, 7, 1, 0, 0)).is_err());
    // UTC instants on either side of the transitions.
    assert_eq!(zone.get_utc_offset(utc(2026, 3, 29, 0, 59)), hours(1));
    assert_eq!(zone.get_utc_offset(utc(2026, 3, 29, 1, 0)), hours(2));
    assert!(zone.is_daylight_saving_time(utc(2026, 10, 25, 0, 30)));
    assert!(zone.is_ambiguous_time(utc(2026, 10, 25, 0, 30)));
    assert!(!zone.is_daylight_saving_time(utc(2026, 10, 25, 1, 0)));
    assert!(zone.is_ambiguous_time(utc(2026, 10, 25, 1, 30)));
    assert!(!zone.is_ambiguous_time(utc(2026, 10, 25, 2, 0)));
}

#[test]
fn custom_zone_conversions() {
    let zone = custom_cet();
    let summer = TimeZoneInfo::convert_time_from_utc(utc(2026, 7, 1, 10, 0), &zone).unwrap();
    assert_eq!(summer, dt(2026, 7, 1, 12, 0));
    assert_eq!(summer.kind(), DateTimeKind::Unspecified);
    let back = TimeZoneInfo::convert_time_to_utc_from(summer, &zone).unwrap();
    assert_eq!(back, utc(2026, 7, 1, 10, 0));
    assert_eq!(back.kind(), DateTimeKind::Utc);
    // Ambiguous local times convert as standard time.
    let ambiguous = TimeZoneInfo::convert_time_to_utc_from(dt(2026, 10, 25, 2, 30), &zone).unwrap();
    assert_eq!(ambiguous, utc(2026, 10, 25, 1, 30));
    // Invalid local times throw ArgumentException.
    let err = TimeZoneInfo::convert_time_to_utc_from(dt(2026, 3, 29, 2, 30), &zone).unwrap_err();
    assert_eq!(*err.kind(), ExceptionKind::ArgumentException);
    // Zone to zone.
    let other = TimeZoneInfo::create_custom_time_zone("Plus9", hours(9), "(UTC+09:00)", "Plus9").unwrap();
    let converted = TimeZoneInfo::convert_time_between(dt(2026, 7, 1, 12, 0), &zone, &other).unwrap();
    assert_eq!(converted, dt(2026, 7, 1, 19, 0));
    // A UTC DateTime whose source zone is not UTC is rejected.
    let err = TimeZoneInfo::convert_time_between(utc(2026, 7, 1, 12, 0), &zone, &other).unwrap_err();
    assert_eq!(*err.kind(), ExceptionKind::ArgumentException);
    // DateTimeOffset conversions keep the instant and change the offset.
    let dto = DateTimeOffset::new_with_offset(dt(2026, 7, 1, 10, 0), TimeSpan::ZERO).unwrap();
    let in_zone = TimeZoneInfo::convert_time(dto, &zone);
    assert_eq!(in_zone.offset(), hours(2));
    assert_eq!(in_zone.date_time(), dt(2026, 7, 1, 12, 0));
    assert_eq!(in_zone, dto);
    let winter = DateTimeOffset::new_with_offset(dt(2026, 1, 1, 10, 0), TimeSpan::ZERO).unwrap();
    assert_eq!(TimeZoneInfo::convert_time(winter, &zone).offset(), hours(1));
}

#[test]
fn custom_zone_rules_round_trip() {
    let zone = custom_cet();
    let rules = zone.get_adjustment_rules();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].daylight_delta(), hours(1));
    assert_eq!(rules[0].daylight_transition_start().month(), 3);
    assert!(zone.has_same_rules(&custom_cet()));
    let disabled =
        TimeZoneInfo::create_custom_time_zone_with_rules("No DST", hours(1), "d", "s", "dl", &rules, true).unwrap();
    assert!(!disabled.supports_daylight_saving_time());
    assert_eq!(disabled.daylight_name(), "s");
    assert_eq!(disabled.get_utc_offset(dt(2026, 7, 1, 0, 0)), hours(1));
    assert!(!disabled.has_same_rules(&zone));
    // Invalid offsets and ids.
    assert!(TimeZoneInfo::create_custom_time_zone("", hours(1), "d", "s").is_err());
    assert!(TimeZoneInfo::create_custom_time_zone("x", hours(15), "d", "s").is_err());
    assert!(TimeZoneInfo::create_custom_time_zone("x", TimeSpan::from_ticks(1), "d", "s").is_err());
    let zone = TimeZoneInfo::create_custom_time_zone("x", hm(5, 45), "d", "s").unwrap();
    assert_eq!(zone.get_utc_offset(dt(2026, 7, 1, 0, 0)), hm(5, 45));
}

#[test]
fn rule_with_base_offset_delta() {
    // A rule period where the standard offset itself shifts by +1h.
    let start = TransitionTime::create_fixed_date_rule(dt(1, 1, 1, 0, 0), 1, 1).unwrap();
    let end = TransitionTime::create_fixed_date_rule(dt(1, 1, 1, 0, 0), 1, 2).unwrap();
    let rule = AdjustmentRule::create_adjustment_rule_with_base_utc_offset_delta(
        DateTime::new(2020, 1, 1).unwrap(),
        DateTime::new(2020, 12, 31).unwrap(),
        TimeSpan::ZERO,
        start,
        end,
        hours(1),
    )
    .unwrap();
    let zone =
        TimeZoneInfo::create_custom_time_zone_with_rules("Shift", hours(3), "d", "s", "dl", &[rule], false).unwrap();
    assert_eq!(zone.get_utc_offset(dt(2020, 6, 1, 0, 0)), hours(4));
    assert_eq!(zone.get_utc_offset(dt(2021, 6, 1, 0, 0)), hours(3));
}

#[test]
fn not_found() {
    for id in ["Not/A_Zone", "../../etc/passwd", "", "/etc/localtime", "America/../etc"] {
        let err = TimeZoneInfo::find_system_time_zone_by_id(id).unwrap_err();
        assert!(
            matches!(*err.kind(), ExceptionKind::TimeZoneNotFoundException | ExceptionKind::ArgumentException),
            "{id}: {err:?}"
        );
        assert!(TimeZoneInfo::try_find_system_time_zone_by_id(id).is_none());
    }
}

#[test]
fn local_zone_is_consistent() {
    let local = TimeZoneInfo::local();
    let now = DateTime::utc_now();
    let offset = local.get_utc_offset(now);
    let local_now = now.to_local_time();
    assert_eq!(local_now.kind(), DateTimeKind::Local);
    assert_eq!(local_now.ticks() - now.ticks(), offset.ticks());
    assert_eq!(local_now.to_universal_time(), now);
    let dto = DateTimeOffset::now();
    assert_eq!(dto.offset(), local.get_utc_offset(dto));
}

#[cfg(all(unix, not(target_os = "android")))]
mod iana {
    use super::*;

    fn zone(id: &str) -> Option<TimeZoneInfo> {
        let zone = TimeZoneInfo::try_find_system_time_zone_by_id(id);
        if zone.is_none() {
            eprintln!("skipping: {id} is not installed");
        }
        zone
    }

    #[test]
    fn new_york() {
        let Some(ny) = zone("America/New_York") else { return };
        assert_eq!(ny.id(), "America/New_York");
        assert!(ny.has_iana_id());
        assert!(ny.supports_daylight_saving_time());
        assert_eq!(ny.base_utc_offset(), hours(-5));
        assert_eq!(ny.get_utc_offset(utc(2026, 1, 15, 12, 0)), hours(-5));
        assert_eq!(ny.get_utc_offset(utc(2026, 7, 15, 12, 0)), hours(-4));
        // 2026-03-08 02:00 springs forward; 2026-11-01 02:00 falls back.
        assert!(ny.is_invalid_time(dt(2026, 3, 8, 2, 30)));
        assert!(!ny.is_invalid_time(dt(2026, 3, 8, 3, 0)));
        assert!(ny.is_ambiguous_time(dt(2026, 11, 1, 1, 30)));
        assert_eq!(ny.get_ambiguous_time_offsets(dt(2026, 11, 1, 1, 30)).unwrap(), vec![hours(-5), hours(-4)]);
        assert_eq!(TimeZoneInfo::convert_time_from_utc(utc(2026, 3, 8, 6, 59), &ny).unwrap(), dt(2026, 3, 8, 1, 59));
        assert_eq!(TimeZoneInfo::convert_time_from_utc(utc(2026, 3, 8, 7, 0), &ny).unwrap(), dt(2026, 3, 8, 3, 0));
        assert_eq!(
            TimeZoneInfo::convert_time_to_utc_from(dt(2026, 11, 1, 1, 30), &ny).unwrap(),
            utc(2026, 11, 1, 6, 30)
        );
        // History: 1883 local mean time (-4:56:02, truncated to minutes) and
        // the far future (POSIX footer rule).
        assert_eq!(ny.get_utc_offset(utc(1850, 1, 1, 0, 0)), hm(-4, -56));
        assert_eq!(ny.get_utc_offset(utc(2150, 7, 1, 0, 0)), hours(-4));
        assert_eq!(ny.get_utc_offset(utc(2150, 1, 1, 0, 0)), hours(-5));
        // 1945: war time (no DST switch); 1974: year-round DST trial.
        assert_eq!(ny.get_utc_offset(utc(1974, 2, 1, 12, 0)), hours(-4));
        let rules = ny.get_adjustment_rules();
        assert!(!rules.is_empty());
        assert!(rules.windows(2).all(|w| w[0].date_end() < w[1].date_start()));
    }

    #[test]
    fn southern_hemisphere_and_fractional() {
        if let Some(sydney) = zone("Australia/Sydney") {
            assert_eq!(sydney.get_utc_offset(utc(2026, 1, 15, 0, 0)), hours(11));
            assert_eq!(sydney.get_utc_offset(utc(2026, 7, 15, 0, 0)), hours(10));
            assert!(sydney.is_daylight_saving_time(dt(2026, 12, 25, 12, 0)));
            assert!(!sydney.is_daylight_saving_time(dt(2026, 6, 25, 12, 0)));
            // DST ends 2026-04-05 03:00 local -> 02:00; begins 2026-10-04 02:00 -> 03:00.
            assert!(sydney.is_ambiguous_time(dt(2026, 4, 5, 2, 30)));
            assert!(sydney.is_invalid_time(dt(2026, 10, 4, 2, 30)));
        }
        if let Some(kolkata) = zone("Asia/Kolkata") {
            assert_eq!(kolkata.get_utc_offset(utc(2026, 7, 1, 0, 0)), hm(5, 30));
        }
        if let Some(adelaide) = zone("Australia/Adelaide") {
            assert_eq!(adelaide.get_utc_offset(utc(2026, 1, 1, 0, 0)), hm(10, 30));
        }
        if let Some(london) = zone("Europe/London") {
            assert_eq!(london.get_utc_offset(utc(2026, 1, 1, 0, 0)), TimeSpan::ZERO);
            assert_eq!(london.get_utc_offset(utc(2026, 7, 1, 0, 0)), hours(1));
            let dto = DateTimeOffset::new_with_offset(dt(2026, 7, 1, 12, 0), TimeSpan::ZERO).unwrap();
            let converted = TimeZoneInfo::convert_time_by_system_time_zone_id(dto, "Europe/London").unwrap();
            assert_eq!(converted.offset(), hours(1));
            assert_eq!(converted.hour(), 13);
        }
    }

    #[test]
    fn system_zone_list() {
        let zones = TimeZoneInfo::get_system_time_zones();
        if zones.is_empty() {
            return;
        }
        assert!(zones.windows(2).all(|w| w[0].base_utc_offset() <= w[1].base_utc_offset()));
        assert!(zones.iter().any(|z| z.id() == "America/New_York"));
    }

    #[test]
    fn zone_cache_identity() {
        let Some(a) = zone("Europe/Paris") else { return };
        let b = TimeZoneInfo::find_system_time_zone_by_id("Europe/Paris").unwrap();
        assert_eq!(a, b);
        assert!(a.has_same_rules(&b));
    }
}

#[cfg(windows)]
mod windows_registry {
    use super::*;

    #[test]
    fn eastern_standard_time() {
        let zone = TimeZoneInfo::find_system_time_zone_by_id("Eastern Standard Time").unwrap();
        assert_eq!(zone.id(), "Eastern Standard Time");
        assert!(!zone.has_iana_id());
        assert_eq!(zone.base_utc_offset(), hours(-5));
        assert_eq!(zone.get_utc_offset(utc(2026, 1, 15, 12, 0)), hours(-5));
        assert_eq!(zone.get_utc_offset(utc(2026, 7, 15, 12, 0)), hours(-4));
        assert!(zone.is_invalid_time(dt(2026, 3, 8, 2, 30)));
        assert!(zone.is_ambiguous_time(dt(2026, 11, 1, 1, 30)));
        assert!(!TimeZoneInfo::get_system_time_zones().is_empty());
    }
}

#[cfg(all(unix, not(target_os = "android")))]
#[test]
fn iana_history_rules() {
    let Some(ny) = TimeZoneInfo::try_find_system_time_zone_by_id("America/New_York") else { return };
    let rules = ny.get_adjustment_rules();
    // Recorded DST periods (e.g. 2006 summer) plus the recurring footer rule.
    let summer_2006 = utc(2006, 7, 1, 0, 0);
    let rule = rules.iter().find(|r| r.date_start() <= summer_2006 && summer_2006 <= r.date_end()).unwrap();
    assert_eq!(rule.daylight_delta(), hours(1));
    assert_eq!(rule.base_utc_offset_delta(), TimeSpan::ZERO);
    let last = rules.last().unwrap();
    assert_eq!(last.date_end(), DateTime::MAX_VALUE);
    assert!(!last.daylight_transition_start().is_fixed_date_rule());
    // A custom zone built from these rules matches the system zone.
    let copy = TimeZoneInfo::create_custom_time_zone_with_rules(
        "NY copy",
        ny.base_utc_offset(),
        "d",
        "s",
        "dl",
        &rules,
        false,
    )
    .unwrap();
    for t in [utc(2006, 7, 1, 0, 0), utc(2006, 1, 1, 0, 0), utc(2030, 7, 1, 0, 0), utc(2030, 12, 1, 0, 0)] {
        assert_eq!(copy.get_utc_offset(t), ny.get_utc_offset(t), "{t}");
    }
}

#[test]
fn corrupt_tzif_is_rejected_without_allocating() {
    // v1 header claiming 0xFFFFFFFF transitions in a tiny file.
    let mut data = b"TZif\0".to_vec();
    data.extend_from_slice(&[0; 15]);
    for count in [0u32, 0, 0, u32::MAX, 1, 4] {
        data.extend_from_slice(&count.to_be_bytes());
    }
    data.extend_from_slice(&[0; 16]);
    assert!(tzif::parse(&data).is_none());
    assert!(from_tzif("Bad/Zone", &data).is_none());
}

#[test]
fn local_zone_is_never_the_utc_instance() {
    let local = TimeZoneInfo::local();
    assert!(!Arc::ptr_eq(&local.0, &TimeZoneInfo::utc().0));
    // Local values convert from the local zone whatever it is.
    let now = DateTime::now();
    assert_eq!(TimeZoneInfo::convert_time_to_utc(now).unwrap(), now.to_universal_time());
    let paris = custom_cet();
    assert!(TimeZoneInfo::convert_time(now, &paris).is_ok());
}

/// Runs only when the local zone is America/New_York (e.g. `TZ=America/New_York`).
#[test]
fn local_repeated_hour_keeps_daylight_flag() {
    let local = TimeZoneInfo::local();
    if local.id() != "America/New_York" {
        return;
    }
    // 05:30Z is 01:30 EDT (first pass), 06:30Z is 01:30 EST (second pass).
    let first = utc(2026, 11, 1, 5, 30).to_local_time();
    let second = utc(2026, 11, 1, 6, 30).to_local_time();
    assert_eq!(first.ticks(), second.ticks());
    assert!(first.is_daylight_saving_time());
    assert!(!second.is_daylight_saving_time());
    assert_eq!(local.get_utc_offset(first), hours(-4));
    assert_eq!(local.get_utc_offset(second), hours(-5));
    assert_eq!(first.to_universal_time(), utc(2026, 11, 1, 5, 30));
    assert_eq!(second.to_universal_time(), utc(2026, 11, 1, 6, 30));
}
