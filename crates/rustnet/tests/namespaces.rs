//! Checks that the umbrella crate exposes every type under its .NET namespace
//! and that the prelude works like the default global usings.

use rustnet::prelude::*;

#[test]
fn namespaces_resolve() {
    let _: rustnet::system::collections::generic::List<i32> = rustnet::system::collections::generic::List::new();
    let _: rustnet::system::text::StringBuilder = rustnet::system::text::StringBuilder::new();
    let _ = rustnet::system::linq::Enumerable::range(0, 3);
    let _: rustnet::system::Result<()> = Ok(());
}

#[test]
fn end_to_end_query() -> rustnet::system::Result<()> {
    let start = DateTime::new(2026, 1, 1)?;
    let days: List<DateTime> =
        Enumerable::range(0, 31).select(|d| start.add_days(f64::from(d))).collect::<rustnet::system::Result<_>>()?;
    let weekends = days.iter().where_(|d| matches!(d.day_of_week(), DayOfWeek::Saturday | DayOfWeek::Sunday)).count();
    assert_eq!(weekends, 9);

    let by_weekday = days.iter().to_lookup(|d| d.day_of_week());
    assert_eq!(by_weekday.get(&DayOfWeek::Thursday).len(), 5);

    let first_monday = days.iter().first_where(|d| d.day_of_week() == DayOfWeek::Monday)?;
    assert_eq!(first_monday.to_string_format("yyyy-MM-dd")?, "2026-01-05");

    let total = days.iter().aggregate_with_seed(TimeSpan::ZERO, |acc, d| acc + d.time_of_day());
    assert_eq!(total, TimeSpan::ZERO);
    Ok(())
}

#[test]
fn two_parameter_result_still_works_with_prelude() {
    fn io() -> Result<(), std::io::Error> {
        Ok(())
    }
    assert!(io().is_ok());
}

#[test]
fn exceptions_propagate_with_question_mark() {
    fn parse_all(inputs: &[&str]) -> rustnet::system::Result<List<i32>> {
        let mut out = List::new();
        for s in inputs {
            out.add(s.parse::<i32>()?);
        }
        Ok(out)
    }
    assert_eq!(parse_all(&["1", "2"]).unwrap().count(), 2);
    let err = parse_all(&["1", "x"]).unwrap_err();
    assert!(err.is(&ExceptionKind::FormatException));
}
