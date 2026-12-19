//! Logging the .NET way: `services.AddLogging(...)`, `ILogger<T>` injected
//! into a service, structured message templates, scopes, and levels and
//! console options read from the `Logging` section of `appsettings.json`.
//!
//! ```csharp
//! services.AddLogging(logging => logging
//!     .AddConfiguration(config.GetSection("Logging"))
//!     .AddSimpleConsole(o => o.TimestampFormat = "HH:mm:ss "));
//! ```
//!
//! Run with `cargo run --example logging --features logging-console`.

use rustnet::microsoft::extensions::logging::*;
use rustnet::prelude::*;

#[derive(Injectable)]
struct OrderService {
    logger: Logger<OrderService>,
}

#[logger_message(event_id = 1001, level = LogLevel::Information, message = "Placed order {OrderId} for {Customer} ({Total:C})")]
fn order_placed(logger: &Logger<OrderService>, order_id: u64, customer: &str, total: f64);

impl OrderService {
    fn place(&self, order_id: u64, customer: &str, total: f64) -> rustnet::system::Result<()> {
        let _scope = begin_scope!(self.logger, "Order {OrderId}", order_id);
        log_debug!(self.logger, "Validating {ItemCount} items", 3);
        if total <= 0.0 {
            let error = Exception::argument("total", "Total must be positive.");
            log_error!(self.logger, exception = &error, event_id = 1002, "Rejected order {OrderId}", order_id);
            return Err(error);
        }
        order_placed(&self.logger, order_id, customer, total);
        Ok(())
    }
}

const APPSETTINGS: &str = r#"{
  "Logging": {
    "LogLevel": { "Default": "Debug", "Noisy": "Warning" },
    "Console": { "FormatterOptions": { "IncludeScopes": true } }
  }
}"#;

fn main() -> rustnet::system::Result<()> {
    // An app would use `.add_json_file_with("appsettings.json", true, true)`.
    let config = ConfigurationBuilder::new().add_json_stream(APPSETTINGS.as_bytes())?.build()?;

    let mut services = ServiceCollection::new();
    services
        .add_logging(|logging| {
            logging
                .add_configuration(config.get_section("Logging"))
                .add_simple_console(|o| o.timestamp_format = Some("HH:mm:ss ".into()))
        })
        .add_singleton::<OrderService, OrderService>();

    let provider = services.build_service_provider_with_options(ServiceProviderOptions::STRICT)?;
    let orders = provider.get_required_service::<OrderService>()?;
    orders.place(42, "Ann", 129.95)?;
    let _ = orders.place(43, "Bo", 0.0);

    let factory = provider.get_required_service::<dyn ILoggerFactory>()?;
    let noisy = factory.create_logger("Noisy.Component");
    log_information!(noisy, "This is filtered out");
    log_warning!(noisy, "Disk {Drive} is {Percent:P0} full", "C:", 0.93);
    Ok(())
}
