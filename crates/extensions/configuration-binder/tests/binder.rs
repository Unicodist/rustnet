use rustnet_extensions_configuration::*;
use rustnet_extensions_configuration_binder::{BinderOptions, ConfigurationBinder};
use rustnet_system::{ExceptionKind, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

fn config(pairs: &[(&str, &str)]) -> Arc<ConfigurationRoot> {
    ConfigurationBuilder::new().add_in_memory_collection(pairs.iter().copied()).build().unwrap()
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Clone, Copy)]
enum Mode {
    #[default]
    Off,
    Fast,
    Safe,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)] // lets a `None` backup be created from partial configuration
struct Endpoint {
    host: String,
    port: u16,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct AppOptions {
    name: String,
    retries: u32,
    ratio: f64,
    enabled: bool,
    mode: Mode,
    tags: Vec<String>,
    limits: HashMap<String, u32>,
    primary: Endpoint,
    backup: Option<Endpoint>,
    timeout_ms: Option<u64>,
    #[serde(rename = "letter")]
    initial: char,
}

impl Default for AppOptions {
    fn default() -> Self {
        Self {
            name: "default".into(),
            retries: 3,
            ratio: 0.5,
            enabled: false,
            mode: Mode::Off,
            tags: vec!["base".into()],
            limits: HashMap::from([("a".into(), 1)]),
            primary: Endpoint { host: "localhost".into(), port: 80 },
            backup: None,
            timeout_ms: Some(100),
            initial: 'x',
        }
    }
}

#[test]
fn get_as_binds_over_defaults() -> Result<()> {
    let c = config(&[
        ("App:Name", "shop"),
        ("App:Enabled", "TRUE"),
        ("App:Mode", "safe"),
        ("App:Tags:0", "web"),
        ("App:Tags:1", "api"),
        ("App:Limits:B", "2"),
        ("App:Primary:Port", " 8080 "),
        ("App:Backup:Host", "backup.local"),
        ("App:TIMEOUT_MS", "250"),
        ("App:Letter", "q"),
        ("App:Unknown", "ignored"),
    ]);
    let o: AppOptions = c.get_section("App").get_as()?.unwrap();
    assert_eq!(o.name, "shop");
    assert_eq!(o.retries, 3, "missing keys keep the default");
    assert_eq!(o.ratio, 0.5);
    assert!(o.enabled);
    assert_eq!(o.mode, Mode::Safe);
    assert_eq!(o.tags, ["base", "web", "api"], "collections append like .NET");
    assert_eq!(o.limits, HashMap::from([("a".into(), 1), ("B".into(), 2)]));
    assert_eq!(o.primary, Endpoint { host: "localhost".into(), port: 8080 });
    assert_eq!(o.backup, Some(Endpoint { host: "backup.local".into(), port: 0 }));
    assert_eq!(o.timeout_ms, Some(250));
    assert_eq!(o.initial, 'q');
    Ok(())
}

#[test]
fn missing_section_is_none() -> Result<()> {
    let c = config(&[("A", "1")]);
    assert_eq!(c.get_section("Missing").get_as::<AppOptions>()?, None);
    Ok(())
}

#[test]
fn bind_keeps_unconfigured_values() -> Result<()> {
    let c = config(&[("Primary:Host", "db"), ("Retries", "7")]);
    let mut o = AppOptions { name: "mine".into(), ..Default::default() };
    c.bind(&mut o)?;
    assert_eq!((o.name.as_str(), o.retries, o.primary.host.as_str(), o.primary.port), ("mine", 7, "db", 80));
    let mut e = Endpoint::default();
    c.bind_section("Primary", &mut e)?;
    assert_eq!(e.host, "db");
    c.bind_section("Nope", &mut e)?;
    assert_eq!(e.host, "db");
    Ok(())
}

#[test]
fn conversion_errors_name_the_path_and_type() {
    let c = config(&[("App:Primary:Port", "eighty")]);
    let err = c.get_section("App").get_as::<AppOptions>().unwrap_err();
    assert!(err.is(&ExceptionKind::InvalidOperationException));
    assert_eq!(err.message(), "Failed to convert configuration value at 'App:Primary:Port' to type 'u16'.");
    assert!(err.inner_exception().unwrap().is(&ExceptionKind::FormatException));

    let err = config(&[("Enabled", "yes")]).get_as::<AppOptions>().unwrap_err();
    assert_eq!(err.message(), "Failed to convert configuration value at 'Enabled' to type 'bool'.");
}

#[test]
fn unknown_enum_variant_is_reported_with_path() {
    let err = config(&[("Mode", "turbo")]).get_as::<AppOptions>().unwrap_err();
    assert!(err.message().starts_with("Failed to bind configuration at 'Mode':"), "{}", err.message());
}

#[test]
fn error_on_unknown_configuration() {
    let c = config(&[("Host", "h"), ("Bogus", "1"), ("Other", "2")]);
    assert!(c.get_as::<Endpoint>().is_ok());
    let err = c.get_as_with::<Endpoint>(BinderOptions::new().error_on_unknown_configuration(true)).unwrap_err();
    assert!(err.message().contains("'Bogus', 'Other'"), "{}", err.message());
}

#[test]
fn get_value() -> Result<()> {
    let c = config(&[("Port", "8080"), ("Ratio", "1.5"), ("Flag", "False"), ("Bad", "x"), ("S:Mode", "FAST")]);
    assert_eq!(c.get_value::<u16>("port")?, Some(8080));
    assert_eq!(c.get_value::<f64>("Ratio")?, Some(1.5));
    assert_eq!(c.get_value::<bool>("Flag")?, Some(false));
    assert_eq!(c.get_value::<String>("Port")?.as_deref(), Some("8080"));
    assert_eq!(c.get_value::<u16>("Missing")?, None);
    assert_eq!(c.get_value_or("Missing", 5u16)?, 5);
    assert_eq!(c.get_value::<Option<u16>>("Port")?, Some(Some(8080)));
    assert_eq!(c.get_section("S").get_value::<Mode>("mode")?, Some(Mode::Fast));
    let err = c.get_value::<u16>("Bad").unwrap_err();
    assert_eq!(err.message(), "Failed to convert configuration value at 'Bad' to type 'u16'.");
    let err = c.get_section("S").get_value::<u8>("Mode").unwrap_err();
    assert_eq!(err.message(), "Failed to convert configuration value at 'S:Mode' to type 'u8'.");
    Ok(())
}

#[test]
fn collections_at_the_root() -> Result<()> {
    let c = config(&[("10", "ten"), ("2", "two"), ("0", "zero")]);
    assert_eq!(c.get_as::<Vec<String>>()?.unwrap(), ["zero", "two", "ten"]);
    let m: BTreeMap<u32, String> = c.get_as()?.unwrap();
    assert_eq!(m.keys().copied().collect::<Vec<_>>(), [0, 2, 10]);
    Ok(())
}

#[derive(Debug, Deserialize, PartialEq)]
struct Strict {
    required: String,
    optional: Option<u8>,
    #[serde(default)]
    defaulted: u8,
}

#[test]
fn deserialize_without_defaults() -> Result<()> {
    let s: Strict = config(&[("Required", "r")]).deserialize()?;
    assert_eq!(s, Strict { required: "r".into(), optional: None, defaulted: 0 });
    let err = config(&[("Optional", "1")]).deserialize::<Strict>().unwrap_err();
    assert!(err.message().contains("missing field `required`"), "{}", err.message());
    Ok(())
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
enum Transport {
    #[default]
    None,
    Tcp {
        port: u16,
    },
    Pipe(String),
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct WithTransport {
    transport: Transport,
}

#[test]
fn data_carrying_enums() -> Result<()> {
    let t: WithTransport = config(&[("Transport:Tcp:Port", "9000")]).get_as()?.unwrap();
    assert_eq!(t.transport, Transport::Tcp { port: 9000 });
    let t: WithTransport = config(&[("Transport:pipe", "/tmp/s")]).get_as()?.unwrap();
    assert_eq!(t.transport, Transport::Pipe("/tmp/s".into()));
    let mut t = WithTransport { transport: Transport::Tcp { port: 1 } };
    config(&[("Other", "x")]).bind(&mut t)?;
    assert_eq!(t.transport, Transport::Tcp { port: 1 }, "existing variant survives a bind that does not touch it");
    Ok(())
}

#[test]
fn values_containing_secrets_are_not_in_messages() {
    let err = config(&[("Port", "hunter2")]).get_as::<Endpoint>().unwrap_err();
    assert!(!err.message().contains("hunter2"));
}

#[derive(Default, Debug, PartialEq, Serialize, Deserialize)]
struct Fixed {
    pair: (u16, u16),
    arr: [u8; 3],
    #[serde(default)]
    list: Vec<u8>,
}

#[test]
fn tuples_and_arrays_are_overlaid_by_index() -> Result<()> {
    let config = ConfigurationBuilder::new()
        .add_in_memory_collection([("O:Pair:0", "5"), ("O:Pair:1", "6"), ("O:Arr:1", "8"), ("O:List:0", "1")])
        .build()?;
    let mut value = Fixed { pair: (1, 2), arr: [1, 2, 3], list: vec![9] };
    config.get_section("O").bind(&mut value)?;
    assert_eq!(value, Fixed { pair: (5, 6), arr: [1, 8, 3], list: vec![9, 1] });
    assert_eq!(config.get_section("O").get_as::<Fixed>()?.unwrap().arr, [0, 8, 0]);

    let strict = BinderOptions::new().error_on_unknown_configuration(true);
    let bad = ConfigurationBuilder::new().add_in_memory_collection([("O:Arr:3", "1")]).build()?;
    assert!(bad.get_section("O").get_as::<Fixed>()?.unwrap().arr == [0, 0, 0]);
    let err = bad.get_section("O").get_as_with::<Fixed>(strict).unwrap_err();
    assert!(err.message().contains("'3'"), "{err}");
    Ok(())
}

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WithSkipped {
    port: u16,
    #[serde(skip_deserializing)]
    computed: u32,
}

#[test]
fn skip_deserializing_fields_are_not_handed_back() -> Result<()> {
    let config = ConfigurationBuilder::new().add_in_memory_collection([("S:Port", "1")]).build()?;
    let value: WithSkipped = config.get_section("S").get_as()?.unwrap();
    assert_eq!((value.port, value.computed), (1, 0));
    Ok(())
}

#[derive(Default, Debug, Serialize, Deserialize)]
struct WithAlias {
    #[serde(alias = "legacy_port")]
    port: u16,
}

#[test]
fn aliases_work_without_a_base_and_explain_themselves_with_one() -> Result<()> {
    let config = ConfigurationBuilder::new().add_in_memory_collection([("A:LegacyPort", "5")]).build()?;
    assert_eq!(config.get_section("A").deserialize::<WithAlias>()?.port, 5);
    let err = config.get_section("A").get_as::<WithAlias>().unwrap_err();
    assert!(err.message().contains("#[serde(alias)]"), "{err}");
    Ok(())
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Wrapped(u16);

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Nullables {
    number: Option<u16>,
    ratio: Option<f64>,
    flag: Option<bool>,
    letter: Option<char>,
    mode: Option<Mode>,
    transport: Option<Transport>,
    wrapped: Option<Wrapped>,
    address: Option<std::net::IpAddr>,
    text: Option<String>,
    list: Option<Vec<u16>>,
    endpoint: Option<Endpoint>,
    last: u8,
}

const EMPTY_NULLABLES: [(&str, &str); 12] = [
    ("Number", ""),
    ("Ratio", ""),
    ("Flag", ""),
    ("Letter", ""),
    ("Mode", ""),
    ("Transport", ""),
    ("Wrapped", ""),
    ("Address", ""),
    ("Text", ""),
    ("List", ""),
    ("Endpoint", ""),
    ("Last", "9"),
];

/// `Nullable<T>` binds from an empty string as null, while a `string` and
/// an array (`[]` in JSON) are empty, not null.
#[test]
fn empty_values_bind_options_as_none() -> Result<()> {
    let expected = || Nullables { text: Some(String::new()), list: Some(vec![]), last: 9, ..Default::default() };
    let c = config(&EMPTY_NULLABLES);
    assert_eq!(c.get_as::<Nullables>()?.unwrap(), expected());
    assert_eq!(c.deserialize::<Nullables>()?, expected());
    Ok(())
}

#[test]
fn empty_values_clear_existing_options() -> Result<()> {
    let mut o = Nullables {
        number: Some(1),
        ratio: Some(1.0),
        flag: Some(true),
        letter: Some('x'),
        mode: Some(Mode::Fast),
        transport: Some(Transport::Tcp { port: 1 }),
        wrapped: Some(Wrapped(1)),
        address: Some([127, 0, 0, 1].into()),
        text: Some("x".into()),
        list: Some(vec![1]),
        endpoint: Some(Endpoint { host: "old".into(), port: 1 }),
        last: 1,
    };
    config(&EMPTY_NULLABLES).bind(&mut o)?;
    let expected = Nullables { text: Some(String::new()), list: Some(vec![1]), last: 9, ..Default::default() };
    assert_eq!(o, expected);
    Ok(())
}

#[test]
fn empty_options_in_collections_and_get_value() -> Result<()> {
    let c = config(&[("0", "1"), ("1", ""), ("2", "3"), ("3", "")]);
    assert_eq!(c.get_as::<Vec<Option<u16>>>()?.unwrap(), [Some(1), None, Some(3), None]);
    let m: BTreeMap<String, Option<bool>> = config(&[("a", ""), ("b", "true")]).get_as()?.unwrap();
    assert_eq!(m, BTreeMap::from([("a".into(), None), ("b".into(), Some(true))]));

    let c = config(&[("Empty", ""), ("Blank", " ")]);
    assert_eq!(c.get_value::<Option<u16>>("Empty")?, Some(None));
    assert_eq!(c.get_value::<Option<String>>("Empty")?, Some(Some(String::new())));
    assert_eq!(c.get_section("Empty").get_as::<Option<u16>>()?, Some(None));
    assert!(c.get_value::<Option<u16>>("Blank").is_err());
    Ok(())
}

#[test]
fn empty_values_still_fail_for_required_values() {
    let err = config(&[("Number", ""), ("Last", "")]).get_as::<Nullables>().unwrap_err();
    assert_eq!(err.message(), "Failed to convert configuration value at 'Last' to type 'u8'.");
    let err = config(&[("Number", "x")]).get_as::<Nullables>().unwrap_err();
    assert_eq!(err.message(), "Failed to convert configuration value at 'Number' to type 'u16'.");
    assert!(config(&[("Port", "")]).get_value::<u16>("Port").is_err());
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Secret {
    host: String,
    #[serde(skip_serializing)]
    password: String,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Existing {
    timeout: Option<std::time::Duration>,
    pair: Option<(u8, u8)>,
    transport: Option<Transport>,
    secret: Option<Secret>,
    secrets: Option<Vec<Secret>>,
    limits: Option<BTreeMap<String, u8>>,
}

#[test]
fn empty_values_and_structured_content() -> Result<()> {
    let limits = || Some(BTreeMap::from([("a".to_owned(), 1)]));
    let mut o = Existing {
        timeout: Some(std::time::Duration::from_secs(30)),
        pair: Some((1, 2)),
        transport: Some(Transport::Pipe("p".into())),
        secret: Some(Secret { host: "h".into(), password: "p".into() }),
        secrets: None,
        limits: limits(),
    };
    let empty = [("Timeout", ""), ("Pair", ""), ("Transport", ""), ("Secret", ""), ("Limits", "")];
    config(&empty).bind(&mut o)?;
    assert_eq!(o, Existing { limits: limits(), ..Default::default() });
    Ok(())
}

/// Existing items that cannot be read back are an error, not a reason to
/// replace them with `None`.
#[test]
fn other_failures_under_an_empty_value_stay_errors() {
    let secrets = || Some(vec![Secret { host: "h".into(), password: "p".into() }]);
    let mut o = Existing { secrets: secrets(), ..Default::default() };
    let err = config(&[("Secrets", "")]).bind(&mut o).unwrap_err();
    assert!(err.message().contains("missing field `password`"), "{}", err.message());
    assert_eq!(o.secrets, secrets());
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
enum Tagged {
    File { path: String },
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct WithTagged {
    sink: Option<Tagged>,
    endpoint: Option<Endpoint>,
}

#[test]
fn empty_values_clear_tagged_enums_but_not_configured_keys() -> Result<()> {
    let mut o = WithTagged { sink: Some(Tagged::File { path: "a".into() }), endpoint: None };
    config(&[("Sink", ""), ("Endpoint", ""), ("Endpoint:Host", "h")]).bind(&mut o)?;
    assert_eq!(o, WithTagged { sink: None, endpoint: Some(Endpoint { host: "h".into(), port: 0 }) });
    Ok(())
}
