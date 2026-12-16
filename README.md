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

## Crates

| Crate | .NET namespace | Contents |
|-------|----------------|----------|
| [`rustnet`](crates/rustnet) | all | Umbrella crate laid out by namespace, plus `prelude` |
| [`rustnet-system`](crates/system) | `System`, `System.Text`, `System.Globalization` | `Exception`, `Guid`, `DateTime`, `TimeSpan`, `StringBuilder`, `IDisposable`, `Math`, `Convert`, numeric `ToString(format)`/`Parse`, `NumberStyles`, `NumberFormatInfo` |
| [`rustnet-collections`](crates/collections) | `System.Collections.Generic` | `List`, `Dictionary`, `SortedDictionary`, `HashSet`, `SortedSet`, `Queue`, `Stack` |
| [`rustnet-linq`](crates/linq) | `System.Linq` | `IEnumerable` operators, `Enumerable`, `Lookup`, `Grouping` |
| [`rustnet-extensions-dependency-injection-abstractions`](crates/extensions/dependency-injection-abstractions) | `Microsoft.Extensions.DependencyInjection.Abstractions` | `ServiceCollection`, `ServiceDescriptor`, `IServiceProvider`, `Injectable`, `#[derive(Injectable)]` |
| [`rustnet-extensions-dependency-injection`](crates/extensions/dependency-injection) | `Microsoft.Extensions.DependencyInjection` | `ServiceProvider`, scopes, validation |
| [`rustnet-threading`](crates/threading) | `System.Threading`, `System.Threading.Tasks` | `Task`, `ValueTask`, `TaskCompletionSource`, `CancellationToken`, `SemaphoreSlim`, `Timer`, `PeriodicTimer` (feature `threading`) |
| [`rustnet-extensions-primitives`](crates/extensions/primitives) | `Microsoft.Extensions.Primitives` | `IChangeToken`, `ChangeToken::on_change`, `CompositeChangeToken` |
| [`rustnet-extensions-options`](crates/extensions/options) | `Microsoft.Extensions.Options` | `IOptions`, `IOptionsSnapshot`, `IOptionsMonitor`, `services.configure::<T>()`, `OptionsBuilder`, validation |
| [`rustnet-extensions-logging-abstractions`](crates/extensions/logging-abstractions) | `Microsoft.Extensions.Logging.Abstractions` | `ILogger`, `Logger<T>`, `LogLevel`, `EventId`, scopes, `log_information!` and friends, `#[logger_message]` |
| [`rustnet-extensions-logging`](crates/extensions/logging) | `Microsoft.Extensions.Logging` | `LoggerFactory`, filter rules, `services.add_logging(...)` (feature `logging`) |
| [`rustnet-extensions-logging-console`](crates/extensions/logging-console) | `Microsoft.Extensions.Logging.Console` | `add_console()`, simple, systemd and JSON formatters (feature `logging-console`) |
| [`rustnet-extensions-logging-debug`](crates/extensions/logging-debug) | `Microsoft.Extensions.Logging.Debug` | `add_debug()` (feature `logging-debug`) |
| [`rustnet-extensions-logging-log`](crates/extensions/logging-log) | — | Bridges to and from the `log` crate (feature `logging-log`) |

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
| `price.ToString("N2")` | `price.to_string_format("N2")?` |
| `logger.LogInformation("Order {OrderId} placed", id)` | `log_information!(logger, "Order {OrderId} placed", id)` |
| `services.AddLogging(b => b.AddConsole())` | `services.add_logging(\|b\| b.add_console())` |
| `int.Parse(s, NumberStyles.AllowThousands)` | `i32::parse_styles(s, NumberStyles::ALLOW_THOUSANDS)?` |
| `Math.Round(x, 2, MidpointRounding.AwayFromZero)` | `Math::round_digits_mode(x, 2, MidpointRounding::AwayFromZero)` |
| `Convert.ToBase64String(bytes)` | `Convert::to_base64_string(&bytes)` |
| `services.AddScoped<IOrders, Orders>()` | `services.add_scoped::<dyn IOrders, Orders>()` |
| `class Orders(IDb db) : IOrders` | `#[derive(Injectable)] #[injectable(implements(dyn IOrders))] struct Orders { db: Arc<dyn IDb> }` |
| `sp.GetRequiredService<IOrders>()` | `sp.get_required_service::<dyn IOrders>()?` |
| `using var scope = sp.CreateScope();` | `let scope = sp.create_scope();` |
| `public static IServiceCollection AddMyLib(this IServiceCollection s)` | `trait MyLibExt { fn add_my_lib(&mut self) -> &mut Self; } impl MyLibExt for ServiceCollection { … }` |
| `await Task.Run(() => Work())` | `Task::run(work()).await?` |
| `await Task.WhenAll(a, b)` | `Task::when_all([a, b]).await?` |
| `await Task.Delay(500, token)` | `Task::delay_with_token(Duration::from_millis(500), &token).await?` |
| `token.ThrowIfCancellationRequested()` | `token.throw_if_cancellation_requested()?` |
| `await using var conn = …;` | `using_async(conn, async \|c\| …).await` |

The full set of conventions and the plan for DI, configuration, logging,
hosting, async and ASP.NET-style web are in [ROADMAP.md](ROADMAP.md).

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
