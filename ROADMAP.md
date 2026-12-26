# rustnet roadmap

rustnet brings the .NET base class library and application frameworks to
Rust. Each phase ships as its own crate (or crates) in this workspace, with
tests, docs, benchmarks where performance matters, and CI that keeps
`cargo fmt`, `cargo clippy -D warnings` and `cargo doc -D warnings` clean.

## Design rules

These apply to every phase.

1. **Names follow .NET.** Types, traits and namespaces keep their .NET names
   (`List`, `Dictionary`, `IEnumerable`, `IDisposable`, `TimeSpan`). Methods
   use the .NET name in `snake_case` (`Add` → `add`, `ToList` → `to_list`).
   Where a .NET name is a Rust keyword, add a trailing underscore
   (`Where` → `where_`).
2. **Overloads get suffixes.** Rust has no overloading, so the extra .NET
   overloads get a descriptive suffix: `First(predicate)` → `first_where`,
   `new TimeSpan(h, m, s)` → `TimeSpan::from_hms`.
3. **Exceptions become `Result`.** A member that throws in .NET returns
   `rustnet::system::Result<T>`, whose error is an `Exception` carrying the
   .NET exception kind, message, parameter name and inner exception. `?`
   replaces rethrowing; `match` on `ExceptionKind` (or `ex.is(...)`) replaces
   `catch`. Indexers are the only exception: Rust's `Index` cannot return a
   `Result`, so `list[i]` and `dict[&k]` panic with the .NET message and a
   non-panicking `get` is always provided next to them.
4. **`null` becomes `Option`.** `Try*` patterns (`TryGetValue`, `TryParse`)
   return `Option<T>` instead of an `out` parameter and a `bool`. `IndexOf`
   returns `Option<usize>` instead of `-1`.
5. **Don't shadow std.** Where Rust's standard library already has the same
   operation under the same name (`Iterator::count`, `skip`, `zip`, `sum`),
   rustnet uses it rather than introducing an ambiguous method.
6. **Zero cost.** Wrappers over std types must match their performance; the
   benchmarks in `crates/rustnet/benches` hold the line.
7. **Interop both ways.** Every rustnet type converts to and from its std
   counterpart (`From`, `Into`, `IntoIterator`, `FromIterator`, `Deref`).

## Modularity: crates are NuGet packages

rustnet is split the way .NET is split into NuGet packages. Each package is
its own crate, and an app depends only on what it uses:

| .NET package | rustnet crate |
|---|---|
| `System.Runtime` (BCL) | `rustnet-system`, `rustnet-collections`, `rustnet-linq` |
| `System.Threading`, `System.Threading.Tasks` | `rustnet-threading` |
| `System.Threading.Channels` | `rustnet-threading` (`channels` module, no extra dependencies) |
| `System.Linq.AsyncEnumerable` | `rustnet-linq-async` |
| `System.Net.Http` (and `System.Net` cookies) | `rustnet-net-http` |
| `System.Text.Json`, `System.Text.Encodings.Web` | `rustnet-text-json` |
| `System.Net.Http.Json` | `rustnet-net-http-json` |
| `Microsoft.Extensions.Http` | `rustnet-extensions-http` |
| `Microsoft.Extensions.FileProviders.*` | `rustnet-extensions-file-providers` |
| `Microsoft.Extensions.Diagnostics.HealthChecks` | `rustnet-extensions-diagnostics-health-checks` |
| `Microsoft.Extensions.DependencyInjection.Abstractions` | `rustnet-extensions-dependency-injection-abstractions` |
| `Microsoft.Extensions.DependencyInjection` | `rustnet-extensions-dependency-injection` |
| `Microsoft.Extensions.Logging(.Abstractions/.Configuration/.Console/.Debug)` | `rustnet-extensions-logging(-abstractions/-configuration/-console/-debug)`, `-log` bridge |
| `Microsoft.Extensions.Configuration(.Json/...)`, `Options` | `rustnet-extensions-configuration-*`, `rustnet-extensions-options` |
| `Microsoft.Extensions.Hosting(.Abstractions)` | `rustnet-extensions-hosting(-abstractions)` |
| `Microsoft.EntityFrameworkCore(.InMemory/.Relational/.Sqlite)` | `rustnet-entity-framework-core(-in-memory/-relational/-sqlite)` |
| `Npgsql.EntityFrameworkCore.PostgreSQL` | `rustnet-entity-framework-core-postgresql`, with its own driver |
| `Microsoft.AspNetCore.App` | `rustnet-aspnetcore(-http/-routing/-mvc/-diagnostics/-server-kestrel/-cors/-authentication/-authentication-cookies/-cookie-policy/-authorization/-static-files/-health-checks/-response-compression)` |
| `Microsoft.AspNetCore.Authentication.JwtBearer` | `rustnet-aspnetcore-authentication-jwt-bearer` |
| `Microsoft.AspNetCore.DataProtection(.Abstractions/.Extensions)` | `rustnet-aspnetcore-data-protection` |
| `Microsoft.AspNetCore.TestHost`, `Microsoft.AspNetCore.Mvc.Testing` | `rustnet-aspnetcore-test-host`, `rustnet-aspnetcore-mvc-testing` |
| `Microsoft.IdentityModel.Tokens/.JsonWebTokens` | `rustnet-identity-model` |
| `System.Security.Claims` | `rustnet-security-claims` |
| `System.Security.Cryptography.X509Certificates` | `rustnet-x509-certificates` (loading PEM and PKCS#12 files) |
| (Electron, Photino) | `rustnet-desktop` |

The `rustnet` umbrella crate re-exports the packages behind Cargo features
(`default = ["system", "collections", "linq"]`, plus `dependency-injection`,
`logging`, `hosting`, `efcore`, `aspnetcore`, ...), the way a .NET SDK
metapackage pulls in a shared framework.

### Everything plugs in through `IServiceCollection`

Phase 2 builds the dependency injection abstractions first, because every
later package registers itself the .NET way: an extension method on
`IServiceCollection`. In Rust that is an extension trait each crate
implements for `ServiceCollection`, so bringing the crate into scope adds
its `add_*` methods:

```rust,ignore
let mut builder = WebApplication::create_builder(args);
builder.services
    .add_logging(|logging| logging.add_console())
    .add_options::<SmtpOptions>().bind(builder.configuration.get_section("Smtp"))
    .add_db_context::<ShopContext>(|options| options.use_sqlite("Data Source=shop.db"))
    .add_scoped::<dyn IOrderService, OrderService>()
    .add_hosted_service::<EmailWorker>();
let app = builder.build()?;
app.map_get("/orders/{id}", get_order);
app.run().await
```

Rules every package follows:

1. **Abstractions crate + implementation crate.** Libraries depend only on
   the small `*-abstractions` crate (`IServiceProvider`, `ILogger<T>`,
   `IOptions<T>`), never on a concrete implementation, exactly like .NET.
2. **Registration is an extension trait on `ServiceCollection`**, named
   after .NET (`add_logging`, `add_db_context`, `add_http_client`,
   `add_hosted_service`), returning `&mut ServiceCollection` (or a
   builder) so calls chain.
3. **Lifetimes match .NET**: singleton, scoped, transient, with scope
   validation (no scoped service resolved from the root provider) and
   `IDisposable` services disposed when their scope ends.
4. **Constructor injection** comes from a derive macro (`#[derive(Injectable)]`)
   so a service declares its dependencies as fields, the way a C# class
   declares constructor parameters. Trait objects (`dyn IOrderService`)
   stand in for interfaces.
5. **Options and configuration** bind into plain structs with
   `serde::Deserialize`, mirroring `services.Configure<T>(section)`.

## Phases

| # | Phase | .NET surface | Status |
|---|-------|--------------|--------|
| 1 | Core types | `System`: `Exception` hierarchy, `Guid` (v4 and v7), `TimeSpan`, `DateTime`, `DayOfWeek`, `IDisposable`/`using`, `StringBuilder`, `String` helpers | ✅ done |
| 1 | Collections | `System.Collections.Generic`: `List`, `Dictionary`, `SortedDictionary`, `HashSet`, `SortedSet`, `Queue`, `Stack`, collection initializers | ✅ done |
| 1 | LINQ to Objects | `System.Linq`: filtering, projection, element, quantifier, aggregate, set, partitioning, ordering, grouping, join and conversion operators | ✅ done |
| 2 | Dependency injection | `Microsoft.Extensions.DependencyInjection(.Abstractions)`: `ServiceCollection`, `ServiceDescriptor`, singleton/scoped/transient, `IServiceProvider`, `IServiceScopeFactory`, factories, open generics where Rust allows, keyed services, scope validation, disposal, `#[derive(Injectable)]` | ✅ done |
| 3 | Async | `Task`/`Task<T>`, `ValueTask`, `TaskCompletionSource`, `Task.Run`/`Delay`/`WhenAll`/`WhenAny`/`WaitAsync`/`ContinueWith`, `CancellationToken`/`CancellationTokenSource` (linked, `CancelAfter`), `SemaphoreSlim`, `Timer`, `PeriodicTimer`, `IAsyncDisposable` | ✅ done |
| 3 | Channels | `System.Threading.Channels`: bounded and unbounded channels, `BoundedChannelFullMode`, `ChannelReader`/`ChannelWriter`, `ReadAllAsync`, `Completion` | ✅ done |
| 3 | Async LINQ | `IAsyncEnumerable<T>` over `Stream`, `System.Linq.AsyncEnumerable` operators, async iterators (`yield_return`), `WithCancellation` | ✅ done |
| 4 | Configuration and options | `Microsoft.Extensions.Configuration` (JSON, environment variables, command line, in-memory; binding to structs) and `IOptions<T>`/`IOptionsSnapshot<T>`/`IOptionsMonitor<T>`, registered via `add_options`/`configure` | ✅ done: options (`rustnet-extensions-options`, `-primitives`) and configuration (`rustnet-extensions-configuration`, `-abstractions`, `-binder`, `-json`, `-environment-variables`, `-command-line`, `rustnet-extensions-options-configuration-extensions`) |
| 5 | Logging | `Microsoft.Extensions.Logging`: `ILogger<T>`, `ILoggerFactory`, log levels, scopes, structured message templates, console provider, category filters, registered via `add_logging` | ✅ done: abstractions, `log_*!` macros with compile-time templates, `[LoggerMessage]`-style `#[logger_message]`, factory with filter rules and options reload, console (simple/systemd/JSON), debug, `log` crate bridge both ways, `Logging` configuration section (levels and `Logging:Console` options, with reload) |
| 6 | Generic Host | `Microsoft.Extensions.Hosting`: `Host.CreateApplicationBuilder`, `IHostedService`/`BackgroundService`, graceful shutdown, environments | ✅ done: `HostApplicationBuilder`/`HostBuilder` with .NET's default configuration (`appsettings*.json`, environment variables, command line) and logging (`Logging` section, console, debug), `HostOptions` (timeouts, concurrent start/stop, `BackgroundServiceExceptionBehavior`), `IHostedLifecycleService`, startup validation, `ConsoleLifetime` (SIGINT/SIGTERM/SIGQUIT, Ctrl+C/Break/shutdown on Windows), `rustnet new worker` |
| 7 | More of `System` | `DateTimeOffset`, `DateOnly`, `TimeOnly`, `TimeZoneInfo` (and `Local` offsets for `DateTime`), `Math`, `Convert`, `Random`, `Lazy<T>`, `Environment`, `Version`, `Uri`, numeric `Parse`/`ToString(format)`, composite formatting | ✅ done: numeric `Parse`/`ToString(format)`, `NumberStyles`, `NumberFormatInfo`, `Math`, `Convert`, `TimeZoneInfo` (IANA tzdata on Unix, registry on Windows), `DateTimeOffset`, `DateTime.Now` and `Local` offsets, `DateOnly`, `TimeOnly`, `DateTimeStyles`, `Parse`/`ParseExact` (ported `DoStrictParse`, ISO 8601 fast path), `Random` (seeded sequences match .NET), `Lazy<T>`, `Version`, `Uri`/`UriBuilder` (crate `rustnet-uri`), `Environment` (+ `SpecialFolder`, registry targets on Windows), `OperatingSystem`, composite formatting (`String.Format`, `AppendFormat`, `CompositeFormat`, `ICustomFormatter`), `TimeSpan` format strings (`c`/`g`/`G`/custom), `ParseExact` and `TimeSpanStyles`, `System.Numerics.BigInteger` (crate `rustnet-runtime-numerics`), `Decimal` with the `decimal!` literal macro (same digits, scale and rounding as .NET) |
| 8 | More collections | `LinkedList`, `PriorityQueue`, `SortedList`, immutable collections, `ReadOnlyCollection`, `ObservableCollection`, `System.Collections.Concurrent` | done |
| 9 | I/O and serialization | `System.IO` (`File`, `Directory`, `Path`, `FileInfo`/`DirectoryInfo`, `FileStream`/`MemoryStream`/`BufferedStream`, text and binary readers/writers, local and UTC timestamps) and `System.Text.Encoding` ✅; async I/O (`ReadAllTextAsync`, `Stream.ReadAsync`, `StreamReader.ReadLineAsync`, `CopyToAsync`, ...) with cancellation ✅ (feature `threading`); serde support for the value types (`Guid`, dates and times, `Decimal`, `Version`, `Uri`, `DayOfWeek`) and the collections in the formats of `System.Text.Json` ✅; `System.Text.Json` (`rustnet-text-json`): `JsonSerializer`, `JsonSerializerOptions`, naming policies, `JavaScriptEncoder`, streams and async (`SerializeAsync`, `DeserializeAsync`, `DeserializeAsyncEnumerable`) ✅; `Utf8JsonReader`, `Utf8JsonWriter`, `JsonDocument` and `JsonElement` ✅; next `JsonNode`, the options in `HttpClient` and ASP.NET Core, attribute-style derives; `System.Text.RegularExpressions` (`Regex`, `Match`, `Group`, `Capture`, `Replace`, `Split`, timeouts, .NET's whole pattern syntax) ✅, except `RegexOptions.NonBacktracking`. | in progress |
| 10 | HTTP client | `HttpClient`, request/response messages, `IHttpClientFactory` via `add_http_client`, delegating handlers | ✅ done: message types, `HttpContent` types and typed headers ✅; `HttpClient`, `DelegatingHandler` pipeline and `SocketsHttpHandler` (HTTP/1.1, HTTP/2, rustls TLS, proxies, redirects, decompression, pooling) ✅, `CookieContainer` ✅ (`rustnet-net-http`); `System.Net.Http.Json` (`GetFromJsonAsync`, `PostAsJsonAsync`, `JsonContent`, streamed arrays) ✅ (`rustnet-net-http-json`); `IHttpClientFactory` with named, typed and keyed clients, handler lifetimes and request logging ✅ (`rustnet-extensions-http`) |
| 11 | EF Core | `DbContext`/`DbSet<T>` registered via `add_db_context`, LINQ query translation to SQL, change tracking, `SaveChanges`, migrations, SQLite and PostgreSQL providers as separate crates | in progress: core ✅ (`rustnet-entity-framework-core`: `#[derive(Entity)]`, `ModelBuilder`, `DbContext`/`DbSet`, change tracking, `SaveChanges`, concurrency tokens, `AddDbContext`, `IDbContextFactory`; in-memory provider) and SQLite ✅ (`-relational`, `-sqlite`: `use_sqlite`, `ensure_created`, batched saves, transactions, pooled connections) and LINQ queries ✅ (`where_`, `order_by`, `skip`/`take`, `first`/`last`/`single`, `any`/`all`/`count`, aggregates, `as_no_tracking`, keyless types and views) and PostgreSQL ✅ (`-postgresql`: `use_npgsql`, `Decimal` columns, `xmin` row versions, pipelined saves, connection pool, TLS, SCRAM) and relationships ✅ (`Reference`/`Collection`, `has_one`/`has_many`, fix-up, `include`/`then_include`, explicit loading, cascade delete, foreign keys and indexes in the tables) and projections, joins and grouping ✅ (`select` with tuples and `#[derive(Projection)]`, `distinct`, `join`, `left_join`, `right_join`, `select_many`, `group_by` with aggregates) and bulk updates, raw SQL and streaming ✅ (`execute_update`/`execute_delete`, `sql!` with `from_sql`, `sql_query` and `execute_sql`, `as_async_enumerable`, more text methods) and migrations at run time ✅ (`Migration`, `MigrationBuilder` with table rebuilds on SQLite, `migrate_async`, history table and lock, indexes and default values in the model) and generated migrations ✅ (`rustnet ef migrations add`, `database update` and the other commands of `dotnet ef`, without a snapshot of the model; `has_pending_model_changes`) and value converters and enums ✅ (`#[derive(PropertyValue)]`, `has_conversion`, `ModelBuilder::properties`) and inheritance ✅ (table per hierarchy: `#[base]`, `#[derived(...)]`, `of_type`, `has_discriminator`) and complex types ✅ (`#[derive(ComplexType)]`, `#[complex_property]`, optional and nested, compared and selected as a whole) and owned types ✅ (`#[owned]`, `owns_one` with a table, `owns_many`: read, saved and deleted with their owner) and query filters ✅ (`has_query_filter`, also with names and with values of the context, `ignore_query_filters`). Next: shadow properties, interceptors and context pooling, many-to-many relationships, JSON columns, table per type and per concrete type |
| 12 | ASP.NET Core | `WebApplication.CreateBuilder`, middleware, routing, minimal APIs (`map_get`), model binding with DI-injected handler parameters, `Results`, controllers via attribute macros, authentication/authorization, health checks | in progress: core ✅ (`rustnet-aspnetcore`, `-http`, `-routing`, `-server-kestrel`: `WebApplication`, middleware, route templates and constraints, minimal APIs with groups and parameter binding, `Results`, an HTTP/1.1 and HTTP/2 server with HTTPS, Kestrel's limits, timeouts and configuration section, `rustnet dev-certs https`, `rustnet new web` and `webapi`) and error handling ✅ (`-diagnostics`: `ProblemDetails`, `UseExceptionHandler`, `IExceptionHandler`, status code pages, developer exception page); authentication schemes, JWT bearer tokens and authorization policies ✅ (`-authentication`, `-authentication-jwt-bearer`, `-authorization`, `rustnet-identity-model`); cookies, Data Protection, cookie authentication with sign-in and sign-out, and the cookie policy ✅ (`-data-protection`, `-authentication-cookies`, `-cookie-policy`); CORS ✅ (`-cors`). API controllers ✅ (`-mvc`: `#[api_controller]`, attribute routing, inferred parameter binding, automatic 400 responses) and filters ✅ (action, exception and result filters, endpoint filters for minimal APIs). Static files (`-static-files`: `UseStaticFiles`, default files, ranges and conditional requests, `MapFallbackToFile`) and health checks (`-health-checks`) ✅. Response compression (`-response-compression`: Zstandard, Brotli and gzip) and precompressed static files ✅. `TestServer` and `WebApplicationFactory` ✅ (`-test-host`, `-mvc-testing`: applications tested in memory). Next: named parameters for minimal APIs, forms and validation; data rates, Unix sockets and WebSockets; OpenID Connect metadata, OAuth and OpenID Connect sign-in, rate limiting; HTTPS redirection, HSTS, host filtering, forwarded headers, sessions and caching; OpenAPI |
| 13 | Query syntax | A `query!` macro for C# query expressions (`from x in xs where ... orderby ... select ...`) | planned |
| 14 | Desktop applications | Windows with a web user interface in the system's web view, as in Electron and Blazor Hybrid; then native controls with data binding and MVVM, as in WPF and WinUI | in progress: `rustnet-desktop` ✅ (`DesktopApplication` on the generic host, `BrowserWindow`, `handle`/`rustnet.invoke`, events, pages inside the executable, locked down by default, `rustnet new desktop`). Next: menus, tray icons, dialogs and notifications; window events and state; a development server with hot reload; installers, signing and updates; ASP.NET Core apps in a window; native controls |
| Tools | `dotnet` CLI | `rustnet new/build/run/test/publish/pack/clean/restore/format`, `add/remove/list package` (.NET package names map to rustnet features) and `reference`, `--info`, `sdk`; installed from npm with prebuilt executables and a private Rust toolchain on machines without Rust (`crates/cli`, `npm/`) | ✅ done |
| Tools | VS Code extension | Run, debug, build and test with the CLI's Rust or in a Docker/Podman Rust container; CodeLLDB debugging (lldb-server in the container), launch configurations, tasks, toolchain picker (`editors/vscode`, `rustnet sdk env`) | ✅ done |

Phase 2 comes first because every later package registers through it.
Phases 3–6 complete the `Microsoft.Extensions` stack that 10–12 build on;
phases 7–9 can proceed in parallel with them. Within each phase, the public API is reviewed for
.NET fidelity, performance, safety, docs and tests before it merges.
