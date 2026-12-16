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
| [`rustnet-system`](crates/system) | `System`, `System.Text` | `Exception`, `Guid`, `DateTime`, `TimeSpan`, `StringBuilder`, `Encoding`, `IDisposable` |
| [`rustnet-collections`](crates/collections) | `System.Collections.Generic` | `List`, `Dictionary`, `SortedDictionary`, `HashSet`, `SortedSet`, `Queue`, `Stack` |
| [`rustnet-linq`](crates/linq) | `System.Linq` | `IEnumerable` operators, `Enumerable`, `Lookup`, `Grouping` |
| [`rustnet-io`](crates/io) | `System.IO` | `File`, `Directory`, `Path`, `FileInfo`/`DirectoryInfo`, `FileStream`, `MemoryStream`, `BufferedStream`, `StreamReader`/`StreamWriter`, `BinaryReader`/`BinaryWriter` |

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
| `File.ReadAllText(path)` | `File::read_all_text(path)?` |
| `foreach (var line in File.ReadLines(p))` | `for line in File::read_lines(p)? { let line = line?; … }` |
| `using var w = new StreamWriter(path); w.WriteLine(x);` | `let mut w = StreamWriter::from_path(path)?; w.write_line(x)?;` |

The full set of conventions and the plan for DI, configuration, logging,
hosting, async and ASP.NET-style web are in [ROADMAP.md](ROADMAP.md).

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo bench -p rustnet
cargo run --example hello_world
```

## License

MIT
