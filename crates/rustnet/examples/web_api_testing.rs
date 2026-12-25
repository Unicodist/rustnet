//! Integration tests of a web API, in memory: `cargo test -p rustnet
//! --example web_api_testing --features aspnetcore-mvc-testing`. The tests
//! are at the end; an application would have them in `src/main.rs` too.

use rustnet::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Quote {
    currency: String,
    rate: f64,
}

/// Asks a bank, which a test can't do.
trait IExchangeRates: Send + Sync {
    fn rate(&self, currency: &str) -> Option<f64>;
}

#[derive(Injectable)]
#[injectable(implements(dyn IExchangeRates))]
struct BankExchangeRates;

impl IExchangeRates for BankExchangeRates {
    fn rate(&self, currency: &str) -> Option<f64> {
        (currency == "EUR").then_some(0.9)
    }
}

fn main() -> Result<()> {
    let mut builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    builder.services.add_singleton::<dyn IExchangeRates, BankExchangeRates>();
    let currency = builder.configuration.get("Shop:Currency").unwrap_or_else(|| "EUR".into());
    let app = builder.build()?;

    app.map_get("/", move || {
        let currency = currency.clone();
        async move { Results::redirect(format!("/quotes/{currency}")) }
    });
    app.map_get(
        "/quotes/{currency}",
        async |FromRoute(currency): FromRoute<String>, rates: Arc<dyn IExchangeRates>| match rates.rate(&currency) {
            Some(rate) => Results::ok(Quote { currency, rate }),
            None => Results::not_found(),
        },
    );

    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet::system::net::http::HttpStatusCode;
    use rustnet::system::net::http::json::HttpClientJsonExtensions;
    use std::sync::LazyLock;

    struct FakeExchangeRates;

    impl IExchangeRates for FakeExchangeRates {
        fn rate(&self, currency: &str) -> Option<f64> {
            (currency == "NPR").then_some(140.0)
        }
    }

    /// One application for all tests, like xUnit's `IClassFixture`.
    static FACTORY: LazyLock<WebApplicationFactory> = LazyLock::new(|| {
        WebApplicationFactory::new(main).with_web_host_builder(|builder| {
            builder.use_setting("Shop:Currency", "NPR").configure_test_services(|services| {
                services.add_singleton_factory::<dyn IExchangeRates, _>(|_| Ok(Arc::new(FakeExchangeRates)));
            })
        })
    });

    #[tokio::test]
    async fn quotes_the_configured_currency() -> Result<()> {
        let client = FACTORY.create_client()?;
        let quote: Quote = client.get_from_json_async("/").await?;
        assert_eq!(quote, Quote { currency: "NPR".into(), rate: 140.0 });
        Ok(())
    }

    #[tokio::test]
    async fn an_unknown_currency_is_not_found() -> Result<()> {
        let response = FACTORY.create_client()?.get_async("/quotes/XYZ").await?;
        assert_eq!(response.status_code, HttpStatusCode::NOT_FOUND);
        Ok(())
    }

    #[tokio::test]
    async fn the_real_bank_knows_euros() -> Result<()> {
        let factory = WebApplicationFactory::new(main);
        let quote: Quote = factory.create_client()?.get_from_json_async("/quotes/EUR").await?;
        assert_eq!(quote.rate, 0.9);
        Ok(())
    }
}
