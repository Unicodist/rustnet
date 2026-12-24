//! `serde` support: sequences for lists and sets, maps for dictionaries, in
//! the order the collection enumerates.

use crate::{
    Dictionary, HashSet, IComparer, LinkedList, List, ObservableCollection, Queue, ReadOnlyCollection,
    ReadOnlyDictionary, SortedDictionary, SortedList, SortedSet, Stack,
};
use rustnet_system::__serialization::serialize_stack;
use rustnet_system::__serialize_collection as collection;
use serde::{Deserialize, Serialize, Serializer};
use std::hash::{BuildHasher, Hash};

collection!(write elements [T: Serialize] List<T>, iter);
collection!(read elements [T: Deserialize<'de>] List<T>);

collection!(write elements [T: Serialize] LinkedList<T>, iter);
collection!(read elements [T: Deserialize<'de>] LinkedList<T>);

collection!(write elements [T: Serialize] Queue<T>, iter);
collection!(read elements [T: Deserialize<'de>] Queue<T>);

/// Writes the top of the stack first in JSON, like `System.Text.Json`.
/// Reading pushes the elements in order, so a stack that is written to JSON
/// and read again is upside down, as it is in .NET. Other formats keep the
/// order.
///
/// Needs the `serde` feature.
impl<T: Serialize> Serialize for Stack<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_stack(self.iter(), serializer)
    }
}
collection!(
    /// Pushes the elements in order: the last one is on top.
    ///
    /// Needs the `serde` feature.
    read elements [T: Deserialize<'de>] Stack<T>
);

collection!(write elements [T: Serialize + Eq + Hash, S: BuildHasher] HashSet<T, S>, iter);
collection!(read elements [T: Deserialize<'de> + Eq + Hash, S: BuildHasher + Default] HashSet<T, S>);

collection!(write elements [T: Serialize + Ord] SortedSet<T>, iter);
collection!(read elements [T: Deserialize<'de> + Ord] SortedSet<T>);

collection!(write elements [T: Serialize] ObservableCollection<T>, iter);
collection!(read elements [T: Deserialize<'de>] ObservableCollection<T>);

collection!(write elements [T: Serialize] ReadOnlyCollection<'_, T>, iter);

collection!(write entries [K: Serialize + Eq + Hash, V: Serialize, S: BuildHasher] Dictionary<K, V, S>, iter);
collection!(
    /// A key that comes twice gets the last value, as in .NET.
    ///
    /// Needs the `serde` feature.
    read entries [K: Deserialize<'de> + Eq + Hash, V: Deserialize<'de>, S: BuildHasher + Default] Dictionary<K, V, S>
);

collection!(write entries [K: Serialize + Eq + Hash, V: Serialize, S: BuildHasher] ReadOnlyDictionary<'_, K, V, S>, iter);

collection!(write entries [K: Serialize + Ord, V: Serialize] SortedDictionary<K, V>, iter);
collection!(read entries [K: Deserialize<'de> + Ord, V: Deserialize<'de>] SortedDictionary<K, V>);

collection!(write entries [K: Serialize, V: Serialize, C: IComparer<K>] SortedList<K, V, C>, iter);
collection!(read entries [K: Deserialize<'de> + Ord, V: Deserialize<'de>] SortedList<K, V>);

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;

    fn round_trip<T: Serialize + DeserializeOwned>(json: &str) {
        let value: T = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), json);
    }

    #[test]
    fn elements() {
        round_trip::<List<i32>>("[3,1,2]");
        round_trip::<LinkedList<i32>>("[3,1,2]");
        round_trip::<Queue<i32>>("[3,1,2]");
        round_trip::<ObservableCollection<List<i32>>>("[[3],[],[2,1]]");
        round_trip::<HashSet<i32>>("[3]");
        round_trip::<SortedSet<i32>>("[1,2,3]");
        let list = List::from([1, 2]);
        assert_eq!(serde_json::to_string(&list.as_read_only()).unwrap(), "[1,2]");
        assert!(serde_json::from_str::<List<i32>>("[1,\"x\",2]").unwrap_err().to_string().contains("invalid type"));
        assert!(serde_json::from_str::<List<i32>>("{}").unwrap_err().to_string().contains("a sequence"));
    }

    #[test]
    fn stack_is_upside_down_like_in_dotnet() {
        let stack: Stack<i32> = [1, 2, 3].into_iter().collect();
        assert_eq!(serde_json::to_string(&stack).unwrap(), "[3,2,1]");
        let mut stack: Stack<i32> = serde_json::from_str("[1,2,3]").unwrap();
        assert_eq!(stack.pop().unwrap(), 3);
    }

    #[test]
    fn entries() {
        round_trip::<Dictionary<String, i32>>(r#"{"a":1}"#);
        round_trip::<SortedDictionary<i32, String>>(r#"{"1":"a","2":"b"}"#);
        round_trip::<SortedList<String, Dictionary<String, i32>>>(r#"{"a":{},"b":{"x":1}}"#);
        let dictionary: Dictionary<&str, i32> = [("a", 1)].into();
        assert_eq!(serde_json::to_string(&dictionary.as_read_only()).unwrap(), r#"{"a":1}"#);
        for json in [r#"{"a":1,"a":2}"#, r#"{"b":0,"a":1,"a":2}"#] {
            assert_eq!(serde_json::from_str::<Dictionary<String, i32>>(json).unwrap()["a"], 2);
            assert_eq!(*serde_json::from_str::<SortedList<String, i32>>(json).unwrap().get("a").unwrap(), 2);
        }
        assert!(serde_json::from_str::<Dictionary<String, i32>>("[]").unwrap_err().to_string().contains("a map"));
    }
}
