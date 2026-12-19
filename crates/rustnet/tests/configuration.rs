//! The configuration stack through the umbrella crate and its prelude.

use rustnet::microsoft::extensions::configuration::{
    BinderOptions, EnvironmentVariablesConfigurationSource, JsonStreamConfigurationSource,
};
use rustnet::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Logging {
    level: String,
    #[serde(default)]
    sinks: Vec<String>,
}

#[test]
fn layered_providers_bind_through_the_prelude() -> Result<()> {
    let json = r#"{ "Logging": { "Level": "Info", "Sinks": ["console"] } }"#;
    let mut builder = ConfigurationBuilder::new();
    builder
        .add(JsonStreamConfigurationSource::new(json.as_bytes()))
        .add(EnvironmentVariablesConfigurationSource::from_variables(
            Some("APP_"),
            [("APP_LOGGING__SINKS__1", "file"), ("OTHER", "x")],
        ))
        .add_command_line(["--Logging:Level=Debug"]);
    let config = builder.build()?;

    let logging: Logging = config.get_section("Logging").get_as()?.unwrap_or_default();
    assert_eq!(logging, Logging { level: "Debug".into(), sinks: vec!["console".into(), "file".into()] });
    assert!(config.get("OTHER").is_none());

    let strict = BinderOptions::new().error_on_unknown_configuration(true);
    assert!(config.get_section("Logging").get_as_with::<Logging>(strict).is_ok());
    Ok(())
}

#[test]
fn options_bind_to_the_registered_configuration() -> Result<()> {
    let config = ConfigurationBuilder::new().add_in_memory_collection([("Logging:Level", "Warn")]).build()?;
    let mut services = ServiceCollection::new();
    services.add_singleton_instance::<dyn IConfiguration>(config.clone());
    services.add_options::<Logging>().bind_configuration("Logging");
    services.configure_named_from::<Logging>("copy", config.get_section("Logging"));
    let provider = services.build_service_provider()?;

    let monitor: Arc<dyn IOptionsMonitor<Logging>> = provider.get_required_service()?;
    assert_eq!(monitor.current_value()?.level, "Warn");
    assert_eq!(monitor.get("copy")?.level, "Warn");

    config.set("Logging:Level", Some("Error"))?;
    config.reload()?;
    assert_eq!(monitor.current_value()?.level, "Error");
    assert_eq!(monitor.get("copy")?.level, "Error");
    Ok(())
}
