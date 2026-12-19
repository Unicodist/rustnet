//! The two trees a bind reads from: the configuration, and the existing
//! value being bound into.

use crate::error::BindError;
use rustnet_extensions_configuration_abstractions::IConfiguration;
use serde::ser::{self, Serialize};

/// A snapshot of a configuration subtree.
#[derive(Debug, Default)]
pub(crate) struct ConfigNode {
    pub value: Option<String>,
    pub children: Vec<(String, ConfigNode)>,
}

impl ConfigNode {
    pub(crate) fn snapshot(config: &dyn IConfiguration) -> Self {
        let value = config.as_section().and_then(|s| s.value());
        let children = config
            .get_children()
            .iter()
            .map(|c| (c.key().to_owned(), Self::snapshot(c.upcast_configuration())))
            .collect();
        Self { value, children }
    }

    pub(crate) fn exists(&self) -> bool {
        self.value.is_some() || !self.children.is_empty()
    }
}

/// The existing value, serialized: what `bind` merges the configuration into.
#[derive(Debug, Clone)]
pub(crate) enum BaseNode {
    Null,
    Scalar(String),
    Seq(Vec<BaseNode>),
    Map(Vec<(String, BaseNode)>),
}

impl BaseNode {
    pub(crate) fn of<T: Serialize + ?Sized>(value: &T) -> Result<Self, BindError> {
        value.serialize(NodeSerializer)
    }
}

pub(crate) struct NodeSerializer;

macro_rules! scalar {
    ($($m:ident: $t:ty),*) => {$(
        fn $m(self, v: $t) -> Result<BaseNode, BindError> {
            Ok(BaseNode::Scalar(v.to_string()))
        }
    )*};
}

impl ser::Serializer for NodeSerializer {
    type Ok = BaseNode;
    type Error = BindError;
    type SerializeSeq = SeqNode;
    type SerializeTuple = SeqNode;
    type SerializeTupleStruct = SeqNode;
    type SerializeTupleVariant = VariantNode<SeqNode>;
    type SerializeMap = MapNode;
    type SerializeStruct = MapNode;
    type SerializeStructVariant = VariantNode<MapNode>;

    scalar!(serialize_bool: bool, serialize_i8: i8, serialize_i16: i16, serialize_i32: i32, serialize_i64: i64,
        serialize_i128: i128, serialize_u8: u8, serialize_u16: u16, serialize_u32: u32, serialize_u64: u64,
        serialize_u128: u128, serialize_f32: f32, serialize_f64: f64, serialize_char: char, serialize_str: &str);

    fn serialize_bytes(self, v: &[u8]) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Seq(v.iter().map(|b| BaseNode::Scalar(b.to_string())).collect()))
    }
    fn serialize_none(self) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Null)
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<BaseNode, BindError> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Null)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Null)
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Scalar(variant.to_owned()))
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<BaseNode, BindError> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Map(vec![(variant.to_owned(), value.serialize(NodeSerializer)?)]))
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<SeqNode, BindError> {
        Ok(SeqNode(Vec::with_capacity(len.unwrap_or(0))))
    }
    fn serialize_tuple(self, len: usize) -> Result<SeqNode, BindError> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<SeqNode, BindError> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<VariantNode<SeqNode>, BindError> {
        Ok(VariantNode { variant, inner: SeqNode(Vec::with_capacity(len)) })
    }
    fn serialize_map(self, len: Option<usize>) -> Result<MapNode, BindError> {
        Ok(MapNode { entries: Vec::with_capacity(len.unwrap_or(0)), key: None })
    }
    fn serialize_struct(self, _: &'static str, len: usize) -> Result<MapNode, BindError> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<VariantNode<MapNode>, BindError> {
        Ok(VariantNode { variant, inner: MapNode { entries: Vec::with_capacity(len), key: None } })
    }
}

pub(crate) struct SeqNode(Vec<BaseNode>);

impl ser::SerializeSeq for SeqNode {
    type Ok = BaseNode;
    type Error = BindError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), BindError> {
        self.0.push(value.serialize(NodeSerializer)?);
        Ok(())
    }
    fn end(self) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Seq(self.0))
    }
}

impl ser::SerializeTuple for SeqNode {
    type Ok = BaseNode;
    type Error = BindError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), BindError> {
        ser::SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<BaseNode, BindError> {
        ser::SerializeSeq::end(self)
    }
}

impl ser::SerializeTupleStruct for SeqNode {
    type Ok = BaseNode;
    type Error = BindError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), BindError> {
        ser::SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<BaseNode, BindError> {
        ser::SerializeSeq::end(self)
    }
}

pub(crate) struct MapNode {
    entries: Vec<(String, BaseNode)>,
    key: Option<String>,
}

impl ser::SerializeMap for MapNode {
    type Ok = BaseNode;
    type Error = BindError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), BindError> {
        match key.serialize(NodeSerializer)? {
            BaseNode::Scalar(k) => {
                self.key = Some(k);
                Ok(())
            }
            _ => Err(<BindError as ser::Error>::custom(
                "configuration keys must be strings, numbers or unit enum variants",
            )),
        }
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), BindError> {
        let key = self.key.take().unwrap_or_default();
        self.entries.push((key, value.serialize(NodeSerializer)?));
        Ok(())
    }
    fn end(self) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Map(self.entries))
    }
}

impl ser::SerializeStruct for MapNode {
    type Ok = BaseNode;
    type Error = BindError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<(), BindError> {
        self.entries.push((key.to_owned(), value.serialize(NodeSerializer)?));
        Ok(())
    }
    fn end(self) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Map(self.entries))
    }
}

pub(crate) struct VariantNode<I> {
    variant: &'static str,
    inner: I,
}

impl ser::SerializeTupleVariant for VariantNode<SeqNode> {
    type Ok = BaseNode;
    type Error = BindError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), BindError> {
        ser::SerializeSeq::serialize_element(&mut self.inner, value)
    }
    fn end(self) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Map(vec![(self.variant.to_owned(), ser::SerializeSeq::end(self.inner)?)]))
    }
}

impl ser::SerializeStructVariant for VariantNode<MapNode> {
    type Ok = BaseNode;
    type Error = BindError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<(), BindError> {
        ser::SerializeStruct::serialize_field(&mut self.inner, key, value)
    }
    fn end(self) -> Result<BaseNode, BindError> {
        Ok(BaseNode::Map(vec![(self.variant.to_owned(), ser::SerializeStruct::end(self.inner)?)]))
    }
}
