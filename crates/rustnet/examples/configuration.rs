//! Configuration and options, the .NET way: layered providers (JSON file,
//! environment variables, command line) bound to typed options that pick up
//! reloads.
//!
//! ```csharp
//! var config = new ConfigurationBuilder()
//!     .SetBasePath(dir)
//!     .AddJsonFile("appsettings.json", optional: false, reloadOnChange: true)
//!     .AddEnvironmentVariables(prefix: "MYAPP_")
//!     .AddCommandLine(args)
//!     .Build();
//! services.AddSingleton<IConfiguration>(config);
//! services.AddOptions<SmtpOptions>().BindConfiguration("Smtp").ValidateOnStart();
//! ```
//!
//! Run with `cargo run --example configuration -- --Smtp:Port=2525`.

use rustnet::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Default, Serialize, Deserialize)]
struct SmtpOptions {
    host: String,
    port: u16,
    use_tls: bool,
    #[serde(default)]
    recipients: Vec<String>,
}

fn main() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("rustnet-configuration-example-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| Exception::invalid_operation(e.to_string()))?;
    std::fs::write(
        dir.join("appsettings.json"),
        r#"{
            // Comments and trailing commas are allowed, like in .NET.
            "Smtp": { "Host": "smtp.example.com", "Port": 587, "UseTls": true,
                      "Recipients": [ "ops@example.com", "dev@example.com", ] },
            "ConnectionStrings": { "Shop": "Data Source=shop.db" }
        }"#,
    )
    .map_err(|e| Exception::invalid_operation(e.to_string()))?;

    let mut builder = ConfigurationBuilder::new();
    builder
        .set_base_path(&dir)
        .add_json_file_with("appsettings.json", false, true)
        .add_environment_variables_with_prefix("MYAPP_")
        .add_command_line(std::env::args().skip(1));
    let config = builder.build()?;

    println!("Connection string: {:?}", config.get_connection_string("Shop"));
    println!("Debug view:\n{}", config.get_debug_view());

    let mut services = ServiceCollection::new();
    services.add_singleton_instance::<dyn IConfiguration>(config.clone());
    services
        .add_options::<SmtpOptions>()
        .bind_configuration("Smtp")
        .validate_with_message(|o| o.port != 0, "Smtp:Port is required.")
        .validate_on_start();
    let provider = services.build_service_provider()?;

    let monitor: Arc<dyn IOptionsMonitor<SmtpOptions>> = provider.get_required_service()?;
    println!("SMTP options: {:?}", monitor.current_value()?);

    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}
