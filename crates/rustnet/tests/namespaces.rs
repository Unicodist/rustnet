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

#[test]
fn system_numerics_formatting_and_conversion() -> rustnet::system::Result<()> {
    use rustnet::system::globalization::{NumberFormatInfo, NumberStyles};

    assert_eq!(1234.5678.to_string_format("N2")?, "1,234.57");
    assert_eq!(255u8.to_string_format("X4")?, "00FF");
    assert_eq!(i32::parse_styles("(1,000)", NumberStyles::NUMBER | NumberStyles::ALLOW_PARENTHESES)?, -1000);
    assert_eq!(f64::try_parse("1e3"), Some(1000.0));

    let mut nfi = NumberFormatInfo::new();
    nfi.set_number_decimal_separator(",")?;
    nfi.set_number_group_separator(".");
    assert_eq!(1234.5.to_string_format_provider("N1", Some(&nfi))?, "1.234,5");

    assert_eq!(Math::round_digits_mode(2.5, 0, MidpointRounding::AwayFromZero), 3.0);
    assert_eq!(Math::clamp(15, 0, 10)?, 10);
    assert!(Math::abs(i32::MIN).is_err());

    assert_eq!(Convert::to_int32("  42 ")?, 42);
    assert_eq!(Convert::to_base64_string(b"rustnet"), "cnVzdG5ldA==");
    assert_eq!(Convert::to_string_base(255, 2)?, "11111111");
    Ok(())
}

#[test]
fn time_zones_and_offsets() -> rustnet::system::Result<()> {
    let tokyo = TimeZoneInfo::create_custom_time_zone("Tokyo", TimeSpan::from_hours(9.0)?, "(UTC+09:00) Tokyo", "JST")?;
    let noon = DateTimeOffset::new_ymd_hms(2026, 6, 1, 12, 0, 0, TimeSpan::ZERO)?;
    let in_tokyo = TimeZoneInfo::convert_time(noon, &tokyo);
    assert_eq!(in_tokyo.to_string_format("yyyy-MM-dd HH:mm zzz")?, "2026-06-01 21:00 +09:00");
    assert_eq!(in_tokyo, noon);
    let _: Vec<rustnet::system::AdjustmentRule> = TimeZoneInfo::utc().get_adjustment_rules();
    let _ = rustnet::system::TransitionTime::create_fixed_date_rule(DateTime::new(1, 1, 1)?, 3, 1)?;
    fn offset<T: rustnet::system::ZonedTime>(zone: &TimeZoneInfo, time: T) -> TimeSpan {
        zone.get_utc_offset(time)
    }
    assert_eq!(offset(&tokyo, DateTime::utc_now()), TimeSpan::from_hours(9.0)?);
    Ok(())
}

#[test]
fn dates_times_and_exact_parsing() -> rustnet::system::Result<()> {
    use rustnet::system::globalization::DateTimeStyles;
    let date = DateOnly::parse_exact("07.03.2026", "dd.MM.yyyy")?;
    let time = TimeOnly::parse("2:05 PM")?;
    let stamp = date.to_date_time(time);
    assert_eq!(stamp, DateTime::parse_exact("2026-03-07 14:05", "yyyy-MM-dd HH:mm")?);
    assert_eq!(stamp.deconstruct(), (date, time));
    let utc = DateTime::parse_styles("2026-03-07T14:05:00Z", DateTimeStyles::ROUNDTRIP_KIND)?;
    assert_eq!(utc.kind(), DateTimeKind::Utc);
    let offset = DateTimeOffset::parse_exact("2026-03-07 14:05 -08:00", "yyyy-MM-dd HH:mm zzz")?;
    assert_eq!(offset.deconstruct(), (date, time, TimeSpan::from_hours(-8.0)?));
    Ok(())
}

#[test]
fn random_lazy_and_version() -> rustnet::system::Result<()> {
    use rustnet::system::{Lazy, Random, Version};
    assert_eq!(Random::with_seed(42).next_max(100)?, 66);
    let roll = Random::shared().next_min_max(1, 7)?;
    assert!((1..7).contains(&roll));
    let big: u64 = Random::shared().next_integer_max(u64::MAX)?;
    assert!(big < u64::MAX);
    let lazy = Lazy::new(|| Version::parse("1.2.3"));
    assert!(lazy.value().as_ref().is_ok_and(|v| *v > Version::new(1, 2).unwrap()));
    Ok(())
}

#[test]
fn environment() -> rustnet::system::Result<()> {
    use rustnet::system::{Environment, EnvironmentVariableTarget, OperatingSystem, PlatformID, SpecialFolder};
    Environment::set_environment_variable("RUSTNET_NAMESPACES_TEST", Some("1"))?;
    assert_eq!(
        Environment::get_environment_variable_with_target(
            "RUSTNET_NAMESPACES_TEST",
            EnvironmentVariableTarget::Process
        )
        .as_deref(),
        Some("1")
    );
    let expected = if OperatingSystem::is_windows() { PlatformID::Win32NT } else { PlatformID::Unix };
    assert_eq!(Environment::os_version().platform(), expected);
    assert_eq!(SpecialFolder::MyDocuments, SpecialFolder::Personal);
    Ok(())
}

#[test]
fn decimals() -> rustnet::system::Result<()> {
    const PRICE: Decimal = decimal!(19.99);
    let total = PRICE * 3;
    assert_eq!(string_format!("{0:C} / {1}", total, decimal!(1.50))?, "¤59.97 / 1.50");
    assert_eq!(Math::round_digits(total / 7, 2), decimal!(8.57));
    assert_eq!(Convert::to_decimal("1,000.5")?, decimal!(1000.5));
    #[cfg(feature = "linq")]
    assert_eq!([PRICE, decimal!(20.01)].iter().average_by(|x| *x)?, 20);
    Ok(())
}

#[cfg(feature = "numerics")]
#[test]
fn big_integers() -> rustnet::system::Result<()> {
    use rustnet::system::numerics::{BigInteger, INumberBase};
    // The formatting and parsing traits of the prelude apply to it too.
    let value = BigInteger::parse("36893488147419103232")?;
    assert_eq!(value, BigInteger::new(2).pow(65)?);
    assert_eq!(value.to_string_format("N0")?, "36,893,488,147,419,103,232");
    assert_eq!(string_format!("{0:X}", value + 10)?, "2000000000000000A");
    fn hex<T: INumberBase>(s: &str) -> rustnet::system::Result<T> {
        T::parse_styles(s, rustnet::system::globalization::NumberStyles::HEX_NUMBER)
    }
    assert_eq!(hex::<BigInteger>("0FF")?, hex::<i32>("0FF")?);
    Ok(())
}

#[cfg(feature = "regex")]
#[test]
fn regular_expressions() -> rustnet::system::Result<()> {
    use rustnet::system::text::regular_expressions::{Regex, RegexOptions};
    let regex = Regex::with_options(r"(?<key>\w+)\s*=\s*(?<value>.*)", RegexOptions::IGNORE_CASE)?;
    let m = regex.match_("Name = rustnet")?;
    assert_eq!(m.groups()["value"].value(), "rustnet");
    assert_eq!(regex.replace("a=1", "${value}=${key}")?, "1=a");
    Ok(())
}

#[cfg(feature = "uri")]
#[test]
fn uri() -> rustnet::system::Result<()> {
    use rustnet::system::{Uri, UriBuilder, UriKind};
    let base = Uri::new("https://Example.com/docs/guide/")?;
    let page = Uri::with_base(&base, "../api/index.html?v=2")?;
    assert_eq!(page.absolute_uri()?, "https://example.com/docs/api/index.html?v=2");
    assert!(base.is_base_of(&Uri::with_kind("intro.html", UriKind::Relative)?));
    let mut builder = UriBuilder::with_uri(&page)?;
    builder.set_fragment("top");
    assert_eq!(builder.uri()?.to_string(), "https://example.com/docs/api/index.html?v=2#top");
    Ok(())
}

#[cfg(feature = "http")]
#[test]
fn system_net_http_namespace() -> rustnet::system::Result<()> {
    use rustnet::system::net::HttpStatusCode;
    use rustnet::system::net::http::headers::MediaTypeHeaderValue;
    use rustnet::system::net::http::{HttpMethod, HttpRequestMessage, HttpResponseMessage, StringContent};

    let mut request = HttpRequestMessage::with_uri(HttpMethod::PUT, "https://example.com/a")?;
    request.content = Some(StringContent::new("x").into());
    assert_eq!(MediaTypeHeaderValue::parse("text/plain")?.media_type(), "text/plain");
    assert!(HttpResponseMessage::with_status(HttpStatusCode::CREATED).is_success_status_code());

    use rustnet::system::net::http::{HttpClient, SocketsHttpHandler};
    use rustnet::system::net::security::SslPolicyErrors;
    use rustnet::system::net::{DecompressionMethods, IWebProxy, WebProxy};
    let mut handler = SocketsHttpHandler::new();
    handler.set_automatic_decompression(DecompressionMethods::ALL);
    handler.ssl_options().remote_certificate_validation_callback =
        Some(std::sync::Arc::new(|c| c.ssl_policy_errors == SslPolicyErrors::NONE));
    let proxy = WebProxy::new(rustnet::system::Uri::new("http://proxy.local:3128")?);
    assert!(!proxy.is_bypassed(&rustnet::system::Uri::new("https://example.com/")?));
    let _client = HttpClient::with_handler(handler);
    Ok(())
}

#[cfg(feature = "http")]
#[test]
fn system_net_cookies() -> rustnet::system::Result<()> {
    use rustnet::system::Uri;
    use rustnet::system::net::{Cookie, CookieCollection, CookieContainer};

    let site = Uri::new("https://example.com/")?;
    let container = CookieContainer::new();
    container.add_with_uri(&site, Cookie::new("a", "1")?)?;
    let cookies: CookieCollection = container.get_cookies(&site)?;
    assert_eq!(cookies[0].to_string(), "a=1");
    Ok(())
}

#[cfg(feature = "http-json")]
#[test]
fn system_net_http_json() -> rustnet::system::Result<()> {
    use rustnet::system::net::http::HttpContent;
    use rustnet::system::net::http::json::JsonContent;

    let content: HttpContent = JsonContent::create(&[1, 2])?.into();
    assert_eq!(content.headers.content_length(), Some(5));
    Ok(())
}

#[cfg(feature = "http-client-factory")]
#[test]
fn microsoft_extensions_http() -> rustnet::system::Result<()> {
    use rustnet::microsoft::extensions::dependency_injection::Injectable;
    use rustnet::prelude::*;
    use rustnet::system::net::http::HttpClient;
    use std::sync::Arc;

    #[derive(Injectable)]
    struct Api {
        http: Arc<HttpClient>,
    }

    let mut services = ServiceCollection::new();
    services.add_http_client_typed_with::<Api>(|client| client.set_base_address(Some("https://example.com/".parse()?)));
    let provider = services.build_service_provider()?;
    let api = provider.get_required_service::<Api>()?;
    assert_eq!(api.http.base_address().unwrap().to_string(), "https://example.com/");
    let factory = provider.get_required_service::<dyn rustnet::system::net::http::IHttpClientFactory>()?;
    assert!(Arc::ptr_eq(factory.create_client("Api")?.handler(), api.http.handler()));
    Ok(())
}

#[cfg(feature = "efcore-in-memory")]
#[tokio::test]
async fn microsoft_entity_framework_core() -> rustnet::system::Result<()> {
    use rustnet::microsoft::entity_framework_core::{
        DbContext, DbContextOptionsBuilder, DbSet, Entity, InMemoryDbContextOptionsExtensions, PropertyValue,
    };

    // The derives find the crate through `rustnet`.
    #[derive(Debug, Default, PartialEq, PropertyValue)]
    enum Kind {
        #[default]
        Private,
        Public,
    }

    #[derive(Entity, Default)]
    struct Blog {
        id: i32,
        url: String,
        kind: Kind,
    }

    #[derive(DbContext)]
    struct BloggingContext {
        context: DbContext,
        blogs: DbSet<Blog>,
    }

    let options = DbContextOptionsBuilder::new().use_in_memory_database("namespaces").options();
    let db = BloggingContext::new(options)?;
    db.blogs.add(Blog { url: "a".into(), kind: Kind::Public, ..Default::default() })?;
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(db.blogs.where_(|b| b.kind.eq(Kind::Public)).count_async().await?, 1);
    assert_eq!(db.blogs.find_async(1).await?.unwrap().read().url, "a");
    Ok(())
}

#[cfg(feature = "efcore-sqlite")]
#[tokio::test]
async fn microsoft_entity_framework_core_sqlite() -> rustnet::system::Result<()> {
    use rustnet::microsoft::entity_framework_core::{
        DbContext, DbContextOptionsBuilder, DbSet, Entity, RelationalDatabaseFacadeExtensions,
        RelationalQueryableExtensions, SqliteDbContextOptionsExtensions, sql,
    };

    #[derive(Entity, Default)]
    struct Blog {
        id: i32,
        url: String,
    }

    #[derive(DbContext)]
    struct BloggingContext {
        context: DbContext,
        blogs: DbSet<Blog>,
    }

    let connection = "Data Source=namespaces;Mode=Memory;Cache=Shared";
    let options = DbContextOptionsBuilder::new().use_sqlite(connection).options();
    let db = BloggingContext::new(options)?;
    db.database().open_connection_async().await?;
    assert!(db.database().ensure_created_async().await?);
    db.blogs.add(Blog { url: "a".into(), ..Default::default() })?;
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(db.blogs.find_async(1).await?.unwrap().read().url, "a");
    let url = "a";
    assert_eq!(db.blogs.from_sql(sql!("SELECT * FROM blogs WHERE url = {url}")).count_async().await?, 1);
    Ok(())
}

#[cfg(feature = "file-providers")]
#[test]
fn microsoft_extensions_file_providers() {
    use rustnet::microsoft::extensions::file_providers::{IFileProvider, NullFileProvider};

    assert!(!NullFileProvider.get_file_info("a.txt").exists());
}

#[cfg(feature = "health-checks")]
#[test]
fn microsoft_extensions_diagnostics_health_checks() -> rustnet::system::Result<()> {
    use rustnet::microsoft::extensions::diagnostics::health_checks::HealthCheckService;
    use rustnet::prelude::*;

    let mut services = ServiceCollection::new();
    services.add_health_checks().add_check("self", HealthCheckResult::healthy);
    let provider = services.build_service_provider()?;
    let service = provider.get_required_service::<dyn HealthCheckService>()?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    assert_eq!(runtime.block_on(service.check_health_async())?.status(), HealthStatus::Healthy);
    Ok(())
}

#[cfg(feature = "aspnetcore")]
#[test]
fn microsoft_asp_net_core_static_files_and_health_checks() -> rustnet::system::Result<()> {
    use rustnet::microsoft::asp_net_core::diagnostics::health_checks::HealthCheckOptions;
    use rustnet::microsoft::asp_net_core::static_files::StaticFileOptions;
    use rustnet::prelude::*;

    let mut builder = WebApplication::create_builder();
    builder.services.add_health_checks();
    let app = builder.build()?;
    app.use_default_files().use_static_files().use_static_files_with(StaticFileOptions::default());
    app.map_health_checks("/healthz");
    app.map_health_checks_with("/ready", HealthCheckOptions::default());
    app.map_fallback_to_file("index.html");
    assert!(app.environment().web_root_path().is_none());
    Ok(())
}

#[cfg(feature = "aspnetcore")]
#[test]
fn microsoft_asp_net_core_authentication_cookies() -> rustnet::system::Result<()> {
    use rustnet::microsoft::asp_net_core::authentication::cookies::CookieAuthenticationOptions;
    use rustnet::microsoft::asp_net_core::cookie_policy::HttpOnlyPolicy;
    use rustnet::prelude::*;

    let mut builder = WebApplication::create_builder();
    builder.services.add_data_protection().use_ephemeral_data_protection_provider();
    builder.authentication().add_cookie_with(|options: &mut CookieAuthenticationOptions| {
        options.login_path = "/login".into();
    });
    builder.services.add_authorization();
    builder.services.add_cookie_policy(|options| options.http_only = HttpOnlyPolicy::Always);
    let app = builder.build()?;
    app.use_cookie_policy();
    app.map_get("/me", || "me").require_authorization().allow_cookie_redirect();
    app.map_post("/logout", |context: HttpContext| async move { context.sign_out_async().await });
    Ok(())
}

#[cfg(feature = "aspnetcore-response-compression")]
#[test]
fn microsoft_asp_net_core_response_compression() -> rustnet::system::Result<()> {
    use rustnet::microsoft::asp_net_core::response_compression::{BrotliCompressionProviderOptions, CompressionLevel};
    use rustnet::prelude::*;

    let mut builder = WebApplication::create_builder();
    builder.services.add_response_compression_with(|options| options.enable_for_https = true);
    builder.services.configure::<BrotliCompressionProviderOptions>(|options| options.level = CompressionLevel::Optimal);
    let app = builder.build()?;
    app.use_response_compression().use_static_files();
    Ok(())
}

/// Without a server: nothing connects before it has to.
#[cfg(feature = "efcore-postgresql")]
#[tokio::test]
async fn npgsql_entity_framework_core_postgresql() -> rustnet::system::Result<()> {
    use rustnet::microsoft::entity_framework_core::{
        DbContext, DbContextOptionsBuilder, DbSet, Entity, NpgsqlDbContextOptionsExtensions,
        RelationalDatabaseFacadeExtensions,
    };

    #[derive(Entity, Default)]
    struct Product {
        id: i32,
        #[precision(18, 2)]
        price: rustnet::system::Decimal,
    }

    #[derive(DbContext)]
    struct ShopContext {
        context: DbContext,
        products: DbSet<Product>,
    }

    let options = DbContextOptionsBuilder::new().use_npgsql("Host=localhost;Database=shop;Username=app").options();
    let db = ShopContext::new(options)?;
    assert!(db.database().generate_create_script()?.contains("\"price\" numeric(18,2) NOT NULL"));
    let query = db.products.where_(|p| p.price.gt(9)).to_query_string()?;
    assert!(query.contains("FROM \"products\""));
    Ok(())
}

#[cfg(feature = "aspnetcore-mvc-testing")]
#[tokio::test]
async fn microsoft_asp_net_core_mvc_testing() -> rustnet::system::Result<()> {
    use rustnet::microsoft::asp_net_core::builder::{IEndpointRouteBuilder, WebApplication};
    use rustnet::microsoft::asp_net_core::mvc::testing::WebApplicationFactory;
    use rustnet::microsoft::asp_net_core::test_host::{HostBuilderTestServerExtensions, WebHostBuilderExtensions};

    let mut builder = WebApplication::create_builder();
    builder.web_host().use_test_server();
    let app = builder.build()?;
    app.map_get("/", || "server");
    app.start_async().await?;
    assert_eq!(app.get_test_client()?.get_string_async("/").await?, "server");
    app.stop_async().await?;

    let factory = WebApplicationFactory::new(|| {
        let app = WebApplication::create()?;
        app.map_get("/", || "factory");
        app.run()
    });
    assert_eq!(factory.create_client()?.get_string_async("/").await?, "factory");
    factory.dispose_async().await
}
