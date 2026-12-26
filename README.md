# rustnet

A .NET-style base class library for Rust: the types, names and patterns of
.NET (`List<T>`, `Dictionary<TKey, TValue>`, LINQ, `Exception`, `DateTime`,
`Guid`, `StringBuilder`, `IDisposable`) with Rust's performance and safety.

```rust
use rustnet::prelude::*;

fn main() -> rustnet::system::Result<()> {
    let inventory: Dictionary<&str, i32> = dict! { "apples" => 3, "pears" => 0, "plums" => 12 };

    let in_stock = inventory
        .iter()
        .where_(|kv| *kv.1 > 0)
        .order_by(|kv| *kv.0)
        .select(|kv| *kv.0)
        .to_list();
    println!("In stock: {}", string::join(", ", &in_stock));

    // `inventory["kiwis"]` throws KeyNotFoundException in C#; here it's a Result.
    if let Err(ex) = inventory.get(&"kiwis") {
        assert!(ex.is(&ExceptionKind::KeyNotFoundException));
    }

    let due = DateTime::new(2026, 1, 31)?.add_months(1)?; // clamps to Feb 28
    println!("Due {} ({})", due.to_string_format("dddd, MMM d")?, Guid::new_guid());
    Ok(())
}
```

## Command-line tool

`rustnet` works like the `dotnet` CLI, and installs from npm without a Rust
install (it sets up a private toolchain on first use if the machine has none):

```sh
npm install -g @rustnet/cli
rustnet new console -n HelloApp
cd HelloApp
rustnet run
```

See [npm/README.md](npm/README.md) for every command, and
`.github/workflows/release-cli.yml` for building and publishing the packages.

### From source (no npm)

To use rustnet from a clone of this repository, for example in a VS Code
devcontainer, install the CLI with Cargo and point new projects at your
checkout:

```sh
cargo install --path crates/cli --locked      # installs `rustnet`
mkdir -p ~/apps && cd ~/apps                  # outside the repo: it's a Cargo workspace
rustnet new worker -n HelloHost --rustnet-path /workspaces/rustnet
cd HelloHost
rustnet run                                   # Ctrl+C to stop
```

`--rustnet-path` makes the project depend on your local crates instead of
GitHub, so framework changes show up on the next build. The
[getting-started guide](docs/getting-started.md) covers devcontainer setup,
every command, a full example with DI, configuration, options, logging and the
generic host, and installing the VS Code extension.

## VS Code

The extension in [editors/vscode](editors/vscode) runs and debugs rustnet apps
(through CodeLLDB) with the CLI's Rust or inside a Docker or Podman Rust
container.

## Crates

| Crate | .NET namespace | Contents |
|-------|----------------|----------|
| [`rustnet`](crates/rustnet) | all | Umbrella crate laid out by namespace, plus `prelude` |
| [`rustnet-system`](crates/system) | `System`, `System.Text`, `System.Globalization` | `Exception`, `Guid`, `Random`, `Lazy<T>`, `Version`, `Environment`, `OperatingSystem`, `String.Format`/`CompositeFormat`, `DateTime`, `DateTimeOffset`, `DateOnly`, `TimeOnly`, `TimeZoneInfo`, `TimeSpan` (`c`/`g`/`G`/custom formats), `Parse`/`ParseExact` with `DateTimeStyles`/`TimeSpanStyles`, `StringBuilder`, `Encoding`, `IDisposable`, `Decimal` and `decimal!`, `Math`, `Convert`, numeric `ToString(format)`/`Parse`, `NumberStyles`, `NumberFormatInfo`; JSON and configuration support for the value types (features `serde`, on by default, and `json` for `Decimal` in `serde_json`) |
| [`rustnet-collections`](crates/collections) | `System.Collections.Generic`, `System.Collections.ObjectModel` | `List`, `Dictionary`, `SortedDictionary`, `SortedList`, `HashSet`, `SortedSet`, `Queue`, `Stack`, `LinkedList`, `PriorityQueue`, `ReadOnlyCollection`, `ObservableCollection` |
| [`rustnet-collections-immutable`](crates/collections-immutable) | `System.Collections.Immutable` | `ImmutableList`, `ImmutableArray`, `ImmutableDictionary`, `ImmutableSortedDictionary`, `ImmutableHashSet`, `ImmutableSortedSet`, `ImmutableStack`, `ImmutableQueue` (feature `immutable`) |
| [`rustnet-collections-concurrent`](crates/collections-concurrent) | `System.Collections.Concurrent` | `ConcurrentDictionary`, `ConcurrentQueue`, `ConcurrentStack`, `ConcurrentBag`, `BlockingCollection` (feature `concurrent`) |
| [`rustnet-linq`](crates/linq) | `System.Linq` | `IEnumerable` operators, `Enumerable`, `Lookup`, `Grouping` |
| [`rustnet-linq-async`](crates/linq-async) | `System.Linq.AsyncEnumerable` | `IAsyncEnumerable` operators on any `Stream`, async iterators with `yield_return`, `with_cancellation` (feature `linq-async`, on by default) |
| [`rustnet-extensions-dependency-injection-abstractions`](crates/extensions/dependency-injection-abstractions) | `Microsoft.Extensions.DependencyInjection.Abstractions` | `ServiceCollection`, `ServiceDescriptor`, `IServiceProvider`, `Injectable`, `#[derive(Injectable)]` |
| [`rustnet-extensions-dependency-injection`](crates/extensions/dependency-injection) | `Microsoft.Extensions.DependencyInjection` | `ServiceProvider`, scopes, validation |
| [`rustnet-threading`](crates/threading) | `System.Threading`, `System.Threading.Tasks`, `System.Threading.Channels` | `Task`, `ValueTask`, `TaskCompletionSource`, `CancellationToken`, `SemaphoreSlim`, `Timer`, `PeriodicTimer`, `Channel` (feature `threading`) |
| [`rustnet-extensions-primitives`](crates/extensions/primitives) | `Microsoft.Extensions.Primitives` | `IChangeToken`, `ChangeToken::on_change`, `CompositeChangeToken` |
| [`rustnet-extensions-options`](crates/extensions/options) | `Microsoft.Extensions.Options` | `IOptions`, `IOptionsSnapshot`, `IOptionsMonitor`, `services.configure::<T>()`, `OptionsBuilder`, validation |
| [`rustnet-extensions-configuration-abstractions`](crates/extensions/configuration-abstractions) | `Microsoft.Extensions.Configuration.Abstractions` | `IConfiguration`, `IConfigurationSection`, `IConfigurationRoot`, `IConfigurationProvider`, `IConfigurationSource`, `ConfigurationPath` |
| [`rustnet-extensions-configuration`](crates/extensions/configuration) | `Microsoft.Extensions.Configuration` | `ConfigurationBuilder`, `ConfigurationManager`, `ConfigurationRoot`, in-memory and chained providers, `get_debug_view` |
| [`rustnet-extensions-configuration-binder`](crates/extensions/configuration-binder) | `Microsoft.Extensions.Configuration.Binder` | `get_as::<T>()`, `bind`, `get_value::<T>()` via serde |
| [`rustnet-extensions-configuration-json`](crates/extensions/configuration-json) | `Microsoft.Extensions.Configuration.Json` (+ `.FileExtensions`) | `add_json_file` (optional, reload on change), `add_json_stream`, `set_base_path` |
| [`rustnet-extensions-configuration-environment-variables`](crates/extensions/configuration-environment-variables) | `Microsoft.Extensions.Configuration.EnvironmentVariables` | `add_environment_variables(_with_prefix)`, `__` separator, connection-string prefixes |
| [`rustnet-extensions-configuration-command-line`](crates/extensions/configuration-command-line) | `Microsoft.Extensions.Configuration.CommandLine` | `add_command_line`, switch mappings |
| [`rustnet-extensions-options-configuration-extensions`](crates/extensions/options-configuration-extensions) | `Microsoft.Extensions.Options.ConfigurationExtensions` | `bind`, `bind_configuration`, `configure_from`, reload through `IOptionsMonitor` |
| [`rustnet-cli`](crates/cli) | `dotnet` CLI | The `rustnet` command: `new`, `build`, `run`, `test`, `publish`, `pack`, `add package`, `dev-certs https`, and `ef` for migrations, like the tool `dotnet ef` |
| [`rustnet-text-json`](crates/text-json) | `System.Text.Json` | `JsonSerializer`, `JsonSerializerOptions` (naming policies, indentation, number handling, ignore conditions, comments), `JsonDocument`/`JsonElement`, `Utf8JsonReader`, `Utf8JsonWriter`, `JavaScriptEncoder`, streams and, with `threading`, `serialize_async`, `deserialize_async` and `deserialize_async_enumerable`, over serde types and rustnet's collections (feature `text-json`) |
| [`rustnet-uri`](crates/uri) | `System.Uri` (`System.Private.Uri`) | `Uri` (IRI, IDN hosts, IPv4/IPv6, implicit file paths, .NET resolution rules), `UriBuilder`, `UriComponents`, `UriKind` (feature `uri`) |
| [`rustnet-runtime-numerics`](crates/numerics) | `System.Runtime.Numerics` | `BigInteger`: signed integers of any size with .NET's operators, parsing, format strings, `ModPow`, `GreatestCommonDivisor` and byte arrays (feature `numerics`) |
| [`rustnet-text-regular-expressions`](crates/regular-expressions) | `System.Text.RegularExpressions` | `Regex`, `Match`, `Group`, `Capture`, `RegexOptions`, `Replace`, `Split`, match timeouts, with .NET's pattern syntax: named and balancing groups, lookbehind, `RightToLeft`, ... (feature `regex`) |
| [`rustnet-io`](crates/io) | `System.IO` | `File`, `Directory`, `Path`, `FileInfo`/`DirectoryInfo`, `FileStream`, `MemoryStream`, `BufferedStream`, `StreamReader`/`StreamWriter`, `BinaryReader`/`BinaryWriter`; with `threading`, `read_all_text_async`, `read_async`, `read_line_async`, ... |
| [`rustnet-extensions-logging-abstractions`](crates/extensions/logging-abstractions) | `Microsoft.Extensions.Logging.Abstractions` | `ILogger`, `Logger<T>`, `LogLevel`, `EventId`, scopes, `log_information!` and friends, `#[logger_message]` |
| [`rustnet-extensions-logging`](crates/extensions/logging) | `Microsoft.Extensions.Logging` | `LoggerFactory`, filter rules, `services.add_logging(...)` (feature `logging`) |
| [`rustnet-extensions-logging-console`](crates/extensions/logging-console) | `Microsoft.Extensions.Logging.Console` | `add_console()`, simple, systemd and JSON formatters (feature `logging-console`) |
| [`rustnet-extensions-logging-debug`](crates/extensions/logging-debug) | `Microsoft.Extensions.Logging.Debug` | `add_debug()` (feature `logging-debug`) |
| [`rustnet-extensions-logging-log`](crates/extensions/logging-log) | — | Bridges to and from the `log` crate (feature `logging-log`) |
| [`rustnet-extensions-logging-configuration`](crates/extensions/logging-configuration) | `Microsoft.Extensions.Logging.Configuration` | `add_configuration(config.get_section("Logging"))`: levels and provider options from configuration, with reload (feature `logging-configuration`) |
| [`rustnet-extensions-hosting-abstractions`](crates/extensions/hosting-abstractions) | `Microsoft.Extensions.Hosting.Abstractions` | `IHost`, `IHostedService`, `BackgroundService`, `IHostApplicationLifetime`, `IHostEnvironment` |
| [`rustnet-extensions-hosting`](crates/extensions/hosting) | `Microsoft.Extensions.Hosting` | `Host.CreateApplicationBuilder`, `HostBuilder`, `HostOptions`, graceful shutdown on Ctrl+C/SIGTERM (feature `hosting`) |
| [`rustnet-net-http`](crates/net-http) | `System.Net.Http` | `HttpClient`, `SocketsHttpHandler`, `DelegatingHandler`, `HttpContent` types, typed headers, `CookieContainer` (feature `http`) |
| [`rustnet-net-http-json`](crates/net-http-json) | `System.Net.Http.Json` | `get_from_json_async`, `post_as_json_async`, `read_from_json_async`, `JsonContent` over serde types (feature `http-json`) |
| [`rustnet-extensions-http`](crates/extensions/http) | `Microsoft.Extensions.Http` | `IHttpClientFactory`, `add_http_client_named`, typed clients, handler lifetimes, request logging (feature `http-client-factory`) |
| [`rustnet-extensions-file-providers`](crates/extensions/file-providers) | `Microsoft.Extensions.FileProviders.*` | `IFileProvider`, `PhysicalFileProvider`, `CompositeFileProvider` (feature `file-providers`) |
| [`rustnet-extensions-diagnostics-health-checks`](crates/extensions/diagnostics-health-checks) | `Microsoft.Extensions.Diagnostics.HealthChecks` | `add_health_checks`, `IHealthCheck`, `IHealthCheckPublisher` (feature `health-checks`) |
| [`rustnet-entity-framework-core`](crates/entity-framework-core/core) | `Microsoft.EntityFrameworkCore` | `DbContext`, `DbSet`, `#[derive(Entity)]`, `ModelBuilder`, enums and value converters (`has_conversion`), inheritance (`#[base]`, `of_type`, `has_discriminator`), complex types (`#[derive(ComplexType)]`, `#[complex_property]`), owned types (`#[owned]`, `owns_one`, `owns_many`), query filters (`has_query_filter`, `ignore_query_filters`), LINQ queries (`where_`, `order_by`, `select`, `join`, `group_by`, `count_async`, ...), `execute_update_async` and `execute_delete_async`, streaming with `as_async_enumerable`, relationships (`Reference`, `Collection`, `include`, cascade delete), change tracking, `save_changes_async`, `add_db_context`, `IDbContextFactory` (feature `efcore`) |
| [`rustnet-entity-framework-core-in-memory`](crates/entity-framework-core/in-memory) | `Microsoft.EntityFrameworkCore.InMemory` | `use_in_memory_database(name)`, for tests (feature `efcore-in-memory`) |
| [`rustnet-entity-framework-core-relational`](crates/entity-framework-core/relational) | `Microsoft.EntityFrameworkCore.Relational` | What SQL providers share: translating queries to SQL, table creation, migrations (`Migration`, `MigrationBuilder`, `migrate_async`, generated from the model by `rustnet ef`), batched updates, transactions, SQL logging, SQL of your own (`from_sql`, `sql_query`, `execute_sql_async` with `sql!`) (comes with a SQL provider) |
| [`rustnet-entity-framework-core-sqlite`](crates/entity-framework-core/sqlite) | `Microsoft.EntityFrameworkCore.Sqlite` | `use_sqlite("Data Source=app.db")`, `add_sqlite`, `SqliteConnection` with pooling, `SqliteConnectionStringBuilder` (feature `efcore-sqlite`) |
| [`rustnet-entity-framework-core-postgresql`](crates/entity-framework-core/postgresql) | `Npgsql.EntityFrameworkCore.PostgreSQL` | `use_npgsql("Host=localhost;Database=app")`, `add_npgsql`, `Decimal` columns, `NpgsqlConnection` with pooling and TLS, `NpgsqlConnectionStringBuilder`, `PostgresErrorCodes` (feature `efcore-postgresql`) |
| [`rustnet-aspnetcore`](crates/aspnetcore/core) | `Microsoft.AspNetCore.App` | `WebApplication`, `WebApplicationBuilder` (feature `aspnetcore`, with the next thirteen) |
| [`rustnet-aspnetcore-http`](crates/aspnetcore/http) | `Microsoft.AspNetCore.Http` | `HttpContext`, middleware, cookies, `Results`, `ProblemDetails` |
| [`rustnet-aspnetcore-routing`](crates/aspnetcore/routing) | `Microsoft.AspNetCore.Routing` | Route templates and constraints, `map_get` and friends, `map_group`, parameter binding |
| [`rustnet-aspnetcore-mvc`](crates/aspnetcore/mvc) | `Microsoft.AspNetCore.Mvc` | Controllers: `#[api_controller]`, `#[http_get]` and friends, inferred parameter binding, `map_controllers`, action, exception and result filters |
| [`rustnet-aspnetcore-diagnostics`](crates/aspnetcore/diagnostics) | `Microsoft.AspNetCore.Diagnostics` | `use_exception_handler`, `IExceptionHandler`, `use_status_code_pages`, developer exception page |
| [`rustnet-aspnetcore-server-kestrel`](crates/aspnetcore/kestrel) | `Microsoft.AspNetCore.Server.Kestrel` | `KestrelServer`: HTTP/1.1, HTTP/2 and HTTPS, the `Kestrel` configuration section, limits, graceful shutdown |
| [`rustnet-aspnetcore-cors`](crates/aspnetcore/cors) | `Microsoft.AspNetCore.Cors` | `add_cors`, `use_cors`, `require_cors_policy`, `CorsPolicyBuilder` |
| [`rustnet-aspnetcore-static-files`](crates/aspnetcore/static-files) | `Microsoft.AspNetCore.StaticFiles` | `use_static_files`, `use_default_files`, `map_fallback_to_file`, `IWebHostEnvironment`; ETags, conditional requests, ranges, precompressed files |
| [`rustnet-aspnetcore-health-checks`](crates/aspnetcore/health-checks) | `Microsoft.AspNetCore.Diagnostics.HealthChecks` | `map_health_checks`, `HealthCheckOptions` |
| [`rustnet-aspnetcore-authentication`](crates/aspnetcore/authentication) | `Microsoft.AspNetCore.Authentication` | `add_authentication`, schemes and `AuthenticationHandler`, `sign_in_async`, `sign_out_async`, `Results::challenge` and `forbid`, scheme forwarding |
| [`rustnet-aspnetcore-authentication-cookies`](crates/aspnetcore/authentication-cookies) | `Microsoft.AspNetCore.Authentication.Cookies` | `add_cookie()`, `CookieAuthenticationEvents`, `ITicketStore`; cookies can be shared with .NET |
| [`rustnet-aspnetcore-cookie-policy`](crates/aspnetcore/cookie-policy) | `Microsoft.AspNetCore.CookiePolicy` | `use_cookie_policy()`, consent to cookies |
| [`rustnet-aspnetcore-authorization`](crates/aspnetcore/authorization) | `Microsoft.AspNetCore.Authorization` | `require_authorization`, policies, roles, `AuthorizationHandler`, `AuthorizationService` |
| [`rustnet-aspnetcore-data-protection`](crates/aspnetcore/data-protection) | `Microsoft.AspNetCore.DataProtection` | `add_data_protection()`, `IDataProtector`, time-limited data, keys that rotate by themselves and can be shared with .NET |
| [`rustnet-aspnetcore-authentication-jwt-bearer`](crates/aspnetcore/authentication-jwt-bearer) | `Microsoft.AspNetCore.Authentication.JwtBearer` | `add_jwt_bearer()`, `JwtBearerEvents` (feature `aspnetcore-jwt-bearer`, with `rustnet-identity-model`) |
| [`rustnet-identity-model`](crates/identity-model) | `Microsoft.IdentityModel.Tokens`, `.JsonWebTokens` | `JsonWebTokenHandler` creates and validates JWTs; HMAC, RSA and ECDSA keys, JSON Web Keys |
| [`rustnet-aspnetcore-response-compression`](crates/aspnetcore/response-compression) | `Microsoft.AspNetCore.ResponseCompression` | `add_response_compression`, `use_response_compression`, `ICompressionProvider`; Zstandard, Brotli, gzip (feature `aspnetcore-response-compression`) |
| [`rustnet-aspnetcore-test-host`](crates/aspnetcore/test-host) | `Microsoft.AspNetCore.TestHost` | `TestServer`: runs a web application in memory, without a port (feature `aspnetcore-test-host`) |
| [`rustnet-aspnetcore-mvc-testing`](crates/aspnetcore/mvc-testing) | `Microsoft.AspNetCore.Mvc.Testing` | `WebApplicationFactory`: tests a whole application from its `main` function (feature `aspnetcore-mvc-testing`) |
| [`rustnet-security-claims`](crates/security-claims) | `System.Security.Claims` | `ClaimsPrincipal`, `ClaimsIdentity`, `Claim` (with `aspnetcore`) |
| [`rustnet-x509-certificates`](crates/x509-certificates) | `System.Security.Cryptography.X509Certificates` | `X509Certificate2`, `X509CertificateLoader`: certificates and keys from PEM and PKCS#12 files (feature `x509-certificates`) |
| [`rustnet-desktop`](crates/desktop) | (Electron, Photino) | Desktop applications with a web user interface: `DesktopApplication`, `BrowserWindow`, functions that pages call (feature `desktop`; building on Linux needs `libwebkit2gtk-4.1-dev`) |

## Coming from C#

| C# | rustnet |
|----|---------|
| `using System.Linq;` | `use rustnet::prelude::*;` |
| `list.Add(x)` | `list.add(x)` |
| `xs.Where(p).Select(f).ToList()` | `xs.iter().where_(p).select(f).to_list()` |
| `xs.First(p)` | `xs.iter().first_where(p)?` |
| `new List<int> { 1, 2 }` | `list![1, 2]` |
| `new Dictionary<K, V> { [k] = v }` | `dict! { k => v }` |
| `throw new ArgumentNullException(nameof(x))` | `throw!(Exception::argument_null("x"))` |
| `try { … } catch (FormatException e) { … }` | `match f() { Err(e) if e.is(&ExceptionKind::FormatException) => … }` |
| `dict.TryGetValue(k, out var v)` | `if let Some(v) = dict.try_get_value(&k)` |
| `using var conn = Open();` | `let conn = Using::new(open());` |
| `decimal total = 19.99m * 3;` | `let total: Decimal = decimal!(19.99) * 3;` |
| `decimal.Round(total, 2)` | `total.round_digits(2)?` |
| `JsonDocument.Parse(json).RootElement.GetProperty("id").GetInt32()` | `JsonDocument::parse(json)?.root_element().get_property("id")?.get_int32()?` |
| `record Order(Guid Id, DateOnly Due, decimal Total)` in JSON | `#[derive(Serialize, Deserialize)] struct Order { id: Guid, due: DateOnly, total: Decimal }`, same text as `System.Text.Json` |
| `price.ToString("N2")` | `price.to_string_format("N2")?` |
| `logger.LogInformation("Order {OrderId} placed", id)` | `log_information!(logger, "Order {OrderId} placed", id)` |
| `services.AddLogging(b => b.AddConsole())` | `services.add_logging(\|b\| b.add_console())` |
| `int.Parse(s, NumberStyles.AllowThousands)` | `i32::parse_styles(s, NumberStyles::ALLOW_THOUSANDS)?` |
| `Math.Round(x, 2, MidpointRounding.AwayFromZero)` | `Math::round_digits_mode(x, 2, MidpointRounding::AwayFromZero)` |
| `Convert.ToBase64String(bytes)` | `Convert::to_base64_string(&bytes)` |
| `TimeZoneInfo.ConvertTime(now, TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris"))` | `TimeZoneInfo::convert_time(now, &TimeZoneInfo::find_system_time_zone_by_id("Europe/Paris")?)` |
| `DateTimeOffset.Now.ToString("o")` | `DateTimeOffset::now().to_string_format("o")?` |
| `DateTime.ParseExact(s, "dd.MM.yyyy HH:mm", CultureInfo.InvariantCulture)` | `DateTime::parse_exact(s, "dd.MM.yyyy HH:mm")?` |
| `DateTime.Parse(s, null, DateTimeStyles.RoundtripKind)` | `DateTime::parse_styles(s, DateTimeStyles::ROUNDTRIP_KIND)?` |
| `DateOnly.FromDateTime(DateTime.Today).AddDays(7)` | `DateOnly::from_date_time(DateTime::today()).add_days(7)?` |
| `var (date, time) = dt;` | `let (date, time) = dt.deconstruct();` |
| `Random.Shared.Next(1, 7)` | `Random::shared().next_min_max(1, 7)?` |
| `new Random(42).Next(100)` (same sequence as .NET) | `Random::with_seed(42).next_max(100)?` |
| `new Lazy<T>(() => Load())` | `Lazy::new(\|\| load())` |
| `Version.Parse("1.2.3") > new Version(1, 2)` | `Version::parse("1.2.3")? > Version::new(1, 2)?` |
| `new Uri(new Uri("https://example.com/docs/"), "../api?v=2").AbsoluteUri` | `Uri::with_base(&Uri::new("https://example.com/docs/")?, "../api?v=2")?.absolute_uri()?` |
| `await client.GetFromJsonAsync<Order>("orders/7")` | `client.get_from_json_async::<Order>("orders/7").await?` |
| `await client.PostAsJsonAsync("orders", order)` | `client.post_as_json_async("orders", &order).await?` |
| `services.AddHttpClient("api", c => c.Timeout = t)` | `services.add_http_client_named_with("api", move \|c\| c.set_timeout(t))` |
| `services.AddHttpClient<GitHubClient>().AddHttpMessageHandler<Retry>()` | `services.add_http_client_typed::<GitHubClient>().add_http_message_handler::<Retry>()` |
| `new SocketsHttpHandler { CookieContainer = cookies }` | `handler.set_cookie_container(cookies)` |
| `BigInteger.Parse(s) * 3 + 1` | `BigInteger::parse(s)? * 3 + 1` |
| `BigInteger.Pow(2, 100).ToString("N0")` | `BigInteger::new(2).pow(100)?.to_string_format("N0")?` |
| `(long)big` | `i64::try_from(&big)?` |
| `Uri.EscapeDataString(text)` | `Uri::escape_data_string(text)` |
| `string.Format("{0,-10}|{1,8:N2}", name, total)` | `string_format!("{0,-10}|{1,8:N2}", name, total)?` |
| `sb.AppendFormat("{0:X4}", code)` | `append_format!(sb, "{0:X4}", code)?` |
| `Environment.GetEnvironmentVariable("HOME")` | `Environment::get_environment_variable("HOME")` |
| `Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData)` | `Environment::get_folder_path(SpecialFolder::ApplicationData)` |
| `OperatingSystem.IsWindowsVersionAtLeast(10, 0, 19041)` | `OperatingSystem::is_windows_version_at_least(10, 0, 19041, 0)` |
| `File.ReadAllText(path)` | `File::read_all_text(path)?` |
| `await File.ReadAllTextAsync(path, token)` | `File::read_all_text_async_with_token(path, &token).await?` |
| `foreach (var line in File.ReadLines(p))` | `for line in File::read_lines(p)? { let line = line?; … }` |
| `using var w = new StreamWriter(path); w.WriteLine(x);` | `let mut w = StreamWriter::from_path(path)?; w.write_line(x)?;` |
| `services.AddScoped<IOrders, Orders>()` | `services.add_scoped::<dyn IOrders, Orders>()` |
| `class Orders(IDb db) : IOrders` | `#[derive(Injectable)] #[injectable(implements(dyn IOrders))] struct Orders { db: Arc<dyn IDb> }` |
| `sp.GetRequiredService<IOrders>()` | `sp.get_required_service::<dyn IOrders>()?` |
| `using var scope = sp.CreateScope();` | `let scope = sp.create_scope();` |
| `public static IServiceCollection AddMyLib(this IServiceCollection s)` | `trait MyLibExt { fn add_my_lib(&mut self) -> &mut Self; } impl MyLibExt for ServiceCollection { … }` |
| `class ShopContext : DbContext { public DbSet<Order> Orders { get; set; } }` | `#[derive(DbContext)] struct ShopContext { context: DbContext, orders: DbSet<Order> }` |
| `services.AddDbContext<ShopContext>(o => o.UseInMemoryDatabase("shop"))` | `services.add_db_context::<ShopContext>(\|o\| o.use_in_memory_database("shop"))` |
| `var order = await db.Orders.FindAsync(7); order.Total = 5; await db.SaveChangesAsync();` | `if let Some(order) = db.orders.find_async(7).await? { order.write().total = 5; } db.save_changes_async().await?;` |
| `app.MapGet("/orders/{id}", async (int id, IOrders orders) => await orders.Find(id))` | `app.map_get("/orders/{id}", async \|FromRoute(id): FromRoute<i32>, orders: Arc<dyn IOrders>\| Json(orders.find(id).await))` |
| `await Task.Run(() => Work())` | `Task::run(work()).await?` |
| `await Task.WhenAll(a, b)` | `Task::when_all([a, b]).await?` |
| `await Task.Delay(500, token)` | `Task::delay_with_token(Duration::from_millis(500), &token).await?` |
| `token.ThrowIfCancellationRequested()` | `token.throw_if_cancellation_requested()?` |
| `Channel.CreateBounded<int>(100)` | `Channel::<i32>::create_bounded(100)?` |
| `await writer.WriteAsync(x)` | `writer.write_async(x).await?` |
| `await using var conn = …;` | `using_async(conn, async \|c\| …).await` |

The full set of conventions and the plan for DI, configuration, logging,
hosting, async and ASP.NET Core are in [ROADMAP.md](ROADMAP.md).

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo bench -p rustnet --all-features
cargo run --example hello_world
cargo run --example dependency_injection
cargo run --example async_tasks --features threading
```

## License

MIT
