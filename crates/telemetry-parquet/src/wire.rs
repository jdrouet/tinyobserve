//! The `AnyValue` and attribute messages every signal stores, in the OTLP wire layout.

use prost::Message;
use tinyobserve_telemetry::{AnyValue, KeyValue};

use crate::Error;

#[derive(Clone, PartialEq, Message)]
pub(crate) struct WireKeyValue {
    #[prost(string, tag = "1")]
    pub key: String,
    #[prost(message, optional, tag = "2")]
    pub value: Option<WireAnyValue>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct WireAnyValue {
    #[prost(oneof = "any_value::Value", tags = "1, 2, 3, 4, 5, 6, 7")]
    pub value: Option<any_value::Value>,
}

pub(crate) mod any_value {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Value {
        #[prost(string, tag = "1")]
        String(String),
        #[prost(bool, tag = "2")]
        Bool(bool),
        #[prost(int64, tag = "3")]
        Int(i64),
        #[prost(double, tag = "4")]
        Double(f64),
        #[prost(message, tag = "5")]
        Array(super::ArrayValue),
        #[prost(message, tag = "6")]
        Kvlist(super::KeyValueList),
        #[prost(bytes = "vec", tag = "7")]
        Bytes(Vec<u8>),
    }
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct ArrayValue {
    #[prost(message, repeated, tag = "1")]
    pub values: Vec<WireAnyValue>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct KeyValueList {
    #[prost(message, repeated, tag = "1")]
    pub values: Vec<WireKeyValue>,
}

pub(crate) fn any_to_wire(value: &AnyValue) -> WireAnyValue {
    use any_value::Value;
    WireAnyValue {
        value: match value {
            AnyValue::Empty => None,
            AnyValue::String(v) => Some(Value::String(v.clone())),
            AnyValue::Bool(v) => Some(Value::Bool(*v)),
            AnyValue::Int(v) => Some(Value::Int(*v)),
            AnyValue::Double(v) => Some(Value::Double(*v)),
            AnyValue::Array(v) => Some(Value::Array(ArrayValue {
                values: v.iter().map(any_to_wire).collect(),
            })),
            AnyValue::KeyValueList(v) => Some(Value::Kvlist(KeyValueList {
                values: v.iter().map(key_value_to_wire).collect(),
            })),
            AnyValue::Bytes(v) => Some(Value::Bytes(v.clone())),
        },
    }
}

pub(crate) fn key_value_to_wire(kv: &KeyValue) -> WireKeyValue {
    WireKeyValue {
        key: kv.key.clone(),
        value: kv.value.as_ref().map(any_to_wire),
    }
}

pub(crate) fn any_from_wire(value: WireAnyValue) -> AnyValue {
    use any_value::Value;
    match value.value {
        None => AnyValue::Empty,
        Some(Value::String(v)) => AnyValue::String(v),
        Some(Value::Bool(v)) => AnyValue::Bool(v),
        Some(Value::Int(v)) => AnyValue::Int(v),
        Some(Value::Double(v)) => AnyValue::Double(v),
        Some(Value::Array(v)) => AnyValue::Array(v.values.into_iter().map(any_from_wire).collect()),
        Some(Value::Kvlist(v)) => {
            AnyValue::KeyValueList(v.values.into_iter().map(key_value_from_wire).collect())
        }
        Some(Value::Bytes(v)) => AnyValue::Bytes(v),
    }
}

pub(crate) fn key_value_from_wire(kv: WireKeyValue) -> KeyValue {
    KeyValue {
        key: kv.key,
        value: kv.value.map(any_from_wire),
    }
}

pub(crate) fn decode_attributes(blob: &[u8]) -> Result<Vec<KeyValue>, Error> {
    let list = KeyValueList::decode(blob)?;
    Ok(list.values.into_iter().map(key_value_from_wire).collect())
}
