//! `serde` support: a moment-in-time copy, as `to_array` makes it.

use crate::{ConcurrentBag, ConcurrentDictionary, ConcurrentQueue, ConcurrentStack};
use rustnet_system::__serialization::serialize_stack;
use rustnet_system::__serialize_collection as collection;
use serde::{Deserialize, Serialize, Serializer};
use std::hash::{BuildHasher, Hash};

collection!(write elements [T: Serialize + Clone] ConcurrentBag<T>, to_array);
collection!(read elements [T: Deserialize<'de>] ConcurrentBag<T>);

collection!(write elements [T: Serialize + Clone] ConcurrentQueue<T>, to_array);
collection!(read elements [T: Deserialize<'de>] ConcurrentQueue<T>);

/// Writes the top of the stack first in JSON, like `System.Text.Json`.
/// Reading pushes the elements in order, so a stack that is written to JSON
/// and read again is upside down, as it is in .NET. Other formats keep the
/// order.
///
/// Needs the `serde` feature.
impl<T: Serialize + Clone> Serialize for ConcurrentStack<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_stack(self.to_array().iter(), serializer)
    }
}
collection!(
    /// Pushes the elements in order: the last one is on top.
    ///
    /// Needs the `serde` feature.
    read elements [T: Deserialize<'de>] ConcurrentStack<T>
);

collection!(
    write entries [K: Serialize + Eq + Hash + Clone, V: Serialize + Clone, S: BuildHasher]
    ConcurrentDictionary<K, V, S>, to_array
);
collection!(
    /// A key that comes twice gets the last value, as in .NET.
    ///
    /// Needs the `serde` feature.
    read entries [K: Deserialize<'de> + Eq + Hash, V: Deserialize<'de>] ConcurrentDictionary<K, V>
);

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;

    #[test]
    fn elements_and_entries() {
        let queue: ConcurrentQueue<i32> = serde_json::from_str("[3,1,2]").unwrap();
        assert_eq!(serde_json::to_string(&queue).unwrap(), "[3,1,2]");
        let stack: ConcurrentStack<i32> = serde_json::from_str("[1,2,3]").unwrap();
        assert_eq!(serde_json::to_string(&stack).unwrap(), "[3,2,1]");
        let bag: ConcurrentBag<i32> = serde_json::from_str("[1]").unwrap();
        assert_eq!(serde_json::to_string(&bag).unwrap(), "[1]");
        let dictionary: ConcurrentDictionary<String, i32> = serde_json::from_str(r#"{"a":1,"a":2}"#).unwrap();
        assert_eq!(serde_json::to_string(&dictionary).unwrap(), r#"{"a":2}"#);
        assert!(serde_json::from_str::<ConcurrentQueue<i32>>("[1,true]").is_err());
    }
}
