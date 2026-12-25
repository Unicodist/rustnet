//! .NET's value types as options.

use rustnet_collections::Stack;
use rustnet_collections_concurrent::ConcurrentStack;
use rustnet_collections_immutable::ImmutableStack;
use rustnet_extensions_configuration::*;
use rustnet_extensions_configuration_binder::ConfigurationBinder;
use rustnet_system::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, DayOfWeek, Decimal, Guid, TimeOnly, TimeSpan, Version, decimal,
};
use rustnet_uri::{Uri, UriKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Job {
    id: Guid,
    timeout: TimeSpan,
    first_run: DateTime,
    expires: Option<DateTimeOffset>,
    holiday: Option<DateOnly>,
    at: TimeOnly,
    price: Decimal,
    limit: Option<Decimal>,
    minimum_version: Version,
    days: Vec<DayOfWeek>,
    rates: BTreeMap<DateOnly, Decimal>,
}

fn job() -> Job {
    Job {
        id: Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap(),
        timeout: TimeSpan::from_hms(0, 0, 30),
        first_run: DateTime::new(2026, 12, 24).unwrap().specify_kind(DateTimeKind::Utc),
        expires: Some(DateTimeOffset::parse("2026-12-24T10:32:09+05:45").unwrap()),
        holiday: Some(DateOnly::new(2026, 12, 25).unwrap()),
        at: TimeOnly::new_hm(3, 30).unwrap(),
        price: decimal!(19.90),
        limit: Some(decimal!(5)),
        minimum_version: Version::new(1, 2).unwrap(),
        days: vec![DayOfWeek::Monday],
        rates: BTreeMap::from([(DateOnly::new(2026, 1, 1).unwrap(), decimal!(1.10))]),
    }
}

fn config(pairs: &[(&str, &str)]) -> Arc<ConfigurationRoot> {
    ConfigurationBuilder::new().add_in_memory_collection(pairs.iter().copied()).build().unwrap()
}

#[test]
fn values_are_parsed() {
    let config = config(&[
        ("Id", "{0F8FAD5B-D9CB-469F-A165-70867728950E}"),
        ("Timeout", " 00:00:30 "),
        ("FirstRun", "2026-12-24T00:00:00Z"),
        ("Expires", "2026-12-24T10:32:09+05:45"),
        ("Holiday", "12/25/2026"),
        ("At", "3:30 AM"),
        ("Price", "19.90"),
        ("Limit", "5"),
        ("MinimumVersion", "1.2"),
        ("Days:0", "monday"),
        ("Rates:2026-01-01", "1.10"),
    ]);
    let read: Job = config.deserialize().unwrap();
    assert_eq!(read, job());
    assert_eq!(read.price.to_string(), "19.90");
    assert_eq!(read.first_run.kind(), DateTimeKind::Utc);
}

#[test]
fn existing_values_stay() {
    let mut options = job();
    config(&[("Timeout", "00:01"), ("Days:0", "5")]).bind(&mut options).unwrap();
    let expected =
        Job { timeout: TimeSpan::from_hms(0, 1, 0), days: vec![DayOfWeek::Monday, DayOfWeek::Friday], ..job() };
    assert_eq!(options, expected);
    assert_eq!(options.price.to_string(), "19.90");
    assert_eq!(options.first_run.kind(), DateTimeKind::Utc);
}

#[test]
fn empty_values_are_none() {
    let mut options = job();
    config(&[("Expires", ""), ("Holiday", ""), ("Limit", "")]).bind(&mut options).unwrap();
    assert_eq!(options, Job { expires: None, holiday: None, limit: None, ..job() });
}

#[test]
fn uris() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Api {
        base: Uri,
        proxy: Option<Uri>,
        fallback: Option<Uri>,
        retries: i32,
    }
    let uri = |text: &str| Uri::try_create(text, UriKind::RelativeOrAbsolute).unwrap();
    let mut options = Api { base: uri(""), proxy: Some(uri("http://proxy")), fallback: Some(uri("")), retries: 0 };
    config(&[("Proxy", ""), ("Retries", "3")]).bind(&mut options).unwrap();
    assert_eq!(options, Api { base: uri(""), proxy: None, fallback: Some(uri("")), retries: 3 });
    config(&[("Base", "https://example.com"), ("Fallback", "/v2")]).bind(&mut options).unwrap();
    assert_eq!((options.base, options.fallback), (uri("https://example.com"), Some(uri("/v2"))));

    // The same inside other types.
    #[derive(Debug, PartialEq, Deserialize)]
    struct ProxyUri(Uri);
    #[derive(Debug, PartialEq, Deserialize)]
    struct Wrapped {
        proxy: Option<ProxyUri>,
        boxed: Option<Box<Uri>>,
        other: Option<ProxyUri>,
    }
    let wrapped: Wrapped = config(&[("Proxy", ""), ("Boxed", ""), ("Other", "/v2")]).deserialize().unwrap();
    assert_eq!(wrapped, Wrapped { proxy: None, boxed: None, other: Some(ProxyUri(uri("/v2"))) });
}

#[test]
fn errors_name_the_key_but_not_the_value() {
    for key in ["Price", "Timeout", "FirstRun", "Id"] {
        let error = config(&[(key, "hunter2")]).bind(&mut job()).unwrap_err();
        let text = format!("{error:?}");
        assert!(error.message().contains(&format!("'{key}'")), "{text}");
        assert!(error.message().contains("could not be converted to System."), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }
    // No thousands separators: "1,5" isn't 15.
    assert!(config(&[]).get_value::<Decimal>("Price").unwrap().is_none());
    assert!(config(&[("Price", "1,5")]).get_value::<Decimal>("Price").is_err());
}

/// Binding to an instance writes the instance and reads it back, which must
/// not turn a stack upside down.
#[test]
fn bind_keeps_the_order_of_a_stack() {
    #[derive(Serialize, Deserialize)]
    struct Options {
        name: String,
        steps: Stack<i32>,
        shared_steps: ConcurrentStack<i32>,
        fixed_steps: ImmutableStack<i32>,
    }
    let mut options = Options {
        name: String::new(),
        steps: [1, 2, 3].into_iter().collect(),
        shared_steps: [1, 2, 3].into_iter().collect(),
        fixed_steps: [1, 2, 3].into_iter().collect(),
    };
    config(&[("Name", "a")]).bind(&mut options).unwrap();
    assert_eq!(options.name, "a");
    assert_eq!(options.steps.iter().copied().collect::<Vec<_>>(), [3, 2, 1]);
    assert_eq!(options.shared_steps.to_array(), [3, 2, 1]);
    assert_eq!(options.fixed_steps.iter().copied().collect::<Vec<_>>(), [3, 2, 1]);
}
