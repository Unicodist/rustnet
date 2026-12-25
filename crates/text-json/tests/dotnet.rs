//! Comparisons with the results of real .NET 10 (`tests/dotnet`).

use rustnet_collections::{Dictionary, List, SortedDictionary};
use rustnet_system::{DateTime, Decimal, Guid};
use rustnet_text_json::{
    JsonCommentHandling, JsonNamingPolicy, JsonNumberHandling, JsonSerializer, JsonSerializerOptions,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_bytes::ByteBuf;

#[test]
fn naming_policies() {
    for line in include_str!("dotnet/names.txt").lines() {
        let [policy, name, expected] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let policy = match policy {
            "camel" => JsonNamingPolicy::CamelCase,
            "snake" => JsonNamingPolicy::SnakeCaseLower,
            "SNAKE" => JsonNamingPolicy::SnakeCaseUpper,
            "kebab" => JsonNamingPolicy::KebabCaseLower,
            _ => JsonNamingPolicy::KebabCaseUpper,
        };
        assert_eq!(policy.convert_name(name), expected, "{policy:?} {name}");
    }
}

fn read<T: DeserializeOwned + Serialize>(json: &str, options: &JsonSerializerOptions) -> String {
    let write = JsonSerializerOptions {
        number_handling: JsonNumberHandling::ALLOW_NAMED_FLOATING_POINT_LITERALS,
        ..Default::default()
    };
    match JsonSerializer::deserialize_with_options::<T>(json, options) {
        Ok(value) => format!("={}", JsonSerializer::serialize_with_options(&value, &write).unwrap()),
        Err(ex) => format!("!{}", ex.message().replace('\n', "\\n")),
    }
}

/// Gives a collection the same name on both sides.
fn normalize(result: &str, is_dotnet: bool) -> String {
    let mut result = result.to_owned();
    for (rust, dotnet) in [
        ("rustnet_collections::list::List<i32>", "System.Collections.Generic.List`1[System.Int32]"),
        (
            "rustnet_collections::dictionary::SortedDictionary<alloc::string::String, i32>",
            "System.Collections.Generic.Dictionary`2[System.String,System.Int32]",
        ),
    ] {
        result = result.replace(if is_dotnet { dotnet } else { rust }, "COLLECTION");
    }
    result
}

/// Where rustnet is meant to differ.
const DIFFERENCES: &[(&str, &str)] = &[
    // .NET's parser for UInt128 takes a negative zero, unlike all others.
    ("u128", "-0"),
    // .NET shows what follows the literal up to the end of the data.
    ("i32", "fals]"),
    ("string", "fals]"),
    // .NET puts what follows an array at the element after its last one.
    ("list", "[1]]"),
    ("list", "[1]x"),
    // A List is not a nullable reference.
    ("list", "null"),
    // .NET notices this only after the colon.
    ("dictionary", r#"{"\ud800":1}"#),
    // The message names the type inside the Option.
    ("option", "1"),
];

#[test]
fn reading() {
    let options = |name: &str| {
        let default = JsonSerializerOptions::new();
        match name {
            "quoted" => {
                JsonSerializerOptions { number_handling: JsonNumberHandling::ALLOW_READING_FROM_STRING, ..default }
            }
            "named" => JsonSerializerOptions {
                number_handling: JsonNumberHandling::ALLOW_NAMED_FLOATING_POINT_LITERALS,
                ..default
            },
            "lenient" => JsonSerializerOptions {
                read_comment_handling: JsonCommentHandling::Skip,
                allow_trailing_commas: true,
                ..default
            },
            "shallow" => JsonSerializerOptions { max_depth: 2, ..default },
            "unique" => JsonSerializerOptions { allow_duplicate_properties: false, ..default },
            _ => default,
        }
    };
    let mut differences = Vec::new();
    for line in include_str!("dotnet/reading.txt").lines() {
        let [kind, name, json, expected] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let options = options(name);
        let json: String = serde_json::from_str(json).unwrap();
        let read = match kind {
            "i8" => read::<i8>,
            "i16" => read::<i16>,
            "i32" => read::<i32>,
            "i64" => read::<i64>,
            "i128" => read::<i128>,
            "u8" => read::<u8>,
            "u16" => read::<u16>,
            "u32" => read::<u32>,
            "u64" => read::<u64>,
            "u128" => read::<u128>,
            "f32" => read::<f32>,
            "f64" => read::<f64>,
            "string" => read::<String>,
            "char" => read::<char>,
            "bool" => read::<bool>,
            "option" => read::<Option<bool>>,
            "bytes" => read::<ByteBuf>,
            "guid" => read::<Guid>,
            "decimal" => read::<Decimal>,
            "date_time" => read::<DateTime>,
            "list" => read::<List<i32>>,
            "nested" => read::<List<Dictionary<String, List<i32>>>>,
            "deep" => read::<List<List<List<i32>>>>,
            "dictionary" => read::<SortedDictionary<String, i32>>,
            "int_dictionary" => read::<Dictionary<i32, i32>>,
            "bool_dictionary" => read::<Dictionary<bool, i32>>,
            "any" => read::<serde_json::Value>,
            other => panic!("{other}"),
        };
        let actual = normalize(&read(&json, &options), false);
        let expected = normalize(expected, true);
        // .NET doesn't build a path for a JsonElement.
        let is_different = kind == "any" || DIFFERENCES.contains(&(kind, &json));
        if (actual != expected) != is_different {
            differences.push(format!("{kind} {name} {json:?}\n  .NET {expected}\n  rust {actual}"));
        }
    }
    assert!(differences.is_empty(), "{} differences:\n{}", differences.len(), differences.join("\n"));
}
