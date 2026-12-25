```
use rustnet::prelude::*;

let mut orders: List<(Guid, &str, f64)> = List::new();
orders.add((Guid::new_guid(), "books", 12.5));
orders.add((Guid::new_guid(), "games", 60.0));
orders.add((Guid::new_guid(), "books", 7.5));

let totals = orders.iter()
    .group_by(|o| o.1)
    .select(|g| (*g.key(), g.iter().sum_by(|o| o.2)))
    .order_by_descending(|t| t.1 as i64)
    .to_list();
assert_eq!(totals[0], ("games", 60.0));

let mut sb = StringBuilder::new();
sb.append_join(", ", totals.iter().select(|t| t.0));
assert_eq!(sb.to_string(), "games, books");
```

| .NET namespace                | rustnet module                          |
|-------------------------------|-----------------------------------------|
| `System`                      | [`system`]                              |
| `System.Text`                 | [`system::text`]                        |
| `System.Globalization`        | [`system::globalization`]               |
| `System.Collections.Generic`  | [`system::collections::generic`]        |
| `System.Linq`                 | [`system::linq`]                        |
| `System.Text.Json`            | `system::text::json` (feature `text-json`) |
| `System.IO`                   | `system::io` (feature `io`; asynchronous members with `threading`) |
