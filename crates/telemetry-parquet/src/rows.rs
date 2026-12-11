//! Flat rows: the unit the write-ahead log stores and the column buffers consume.

use std::hash::{Hash, Hasher};

use prost::Message;
use tinyobserve_telemetry::{
    self as telemetry, AnyValue, KeyValue, LogRecord, Number, Point, PointValue, Temporality,
};

#[derive(Clone, PartialEq, Message)]
struct Kv {
    #[prost(string, tag = "1")]
    key: String,
    #[prost(message, optional, tag = "2")]
    value: Option<Any>,
}

#[derive(Clone, PartialEq, Message)]
struct Any {
    #[prost(oneof = "any::Value", tags = "1, 2, 3, 4, 5, 6, 7")]
    value: Option<any::Value>,
}

mod any {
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
        Array(super::Array),
        #[prost(message, tag = "6")]
        Kvlist(super::KvList),
        #[prost(bytes = "vec", tag = "7")]
        Bytes(Vec<u8>),
    }
}

#[derive(Clone, PartialEq, Message)]
struct Array {
    #[prost(message, repeated, tag = "1")]
    values: Vec<Any>,
}

#[derive(Clone, PartialEq, Message)]
struct KvList {
    #[prost(message, repeated, tag = "1")]
    values: Vec<Kv>,
}

#[derive(Clone, PartialEq, Message)]
struct Quantile {
    #[prost(double, tag = "1")]
    quantile: f64,
    #[prost(double, tag = "2")]
    value: f64,
}

#[derive(Clone, PartialEq, Message)]
struct Summary {
    #[prost(uint64, tag = "1")]
    count: u64,
    #[prost(double, tag = "2")]
    sum: f64,
    #[prost(message, repeated, tag = "3")]
    quantiles: Vec<Quantile>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MetricRow {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub unit: String,
    #[prost(int64, tag = "3")]
    pub series: i64,
    #[prost(int64, tag = "4")]
    pub time: i64,
    #[prost(int64, tag = "5")]
    pub start_time: i64,
    #[prost(uint32, tag = "6")]
    pub flags: u32,
    #[prost(int32, tag = "7")]
    pub kind: i32,
    #[prost(int32, tag = "8")]
    pub temporality: i32,
    #[prost(bool, tag = "9")]
    pub monotonic: bool,
    #[prost(int64, optional, tag = "10")]
    pub int_value: Option<i64>,
    #[prost(double, optional, tag = "11")]
    pub real_value: Option<f64>,
    #[prost(uint64, optional, tag = "12")]
    pub h_count: Option<u64>,
    #[prost(double, optional, tag = "13")]
    pub h_sum: Option<f64>,
    #[prost(double, optional, tag = "14")]
    pub h_min: Option<f64>,
    #[prost(double, optional, tag = "15")]
    pub h_max: Option<f64>,
    #[prost(uint64, repeated, tag = "16")]
    pub h_counts: Vec<u64>,
    #[prost(double, repeated, tag = "17")]
    pub h_bounds: Vec<f64>,
    #[prost(bytes = "vec", optional, tag = "18")]
    pub summary: Option<Vec<u8>>,
    #[prost(bytes = "vec", tag = "19")]
    pub resource_attributes: Vec<u8>,
    #[prost(bytes = "vec", tag = "20")]
    pub attributes: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct LogRow {
    #[prost(int64, tag = "1")]
    pub time: i64,
    #[prost(int64, tag = "2")]
    pub observed: i64,
    #[prost(int32, tag = "3")]
    pub severity_number: i32,
    #[prost(string, tag = "4")]
    pub severity_text: String,
    #[prost(string, tag = "5")]
    pub scope_name: String,
    #[prost(string, tag = "6")]
    pub scope_version: String,
    #[prost(bytes = "vec", optional, tag = "7")]
    pub body: Option<Vec<u8>>,
    #[prost(bytes = "vec", tag = "8")]
    pub attributes: Vec<u8>,
    #[prost(bytes = "vec", tag = "9")]
    pub resource_attributes: Vec<u8>,
    #[prost(bytes = "vec", tag = "10")]
    pub trace_id: Vec<u8>,
    #[prost(bytes = "vec", tag = "11")]
    pub span_id: Vec<u8>,
    #[prost(uint32, tag = "12")]
    pub flags: u32,
}

fn any(value: &AnyValue) -> Any {
    use any::Value;
    Any {
        value: match value {
            AnyValue::Empty => None,
            AnyValue::String(v) => Some(Value::String(v.clone())),
            AnyValue::Bool(v) => Some(Value::Bool(*v)),
            AnyValue::Int(v) => Some(Value::Int(*v)),
            AnyValue::Double(v) => Some(Value::Double(*v)),
            AnyValue::Array(v) => Some(Value::Array(Array {
                values: v.iter().map(any).collect(),
            })),
            AnyValue::KeyValueList(v) => Some(Value::Kvlist(KvList {
                values: v.iter().map(kv).collect(),
            })),
            AnyValue::Bytes(v) => Some(Value::Bytes(v.clone())),
        },
    }
}

fn kv(pair: &KeyValue) -> Kv {
    Kv {
        key: pair.key.clone(),
        value: pair.value.as_ref().map(any),
    }
}

fn attributes(attributes: &[KeyValue]) -> Vec<u8> {
    KvList {
        values: attributes.iter().map(kv).collect(),
    }
    .encode_to_vec()
}

fn nanos(value: u64) -> i64 {
    telemetry::nanos_to_sql(value).unwrap_or(i64::MAX)
}

fn temporality(value: Temporality) -> i32 {
    match value {
        Temporality::Unspecified => 0,
        Temporality::Delta => 1,
        Temporality::Cumulative => 2,
    }
}

pub fn metric_row(point: &Point) -> MetricRow {
    let mut row = MetricRow {
        name: point.name.to_string(),
        unit: point.unit.to_string(),
        series: 0,
        time: nanos(point.time_unix_nano),
        start_time: nanos(point.start_time_unix_nano),
        flags: point.flags,
        resource_attributes: attributes(&point.resource_attributes),
        attributes: attributes(&point.attributes),
        ..MetricRow::default()
    };
    let number = |row: &mut MetricRow, value: Number| match value {
        Number::Int(v) => row.int_value = Some(v),
        Number::Double(v) => row.real_value = Some(v),
    };
    match &point.value {
        PointValue::Gauge(value) => number(&mut row, *value),
        PointValue::Sum {
            value,
            monotonic,
            temporality: t,
        } => {
            row.kind = 1;
            row.monotonic = *monotonic;
            row.temporality = temporality(*t);
            number(&mut row, *value);
        }
        PointValue::Histogram {
            histogram,
            temporality: t,
        } => {
            row.kind = 2;
            row.temporality = temporality(*t);
            row.h_count = Some(histogram.count);
            row.h_sum = histogram.sum;
            row.h_min = histogram.min;
            row.h_max = histogram.max;
            row.h_counts = histogram.buckets.counts().to_vec();
            row.h_bounds = histogram.buckets.bounds().to_vec();
        }
        PointValue::Summary(summary) => {
            row.kind = 3;
            row.summary = Some(
                Summary {
                    count: summary.count,
                    sum: summary.sum,
                    quantiles: summary
                        .quantiles
                        .iter()
                        .map(|&(quantile, value)| Quantile { quantile, value })
                        .collect(),
                }
                .encode_to_vec(),
            );
        }
    }
    let mut hasher = std::hash::DefaultHasher::new();
    (&row.name, &row.unit, row.kind).hash(&mut hasher);
    (&row.resource_attributes, &row.attributes).hash(&mut hasher);
    // Reinterprets the hash bits; only equality matters.
    #[allow(clippy::cast_possible_wrap)]
    {
        row.series = hasher.finish() as i64;
    }
    row
}

pub fn log_row(record: &LogRecord, received_unix_nano: u64) -> LogRow {
    let time = if record.time_unix_nano == 0 {
        received_unix_nano
    } else {
        record.time_unix_nano
    };
    LogRow {
        time: nanos(time),
        observed: nanos(record.observed_time_unix_nano),
        severity_number: record.severity_number,
        severity_text: record.severity_text.clone(),
        scope_name: record.scope_name.to_string(),
        scope_version: record.scope_version.to_string(),
        body: record.body.as_ref().map(|body| any(body).encode_to_vec()),
        attributes: attributes(&record.attributes),
        resource_attributes: attributes(&record.resource_attributes),
        trace_id: record.trace_id.clone(),
        span_id: record.span_id.clone(),
        flags: record.flags,
    }
}
