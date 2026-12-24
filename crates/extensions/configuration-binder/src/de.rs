//! The serde `Deserializer` over a configuration tree merged with an
//! existing value.

use crate::BinderOptions;
use crate::error::BindError;
use crate::node::{BaseNode, ConfigNode};
use serde::de::{self, DeserializeSeed, IntoDeserializer, Visitor};
use std::any::type_name;
use std::cell::RefCell;

/// The `Option` types whose content cannot be made from an empty string.
///
/// .NET binds an empty string to a `Nullable<T>` as null, but to a `string`
/// as an empty string. Serde does not tell a deserializer what an `Option`
/// contains, and an `Option` that has begun to deserialize as `Some` cannot
/// become `None` anymore. So when the content of an `Option` rejects an empty
/// value, its type is recorded here, and [`deserialize_root`] starts over
/// with every such `Option` being `None`.
///
/// An `Option` that already has structured content is recorded apart. To keep
/// a collection's items they are deserialized again, which can fail for other
/// reasons, so there only an error marked `rejects_empty` counts.
///
/// Types are identified by the name of serde's visitor (visitors are not
/// `'static`, so they have no `TypeId`).
#[derive(Default)]
pub(crate) struct NullWhenEmpty(RefCell<Vec<(&'static str, bool)>>);

impl NullWhenEmpty {
    /// Deserializes an `Option` that is set to an empty value.
    /// `has_content`: it already holds a struct, a collection or an enum
    /// variant with data.
    fn deserialize<'de, V: Visitor<'de>, D: de::Deserializer<'de, Error = BindError>>(
        &self,
        visitor: V,
        content: D,
        has_content: bool,
    ) -> Result<V::Value, BindError> {
        let option = (type_name::<V>(), has_content);
        if self.0.borrow().contains(&option) {
            return visitor.visit_none();
        }
        let result = visitor.visit_some(content);
        if let Err(e) = &result {
            if (!has_content || e.rejects_empty) && !self.0.borrow().contains(&option) {
                self.0.borrow_mut().push(option);
            }
        }
        result
    }
}

/// Runs `deserialize`, and again for as long as it fails after finding more
/// `Option` types that an empty value makes `None`. That is at most once for
/// each such type (twice if some have content), however many values there are.
pub(crate) fn deserialize_root<T>(
    mut deserialize: impl FnMut(&NullWhenEmpty) -> Result<T, BindError>,
) -> Result<T, BindError> {
    let nulls = NullWhenEmpty::default();
    loop {
        let known = nulls.0.borrow().len();
        let result = deserialize(&nulls);
        if result.is_ok() || nulls.0.borrow().len() == known {
            return result;
        }
    }
}

fn child_path(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_owned() } else { format!("{path}:{key}") }
}

/// Folds a key for matching against a field name: case-insensitive, and
/// `_` / `-` ignored, so `SmtpHost`, `smtpHost` and `smtp-host` all match
/// a `smtp_host` field.
fn normalized(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().filter(|c| *c != '_' && *c != '-').flat_map(char::to_lowercase)
}

fn matches_field(key: &str, field: &str) -> bool {
    key.eq_ignore_ascii_case(field) || normalized(key).eq(normalized(field))
}

/// A configuration value (or key) being converted to a scalar.
pub(crate) struct ScalarDe<'a> {
    pub value: &'a str,
    pub path: &'a str,
    pub nulls: &'a NullWhenEmpty,
}

impl ScalarDe<'_> {
    fn parse<T: std::str::FromStr>(&self, type_name: &str) -> Result<T, BindError>
    where
        T::Err: std::fmt::Display,
    {
        self.value.trim().parse::<T>().map_err(|e| BindError::conversion(self.path, type_name, e))
    }

    fn parse_bool(&self) -> Result<bool, BindError> {
        let v = self.value.trim();
        if v.eq_ignore_ascii_case("true") {
            Ok(true)
        } else if v.eq_ignore_ascii_case("false") {
            Ok(false)
        } else {
            Err(BindError::conversion(
                self.path,
                "bool",
                format!("String '{v}' was not recognized as a valid Boolean."),
            ))
        }
    }
}

macro_rules! parse_scalars {
    ($($m:ident => $visit:ident : $t:ty),*) => {$(
        fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
            visitor.$visit(self.parse::<$t>(stringify!($t))?)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for ScalarDe<'_> {
    type Error = BindError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_str(self.value)
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_bool(self.parse_bool()?)
    }

    parse_scalars!(
        deserialize_i8 => visit_i8: i8, deserialize_i16 => visit_i16: i16, deserialize_i32 => visit_i32: i32,
        deserialize_i64 => visit_i64: i64, deserialize_i128 => visit_i128: i128,
        deserialize_u8 => visit_u8: u8, deserialize_u16 => visit_u16: u16, deserialize_u32 => visit_u32: u32,
        deserialize_u64 => visit_u64: u64, deserialize_u128 => visit_u128: u128,
        deserialize_f32 => visit_f32: f32, deserialize_f64 => visit_f64: f64
    );

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        let mut chars = self.value.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => visitor.visit_char(c),
            _ => Err(BindError::conversion(self.path, "char", "String must be exactly one character long.")),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_str(self.value)
    }
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_string(self.value.to_owned())
    }
    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_bytes(self.value.as_bytes())
    }
    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_byte_buf(self.value.as_bytes().to_vec())
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        if self.value.is_empty() { self.nulls.deserialize(visitor, self, false) } else { visitor.visit_some(self) }
    }
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        let trimmed = self.value.trim();
        let variant = variants.iter().find(|v| matches_field(trimmed, v)).copied().unwrap_or(trimmed);
        visitor.visit_enum(variant.to_owned().into_deserializer())
    }
    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_str(self.value)
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }

    serde::forward_to_deserialize_any! { seq tuple tuple_struct map struct }
}

/// A node of the merged tree: the existing value (`base`) overlaid with
/// the configuration (`config`).
#[derive(Clone, Copy)]
pub(crate) struct Src<'a> {
    pub base: Option<&'a BaseNode>,
    pub config: Option<&'a ConfigNode>,
    pub options: &'a BinderOptions,
    pub nulls: &'a NullWhenEmpty,
}

pub(crate) struct NodeDe<'a> {
    src: Src<'a>,
    path: String,
    /// This is the content of an `Option`.
    optional: bool,
}

impl<'a> NodeDe<'a> {
    pub(crate) fn new(src: Src<'a>, path: String) -> Self {
        Self { src, path, optional: false }
    }

    /// Configured, but as an empty string.
    fn is_empty(&self) -> bool {
        self.src.config.is_some_and(|c| c.value.as_deref() == Some("") && c.children.is_empty())
    }

    /// Fails for an `Option` of a struct or tuple that is set to an empty
    /// value, which makes the `Option` `None`: even if all the fields have
    /// defaults, and even if it has a value now.
    fn reject_empty(&self, type_name: &str) -> Result<(), BindError> {
        if self.optional && self.is_empty() {
            let error = BindError::conversion(&self.path, type_name, "The configuration section has an empty value.");
            return Err(error.rejects_empty(true));
        }
        Ok(())
    }

    fn scalar(&self) -> Option<&'a str> {
        if let Some(v) = self.src.config.and_then(|c| c.value.as_deref()) {
            return Some(v);
        }
        match self.src.base {
            Some(BaseNode::Scalar(s)) => Some(s),
            _ => None,
        }
    }

    fn exists(&self) -> bool {
        self.src.config.is_some_and(ConfigNode::exists)
            || matches!(self.src.base, Some(b) if !matches!(b, BaseNode::Null))
    }

    fn require_scalar(&self, type_name: &str) -> Result<ScalarDe<'_>, BindError> {
        match self.scalar() {
            Some(value) => Ok(ScalarDe { value, path: &self.path, nulls: self.src.nulls }),
            None => Err(BindError::conversion(&self.path, type_name, "The configuration section has no value.")),
        }
    }

    fn child(&self, key: &str, base: Option<&'a BaseNode>, config: Option<&'a ConfigNode>) -> NodeDe<'a> {
        NodeDe::new(Src { base, config, ..self.src }, child_path(&self.path, key))
    }

    /// Children for a sequence: the existing elements, then the
    /// configured ones (in key order), as .NET does when binding collections.
    fn seq_items(&self) -> Vec<NodeDe<'a>> {
        let mut items = Vec::new();
        if let Some(BaseNode::Seq(base)) = self.src.base {
            for (i, b) in base.iter().enumerate() {
                items.push(self.child(&i.to_string(), Some(b), None));
            }
        }
        if let Some(config) = self.src.config {
            for (key, c) in &config.children {
                items.push(self.child(key, None, Some(c)));
            }
        }
        items
    }

    /// Children for a fixed-length sequence (tuple, array): the configured
    /// element at index `i` replaces the existing one, since the length
    /// cannot grow. Configured keys that are not an index below `len` are
    /// unknown configuration.
    fn tuple_items(&self, len: usize) -> Result<Vec<NodeDe<'a>>, BindError> {
        let mut slots: Vec<(Option<&'a BaseNode>, Option<&'a ConfigNode>)> = vec![(None, None); len];
        if let Some(BaseNode::Seq(base)) = self.src.base {
            for (slot, b) in slots.iter_mut().zip(base) {
                slot.0 = Some(b);
            }
        }
        let mut unknown = Vec::new();
        if let Some(config) = self.src.config {
            for (key, c) in &config.children {
                match key.parse::<usize>() {
                    Ok(i) if i < len && key.bytes().all(|b| b.is_ascii_digit()) => slots[i].1 = Some(c),
                    _ => unknown.push(key.clone()),
                }
            }
        }
        if self.src.options.error_on_unknown_configuration && !unknown.is_empty() {
            return Err(BindError::unknown(&self.path, &format!("a sequence of length {len}"), &unknown));
        }
        Ok(slots.into_iter().enumerate().map(|(i, (b, c))| self.child(&i.to_string(), b, c)).collect())
    }

    /// Children for a map: existing entries, overlaid by configured entries
    /// with the same key (ignoring case), then new configured entries.
    fn map_entries(&self) -> Vec<(String, NodeDe<'a>)> {
        let mut entries: Vec<(String, Option<&'a BaseNode>, Option<&'a ConfigNode>)> = match self.src.base {
            Some(BaseNode::Map(m)) => m.iter().map(|(k, b)| (k.clone(), Some(b), None)).collect(),
            _ => Vec::new(),
        };
        if let Some(config) = self.src.config {
            for (key, c) in &config.children {
                let found = entries
                    .iter()
                    .position(|(k, _, _)| k == key)
                    .or_else(|| entries.iter().position(|(k, _, _)| k.eq_ignore_ascii_case(key)));
                match found {
                    Some(i) => entries[i].2 = Some(c),
                    None => entries.push((key.clone(), None, Some(c))),
                }
            }
        }
        entries.into_iter().map(|(k, b, c)| (k.clone(), self.child(&k, b, c))).collect()
    }

    /// Children for a struct: configured keys are matched to field names
    /// ignoring case, `_` and `-`.
    fn struct_entries(
        &self,
        fields: &'static [&'static str],
        type_name: &str,
    ) -> Result<Vec<(String, NodeDe<'a>)>, BindError> {
        // (field name, existing value, configured value, configured key spelling)
        type Entry<'a> = (String, Option<&'a BaseNode>, Option<&'a ConfigNode>, Option<&'a str>);
        // Only fields serde deserializes: a `#[serde(skip_deserializing)]`
        // field is serialized but must not be handed back (it would be an
        // unknown field under `deny_unknown_fields`).
        let mut entries: Vec<Entry<'a>> = match self.src.base {
            Some(BaseNode::Map(m)) => m
                .iter()
                .filter(|(k, _)| fields.contains(&k.as_str()))
                .map(|(k, b)| (k.clone(), Some(b), None, None))
                .collect(),
            _ => Vec::new(),
        };
        let mut unknown = Vec::new();
        if let Some(config) = self.src.config {
            for (key, c) in &config.children {
                let field = fields.iter().find(|f| *f == key).or_else(|| fields.iter().find(|f| matches_field(key, f)));
                let name = match field {
                    Some(f) => (*f).to_owned(),
                    None => {
                        unknown.push(key.clone());
                        key.clone()
                    }
                };
                match entries.iter().position(|e| e.0 == name) {
                    Some(i) => {
                        entries[i].2 = Some(c);
                        entries[i].3 = Some(key);
                    }
                    None => entries.push((name, None, Some(c), Some(key))),
                }
            }
        }
        if self.src.options.error_on_unknown_configuration && !unknown.is_empty() {
            return Err(BindError::unknown(&self.path, type_name, &unknown));
        }
        Ok(entries
            .into_iter()
            .map(|(name, b, c, key)| {
                let child = self.child(key.unwrap_or(&name), b, c);
                (name, child)
            })
            .collect())
    }
}

macro_rules! node_scalars {
    ($($m:ident: $t:literal),*) => {$(
        fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
            self.require_scalar($t)?.$m(visitor)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for NodeDe<'_> {
    type Error = BindError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        if let Some(BaseNode::Seq(_) | BaseNode::Map(_)) = self.src.base {
            self.reject_empty("any")?;
        }
        match self.src.base {
            Some(BaseNode::Seq(_)) => return self.deserialize_seq(visitor),
            Some(BaseNode::Map(_)) => return self.deserialize_map(visitor),
            _ => {}
        }
        match self.src.config {
            Some(c) if !c.children.is_empty() => {
                let is_array = c.children.iter().enumerate().all(|(i, (k, _))| k.parse::<usize>().ok() == Some(i));
                if is_array { self.deserialize_seq(visitor) } else { self.deserialize_map(visitor) }
            }
            _ => match self.scalar() {
                Some(v) => visitor.visit_str(v),
                None => visitor.visit_none(),
            },
        }
    }

    node_scalars!(deserialize_bool: "bool", deserialize_i8: "i8", deserialize_i16: "i16", deserialize_i32: "i32",
        deserialize_i64: "i64", deserialize_i128: "i128", deserialize_u8: "u8", deserialize_u16: "u16",
        deserialize_u32: "u32", deserialize_u64: "u64", deserialize_u128: "u128", deserialize_f32: "f32",
        deserialize_f64: "f64", deserialize_char: "char", deserialize_string: "String",
        deserialize_identifier: "String");

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        // An empty string is a relative URI, but .NET's UriTypeConverter
        // makes it null. By name, because `V::Value` isn't `'static` and this
        // crate doesn't use rustnet-uri.
        if type_name::<V::Value>() == "rustnet_uri::Uri" {
            self.reject_empty("System.Uri")?;
        }
        self.require_scalar("String")?.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        self.deserialize_byte_buf(visitor)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        match self.scalar() {
            Some(v) if self.src.config.is_some_and(|c| c.children.is_empty()) => {
                visitor.visit_byte_buf(v.as_bytes().to_vec())
            }
            _ => self.deserialize_seq(visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        if !self.exists() {
            return visitor.visit_none();
        }
        let content = NodeDe { optional: true, ..self };
        if !content.is_empty() {
            return visitor.visit_some(content);
        }
        let has_content = matches!(content.src.base, Some(BaseNode::Map(_) | BaseNode::Seq(_)));
        content.src.nulls.deserialize(visitor, content, has_content)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_seq(SeqAccess { items: self.seq_items().into_iter() })
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, BindError> {
        self.reject_empty("tuple")?;
        visitor.visit_seq(SeqAccess { items: self.tuple_items(len)?.into_iter() })
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, BindError> {
        self.deserialize_tuple(len, visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_map(MapAccess { entries: self.map_entries().into_iter(), value: None, typed_keys: true })
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        self.reject_empty(name)?;
        let entries = self.struct_entries(fields, name)?;
        let merged = self.src.base.is_some();
        visitor.visit_map(MapAccess { entries: entries.into_iter(), value: None, typed_keys: false }).map_err(|e| {
            // Merging with the existing value hands serde the field under its
            // primary name; a configured `#[serde(alias)]` then duplicates it.
            if merged && e.message().starts_with("duplicate field") {
                e.with_hint(
                    "a field set through a #[serde(alias)] cannot be bound into an existing value; \
                     use the field's name in configuration, or deserialize::<T>()",
                )
            } else {
                e
            }
        })
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        let config_children = self.src.config.map_or(&[][..], |c| &c.children[..]);
        // A section with one child is a variant with data: `{ "Tcp": { "Port": 80 } }`.
        if config_children.len() == 1 && self.src.config.is_some_and(|c| c.value.is_none()) {
            let (key, c) = &config_children[0];
            let variant = variants.iter().find(|v| matches_field(key, v)).copied().unwrap_or(key.as_str());
            let base = match self.src.base {
                Some(BaseNode::Map(m)) if m.len() == 1 && m[0].0 == variant => Some(&m[0].1),
                _ => None,
            };
            let content = self.child(key, base, Some(c));
            return visitor.visit_enum(EnumAccess { variant: variant.to_owned(), content: Some(content) });
        }
        if self.src.config.is_none_or(|c| c.value.is_none()) {
            if let Some(BaseNode::Map(m)) = self.src.base {
                if let [(variant, base)] = &m[..] {
                    let content = self.child(variant, Some(base), None);
                    return visitor.visit_enum(EnumAccess { variant: variant.clone(), content: Some(content) });
                }
            }
        }
        let empty = self.is_empty();
        self.require_scalar(name)?.deserialize_enum(name, variants, visitor).map_err(|e| e.rejects_empty(empty))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }
}

struct SeqAccess<'a> {
    items: std::vec::IntoIter<NodeDe<'a>>,
}

impl<'de> de::SeqAccess<'de> for SeqAccess<'_> {
    type Error = BindError;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, BindError> {
        match self.items.next() {
            Some(item) => {
                let path = item.path.clone();
                seed.deserialize(item).map(Some).map_err(|e| e.at(&path))
            }
            None => Ok(None),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len())
    }
}

struct MapAccess<'a> {
    entries: std::vec::IntoIter<(String, NodeDe<'a>)>,
    value: Option<NodeDe<'a>>,
    typed_keys: bool,
}

impl<'de> de::MapAccess<'de> for MapAccess<'_> {
    type Error = BindError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, BindError> {
        match self.entries.next() {
            Some((key, value)) => {
                let result = if self.typed_keys {
                    seed.deserialize(ScalarDe { value: &key, path: &value.path, nulls: value.src.nulls })
                } else {
                    seed.deserialize(de::value::StrDeserializer::<BindError>::new(&key))
                };
                self.value = Some(value);
                result.map(Some)
            }
            None => Ok(None),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, BindError> {
        let value = self.value.take().expect("next_value_seed is called after next_key_seed");
        let path = value.path.clone();
        seed.deserialize(value).map_err(|e| e.at(&path))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.entries.len())
    }
}

struct EnumAccess<'a> {
    variant: String,
    content: Option<NodeDe<'a>>,
}

impl<'de, 'a> de::EnumAccess<'de> for EnumAccess<'a> {
    type Error = BindError;
    type Variant = VariantAccess<'a>;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, VariantAccess<'a>), BindError> {
        let value = seed.deserialize(de::value::StringDeserializer::<BindError>::new(self.variant))?;
        Ok((value, VariantAccess { content: self.content }))
    }
}

struct VariantAccess<'a> {
    content: Option<NodeDe<'a>>,
}

impl<'de> de::VariantAccess<'de> for VariantAccess<'_> {
    type Error = BindError;

    fn unit_variant(self) -> Result<(), BindError> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, BindError> {
        match self.content {
            Some(c) => seed.deserialize(c),
            None => Err(de::Error::invalid_type(de::Unexpected::UnitVariant, &"newtype variant")),
        }
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, BindError> {
        match self.content {
            Some(c) => de::Deserializer::deserialize_seq(c, visitor),
            None => Err(de::Error::invalid_type(de::Unexpected::UnitVariant, &"tuple variant")),
        }
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        match self.content {
            Some(c) => de::Deserializer::deserialize_struct(c, "", fields, visitor),
            None => Err(de::Error::invalid_type(de::Unexpected::UnitVariant, &"struct variant")),
        }
    }
}
