//! What kind of value a type is, asked through `serde`: .NET binds simple
//! types from the query string and complex ones from the body.

use serde::de::{self, DeserializeOwned, DeserializeSeed, EnumAccess, VariantAccess, Visitor};
use serde::forward_to_deserialize_any;
use std::cell::Cell;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Text, a number, an enum without data or a `System` type.
    Simple,
    /// A list or tuple.
    Collection,
    /// A struct or map.
    Object,
    /// A type that takes any JSON, such as an untagged enum.
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shape {
    pub kind: Kind,
    /// `Option<...>`
    pub optional: bool,
}

/// Starts to deserialize a `T` to see what it asks for.
pub(crate) fn shape_of<T: DeserializeOwned>() -> Shape {
    let probe = |variant| {
        let found = Found { kind: Cell::new(None), optional: Cell::new(false), variant, variants: Cell::new(0) };
        let _ = T::deserialize(Probe(&found));
        found
    };
    let found = probe(0);
    // An enum is simple if all its variants are.
    let mut kind = found.kind.get();
    for variant in 1..found.variants.get() {
        if kind != Some(Kind::Simple) {
            break;
        }
        kind = probe(variant).kind.get();
    }
    Shape { kind: kind.unwrap_or(Kind::Object), optional: found.optional.get() }
}

struct Found {
    kind: Cell<Option<Kind>>,
    optional: Cell<bool>,
    /// The enum variant to look at.
    variant: usize,
    variants: Cell<usize>,
}

/// Ends the deserialization; the answer is in [`Found`].
#[derive(Debug)]
struct Stop;

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("no value")
    }
}

impl std::error::Error for Stop {}

impl de::Error for Stop {
    fn custom<T: fmt::Display>(_message: T) -> Self {
        Self
    }
}

#[derive(Clone, Copy)]
struct Probe<'f>(&'f Found);

impl Probe<'_> {
    fn is<R>(self, kind: Kind) -> Result<R, Stop> {
        // The first answer counts: a type may try others after it.
        if self.0.kind.get().is_none() {
            self.0.kind.set(Some(kind));
        }
        Err(Stop)
    }
}

macro_rules! kinds {
    ($kind:ident: $($method:ident)*) => {
        $(fn $method<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Stop> {
            self.is(Kind::$kind)
        })*
    };
}

impl<'de> de::Deserializer<'de> for Probe<'_> {
    type Error = Stop;

    kinds! { Simple:
        deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128 deserialize_f32
        deserialize_f64 deserialize_char deserialize_str deserialize_string
    }
    kinds! { Collection: deserialize_seq }
    kinds! { Object:
        deserialize_map deserialize_bytes deserialize_byte_buf deserialize_unit deserialize_identifier
        deserialize_ignored_any
    }

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Stop> {
        // `Guid`, `DateTime`, `Decimal` and the like accept more than text.
        let name = std::any::type_name::<V::Value>();
        let is_system = name.starts_with("rustnet_system::") || name.starts_with("rustnet_uri::");
        self.is(if is_system { Kind::Simple } else { Kind::Any })
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Stop> {
        if self.0.kind.get().is_none() {
            self.0.optional.set(true);
        }
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _name: &'static str, visitor: V) -> Result<V::Value, Stop> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, _name: &'static str, _visitor: V) -> Result<V::Value, Stop> {
        self.is(Kind::Object)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, _visitor: V) -> Result<V::Value, Stop> {
        self.is(Kind::Collection)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        _visitor: V,
    ) -> Result<V::Value, Stop> {
        self.is(Kind::Collection)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        _visitor: V,
    ) -> Result<V::Value, Stop> {
        self.is(Kind::Object)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Stop> {
        self.0.variants.set(variants.len());
        match variants.get(self.0.variant) {
            Some(name) => visitor.visit_enum(Variant { name, probe: self }),
            None => self.is(Kind::Simple),
        }
    }
}

struct Variant<'f> {
    name: &'static str,
    probe: Probe<'f>,
}

struct VariantName(&'static str);

impl<'de> de::Deserializer<'de> for VariantName {
    type Error = Stop;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Stop> {
        visitor.visit_borrowed_str(self.0)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit unit_struct
        newtype_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de> EnumAccess<'de> for Variant<'_> {
    type Error = Stop;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), Stop> {
        Ok((seed.deserialize(VariantName(self.name))?, self))
    }
}

impl<'de> VariantAccess<'de> for Variant<'_> {
    type Error = Stop;

    fn unit_variant(self) -> Result<(), Stop> {
        self.probe.is(Kind::Simple)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _seed: T) -> Result<T::Value, Stop> {
        self.probe.is(Kind::Object)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, _visitor: V) -> Result<V::Value, Stop> {
        self.probe.is(Kind::Object)
    }

    fn struct_variant<V: Visitor<'de>>(self, _fields: &'static [&'static str], _visitor: V) -> Result<V::Value, Stop> {
        self.probe.is(Kind::Object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::{DateTime, DayOfWeek, Decimal, Guid};
    use serde::Deserialize;
    use std::collections::HashMap;

    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct Todo {
        id: u32,
    }
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct Id(u64);
    #[derive(Deserialize)]
    #[allow(dead_code)]
    #[serde(transparent)]
    struct Many {
        items: Vec<Todo>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    enum Sort {
        #[serde(rename = "new")]
        Newest,
        Price,
    }
    #[derive(Deserialize)]
    #[allow(dead_code)]
    enum Shipping {
        Pickup,
        Courier { address: String },
    }
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct Flat {
        #[serde(flatten)]
        todo: Todo,
    }
    #[derive(Deserialize)]
    #[allow(dead_code)]
    #[serde(untagged)]
    enum Either {
        Number(u32),
        Text(String),
    }

    fn kind<T: DeserializeOwned>() -> Kind {
        shape_of::<T>().kind
    }

    #[test]
    fn shapes() {
        assert_eq!(shape_of::<u32>(), Shape { kind: Kind::Simple, optional: false });
        assert_eq!(shape_of::<Option<String>>(), Shape { kind: Kind::Simple, optional: true });
        assert_eq!(shape_of::<Option<Todo>>(), Shape { kind: Kind::Object, optional: true });
        assert_eq!(shape_of::<Vec<Option<u32>>>(), Shape { kind: Kind::Collection, optional: false });
        for simple in [
            kind::<bool>(),
            kind::<char>(),
            kind::<Id>(),
            kind::<Sort>(),
            kind::<Box<f64>>(),
            kind::<Guid>(),
            kind::<DateTime>(),
            kind::<Option<Decimal>>(),
            kind::<DayOfWeek>(),
            kind::<std::net::IpAddr>(),
            kind::<std::path::PathBuf>(),
        ] {
            assert_eq!(simple, Kind::Simple);
        }
        for collection in [kind::<Many>(), kind::<(u32, u32)>(), kind::<[u8; 4]>()] {
            assert_eq!(collection, Kind::Collection);
        }
        for object in [kind::<Todo>(), kind::<HashMap<String, u32>>(), kind::<Shipping>(), kind::<Flat>(), kind::<()>()]
        {
            assert_eq!(object, Kind::Object);
        }
        for any in [kind::<Either>(), kind::<serde_json::Value>()] {
            assert_eq!(any, Kind::Any);
        }
    }
}
