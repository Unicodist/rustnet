//! `serde` support: sequences for lists and sets, maps for dictionaries, in
//! the order the collection enumerates.

use crate::{
    ImmutableArray, ImmutableDictionary, ImmutableHashSet, ImmutableList, ImmutableQueue, ImmutableSortedDictionary,
    ImmutableSortedSet, ImmutableStack,
};
use rustnet_system::__serialization::serialize_stack;
use rustnet_system::__serialize_collection as collection;
use serde::{Deserialize, Serialize, Serializer};
use std::hash::{BuildHasher, Hash};

collection!(write elements [T: Serialize] ImmutableArray<T>, iter);
collection!(read elements [T: Deserialize<'de>] ImmutableArray<T>);

collection!(write elements [T: Serialize + Clone] ImmutableList<T>, iter);
collection!(read elements [T: Deserialize<'de> + Clone] ImmutableList<T>);

collection!(write elements [T: Serialize] ImmutableQueue<T>, iter);
collection!(read elements [T: Deserialize<'de> + Clone] ImmutableQueue<T>);

/// Writes the top of the stack first in JSON, like `System.Text.Json`.
/// Reading pushes the elements in order, so a stack that is written to JSON
/// and read again is upside down, as it is in .NET. Other formats keep the
/// order.
///
/// Needs the `serde` feature.
impl<T: Serialize> Serialize for ImmutableStack<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_stack(self.iter(), serializer)
    }
}
collection!(
    /// Pushes the elements in order: the last one is on top.
    ///
    /// Needs the `serde` feature.
    read elements [T: Deserialize<'de>] ImmutableStack<T>
);

collection!(write elements [T: Serialize + Eq + Hash + Clone, S: BuildHasher + Clone] ImmutableHashSet<T, S>, iter);
collection!(
    read elements [T: Deserialize<'de> + Eq + Hash + Clone, S: BuildHasher + Clone + Default] ImmutableHashSet<T, S>
);

collection!(write elements [T: Serialize + Ord + Clone] ImmutableSortedSet<T>, iter);
collection!(read elements [T: Deserialize<'de> + Ord + Clone] ImmutableSortedSet<T>);

collection!(
    write entries [K: Serialize + Eq + Hash + Clone, V: Serialize + Clone, S: BuildHasher + Clone]
    ImmutableDictionary<K, V, S>, iter
);
collection!(
    /// A key that comes twice gets the last value, as in .NET.
    ///
    /// Needs the `serde` feature.
    read entries [
        K: Deserialize<'de> + Eq + Hash + Clone,
        V: Deserialize<'de> + Clone,
        S: BuildHasher + Clone + Default
    ]
    ImmutableDictionary<K, V, S>
);

collection!(
    write entries [K: Serialize + Ord + Clone, V: Serialize + Clone] ImmutableSortedDictionary<K, V>, iter
);
collection!(
    read entries [K: Deserialize<'de> + Ord + Clone, V: Deserialize<'de> + Clone] ImmutableSortedDictionary<K, V>
);

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;

    fn round_trip<T: Serialize + DeserializeOwned>(json: &str) {
        let value: T = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), json);
    }

    #[test]
    fn elements_and_entries() {
        round_trip::<ImmutableArray<i32>>("[3,1,2]");
        round_trip::<ImmutableList<i32>>("[3,1,2]");
        round_trip::<ImmutableQueue<i32>>("[3,1,2]");
        round_trip::<ImmutableHashSet<i32>>("[3]");
        round_trip::<ImmutableSortedSet<i32>>("[1,2,3]");
        round_trip::<ImmutableDictionary<String, i32>>(r#"{"a":1}"#);
        round_trip::<ImmutableSortedDictionary<String, i32>>(r#"{"a":1,"b":2}"#);
        let stack: ImmutableStack<i32> = serde_json::from_str("[1,2,3]").unwrap();
        assert_eq!(serde_json::to_string(&stack).unwrap(), "[3,2,1]");
        assert!(serde_json::from_str::<ImmutableArray<i32>>("[1,null]").is_err());
        let last: ImmutableDictionary<String, i32> = serde_json::from_str(r#"{"a":1,"a":2}"#).unwrap();
        assert_eq!(last["a"], 2);
    }
}
