//! What the collection crates share: reading a collection through its
//! `FromIterator`. For writing, serde's `collect_seq` and `collect_map` do.

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, Serializer};
use std::fmt;
use std::marker::PhantomData;

/// Reads a sequence into a `C`.
pub fn deserialize_elements<'de, T, C, D>(deserializer: D) -> Result<C, D::Error>
where
    T: Deserialize<'de>,
    C: FromIterator<T>,
    D: Deserializer<'de>,
{
    deserializer.deserialize_seq(ElementsVisitor(PhantomData))
}

/// Reads a map into a `C`. How a key that comes twice is treated is up to
/// `C`; all of rustnet's dictionaries take the last one, like .NET.
pub fn deserialize_entries<'de, K, V, C, D>(deserializer: D) -> Result<C, D::Error>
where
    K: Deserialize<'de>,
    V: Deserialize<'de>,
    C: FromIterator<(K, V)>,
    D: Deserializer<'de>,
{
    deserializer.deserialize_map(EntriesVisitor(PhantomData))
}

/// Passes on what `next` reads and keeps the error it ends with.
struct Items<'a, F, E> {
    next: F,
    size_hint: usize,
    error: &'a mut Option<E>,
}

impl<T, E, F: FnMut() -> Result<Option<T>, E>> Iterator for Items<'_, F, E> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        if self.error.is_some() {
            return None;
        }
        (self.next)().unwrap_or_else(|error| {
            *self.error = Some(error);
            None
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.size_hint, None)
    }
}

fn collect<T, C: FromIterator<T>, E>(
    size_hint: Option<usize>,
    next: impl FnMut() -> Result<Option<T>, E>,
) -> Result<C, E> {
    // The hint may come from the data: allocate at most 1 MB for it.
    let limit = 1024 * 1024 / size_of::<T>().max(1);
    let mut error = None;
    let collection = Items { next, size_hint: size_hint.unwrap_or(0).min(limit), error: &mut error }.collect();
    match error {
        Some(error) => Err(error),
        None => Ok(collection),
    }
}

struct ElementsVisitor<T, C>(PhantomData<(T, C)>);

impl<'de, T: Deserialize<'de>, C: FromIterator<T>> Visitor<'de> for ElementsVisitor<T, C> {
    type Value = C;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a sequence")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<C, A::Error> {
        collect(access.size_hint(), || access.next_element())
    }
}

struct EntriesVisitor<K, V, C>(PhantomData<(K, V, C)>);

impl<'de, K: Deserialize<'de>, V: Deserialize<'de>, C: FromIterator<(K, V)>> Visitor<'de> for EntriesVisitor<K, V, C> {
    type Value = C;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<C, A::Error> {
        collect(access.size_hint(), || access.next_entry())
    }
}

/// Writes a stack from the top down in JSON, as .NET does, although it can't
/// be read back that way. Other formats get the order that reading expects:
/// the configuration binder, for one, writes and reads the options it binds.
pub fn serialize_stack<'a, T: Serialize + 'a, S: Serializer>(
    top_down: impl Iterator<Item = &'a T>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if super::is_json::<S::Error>() {
        return serializer.collect_seq(top_down);
    }
    let items: Vec<&T> = top_down.collect();
    serializer.collect_seq(items.into_iter().rev())
}

/// Implements `Serialize` for collections whose references are iterators, and
/// `Deserialize` for those with a `FromIterator`.
#[doc(hidden)]
#[macro_export]
macro_rules! __serialize_collection {
    ($(#[$doc:meta])* write elements [$($gen:tt)*] $t:ty, $iter:ident) => {
        $(#[$doc])*
        impl<$($gen)*> serde::Serialize for $t {
            fn serialize<__S: serde::Serializer>(&self, serializer: __S) -> Result<__S::Ok, __S::Error> {
                serializer.collect_seq(self.$iter())
            }
        }
    };
    ($(#[$doc:meta])* write entries [$($gen:tt)*] $t:ty, $iter:ident) => {
        $(#[$doc])*
        impl<$($gen)*> serde::Serialize for $t {
            fn serialize<__S: serde::Serializer>(&self, serializer: __S) -> Result<__S::Ok, __S::Error> {
                serializer.collect_map(self.$iter())
            }
        }
    };
    ($(#[$doc:meta])* read elements [$($gen:tt)*] $t:ty) => {
        $(#[$doc])*
        impl<'de, $($gen)*> serde::Deserialize<'de> for $t {
            fn deserialize<__D: serde::Deserializer<'de>>(deserializer: __D) -> Result<Self, __D::Error> {
                $crate::__serialization::deserialize_elements::<T, Self, __D>(deserializer)
            }
        }
    };
    ($(#[$doc:meta])* read entries [$($gen:tt)*] $t:ty) => {
        $(#[$doc])*
        impl<'de, $($gen)*> serde::Deserialize<'de> for $t {
            fn deserialize<__D: serde::Deserializer<'de>>(deserializer: __D) -> Result<Self, __D::Error> {
                $crate::__serialization::deserialize_entries::<K, V, Self, __D>(deserializer)
            }
        }
    };
}
