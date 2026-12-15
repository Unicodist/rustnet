//! The C# program below, written with rustnet.
//!
//! ```csharp
//! var inventory = new Dictionary<string, int> { ["apples"] = 3, ["pears"] = 0, ["plums"] = 12 };
//! var inStock = inventory.Where(kv => kv.Value > 0).OrderBy(kv => kv.Key).Select(kv => kv.Key).ToList();
//! Console.WriteLine($"In stock: {string.Join(", ", inStock)}");
//! try { _ = inventory["kiwis"]; }
//! catch (KeyNotFoundException ex) { Console.WriteLine(ex.Message); }
//! var started = DateTime.UtcNow;
//! Console.WriteLine($"Report {Guid.NewGuid()} at {started:o}");
//! ```

use rustnet::prelude::*;

fn main() {
    let inventory: Dictionary<&str, i32> = dict! { "apples" => 3, "pears" => 0, "plums" => 12 };

    let in_stock = inventory.iter().where_(|kv| *kv.1 > 0).order_by(|kv| *kv.0).select(|kv| *kv.0).to_list();
    println!("In stock: {}", string::join(", ", &in_stock));

    match inventory.get(&"kiwis") {
        Ok(count) => println!("kiwis: {count}"),
        Err(ex) if ex.is(&ExceptionKind::KeyNotFoundException) => println!("{}", ex.message()),
        Err(ex) => panic!("{ex}"),
    }

    let started = DateTime::utc_now();
    println!("Report {} at {}", Guid::new_guid(), started.to_string_format("o").expect("valid format"));
}
