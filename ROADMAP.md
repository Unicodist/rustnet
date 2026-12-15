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

## Phases

| # | Phase | .NET surface | Status |
|---|-------|--------------|--------|
| 1 | Core types | `System`: `Exception` hierarchy, `Guid`, `TimeSpan`, `DateTime`, `DayOfWeek`, `IDisposable`/`using`, `StringBuilder`, `String` helpers | ✅ done |
| 1 | Collections | `System.Collections.Generic`: `List`, `Dictionary`, `SortedDictionary`, `HashSet`, `SortedSet`, `Queue`, `Stack`, collection initializers | ✅ done |
| 1 | LINQ to Objects | `System.Linq`: filtering, projection, element, quantifier, aggregate, set, partitioning, ordering, grouping, join and conversion operators | ✅ done |
| 2 | More of `System` | `DateTimeOffset`, `DateOnly`, `TimeOnly`, `TimeZoneInfo`, `Math`, `Convert`, `Random`, `Lazy<T>`, `Nullable` helpers, `Environment`, `Version`, `Uri`, `IComparable`/`IEquatable` bridges, numeric `Parse`/`TryParse`/`ToString(format)`, composite formatting (`string.Format`) | planned |
| 3 | More collections | `LinkedList`, `PriorityQueue`, `SortedList`, `ImmutableList`/`ImmutableDictionary`, `ReadOnlyCollection`, `ObservableCollection`, `System.Collections.Concurrent` | planned |
| 4 | Async | `Task`/`Task<T>`, `ValueTask`, `async`/`await` interop, `CancellationToken`/`CancellationTokenSource`, `Task.WhenAll`/`WhenAny`/`Delay`, `IAsyncEnumerable` with async LINQ, `System.Threading.Channels`, `SemaphoreSlim`, `Timer` | planned |
| 5 | I/O and serialization | `System.IO` (`File`, `Directory`, `Path`, `Stream`, `StreamReader`/`Writer`), `System.Text.Json` (`JsonSerializer`, `JsonDocument`, attributes via derive macros), `System.Text.RegularExpressions` facade | planned |
| 6 | Dependency injection | `Microsoft.Extensions.DependencyInjection`: `IServiceCollection`, singleton/scoped/transient lifetimes, `IServiceProvider`, scopes, factory registrations, constructor injection via derive macro | planned |
| 7 | Configuration and options | `Microsoft.Extensions.Configuration` (JSON, environment variables, command line, in-memory; binding to structs) and `IOptions<T>`/`IOptionsMonitor<T>` | planned |
| 8 | Logging | `Microsoft.Extensions.Logging`: `ILogger<T>`, `ILoggerFactory`, log levels, scopes, structured message templates, console provider, filtering by category | planned |
| 9 | Generic Host | `Microsoft.Extensions.Hosting`: `Host.CreateApplicationBuilder`, `IHostedService`/`BackgroundService`, graceful shutdown, environments | planned |
| 10 | HTTP | `HttpClient`, `HttpRequestMessage`/`HttpResponseMessage`, `IHttpClientFactory`, delegating handlers | planned |
| 11 | ASP.NET Core | `WebApplication.CreateBuilder`, middleware pipeline, routing, minimal APIs (`app.MapGet`), model binding, `IResult`/`Results`, controllers via attribute macros, authentication/authorization, health checks | planned |
| 12 | Data | EF Core–style `DbContext`/`DbSet<T>` with LINQ-to-SQL query translation, migrations, providers (SQLite, PostgreSQL) | planned |
| 13 | Query syntax | A `query!` macro for C# query expressions (`from x in xs where ... orderby ... select ...`) | planned |

Phases 2–5 build out the base class library; 6–9 the `Microsoft.Extensions`
stack that 10–12 depend on. Within each phase, the public API is reviewed for
.NET fidelity, performance, safety, docs and tests before it merges.
