//! The private prost types of the WAL and the segment footer blobs (ADR 0003).

use prost::Message;
use prost::bytes::Bytes;
use tinyobserve_telemetry::{
    self as telemetry, AnyValue, KeyValue, MetricKind, Number, Point, PointValue, QueryError,
    Temporality, day_name,
};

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

// Tags follow OTLP HistogramDataPoint.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Histogram {
    #[prost(fixed64, tag = "4")]
    pub count: u64,
    #[prost(double, optional, tag = "5")]
    pub sum: Option<f64>,
    #[prost(fixed64, repeated, tag = "6")]
    pub bucket_counts: Vec<u64>,
    #[prost(double, repeated, tag = "7")]
    pub explicit_bounds: Vec<f64>,
    #[prost(double, optional, tag = "11")]
    pub min: Option<f64>,
    #[prost(double, optional, tag = "12")]
    pub max: Option<f64>,
}

// Tags follow OTLP SummaryDataPoint.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Summary {
    #[prost(fixed64, tag = "4")]
    pub count: u64,
    #[prost(double, tag = "5")]
    pub sum: f64,
    #[prost(message, repeated, tag = "6")]
    pub quantile_values: Vec<ValueAtQuantile>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct ValueAtQuantile {
    #[prost(double, tag = "1")]
    pub quantile: f64,
    #[prost(double, tag = "2")]
    pub value: f64,
}

/// A catalogue entry. `first_row` and `rows` are only set in a segment.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Series {
    #[prost(int64, tag = "1")]
    pub id: i64,
    #[prost(string, tag = "2")]
    pub name: String,
    #[prost(string, tag = "3")]
    pub unit: String,
    #[prost(uint32, tag = "4")]
    pub kind: u32,
    #[prost(bool, tag = "5")]
    pub monotonic: bool,
    #[prost(uint32, tag = "6")]
    pub temporality: u32,
    #[prost(bytes = "vec", tag = "7")]
    pub resource: Vec<u8>,
    #[prost(bytes = "vec", tag = "8")]
    pub attributes: Vec<u8>,
    #[prost(uint64, tag = "9")]
    pub first_row: u64,
    #[prost(uint64, tag = "10")]
    pub rows: u64,
}

/// The name of an encoded `Series`, read without copying or allocating.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct SeriesName {
    #[prost(bytes = "bytes", tag = "2")]
    pub name: Bytes,
}

/// One Point as stored: histogram bounds are kept apart from the value blob.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Row {
    #[prost(int64, tag = "1")]
    pub series: i64,
    #[prost(uint64, tag = "2")]
    pub time: u64,
    #[prost(uint64, tag = "3")]
    pub start_time: u64,
    #[prost(uint32, tag = "4")]
    pub flags: u32,
    #[prost(bytes = "bytes", optional, tag = "5")]
    pub bounds: Option<Bytes>,
    #[prost(oneof = "Value", tags = "6, 7, 8")]
    pub value: Option<Value>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub(crate) enum Value {
    #[prost(int64, tag = "6")]
    Int(i64),
    #[prost(double, tag = "7")]
    Double(f64),
    #[prost(bytes = "bytes", tag = "8")]
    Blob(Bytes),
}

/// One WAL record: a Batch's part for one day, and the Series the WAL has not defined yet.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Record {
    #[prost(fixed64, tag = "1")]
    pub key: u64,
    #[prost(message, repeated, tag = "2")]
    pub series: Vec<Series>,
    #[prost(message, repeated, tag = "3")]
    pub points: Vec<Row>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Catalogue {
    #[prost(message, repeated, tag = "1")]
    pub series: Vec<Series>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct BoundsList {
    #[prost(bytes = "bytes", repeated, tag = "1")]
    pub bounds: Vec<Bytes>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Keys {
    #[prost(fixed64, repeated, tag = "1")]
    pub keys: Vec<u64>,
}

/// The day whose name is `name`.
pub(crate) fn day_index(name: &str) -> Option<u64> {
    let mut parts = name.splitn(3, '-').map(|part| part.parse::<u64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // The inverse of `day_name`, with the year starting in March.
    let year = year - u64::from(month <= 2);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year % 400 * 365 + year % 400 / 4 - year % 400 / 100 + day_of_year;
    let index = (year / 400 * 146_097 + day_of_era).checked_sub(719_468)?;
    (day_name(index) == name).then_some(index)
}

fn any_to_wire(value: &AnyValue) -> WireAnyValue {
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

fn key_value_to_wire(kv: &KeyValue) -> WireKeyValue {
    WireKeyValue {
        key: kv.key.clone(),
        value: kv.value.as_ref().map(any_to_wire),
    }
}

/// Sorted by key, so the order a client sent attributes in does not split a Series.
pub(crate) fn encode_sorted(attributes: &[KeyValue]) -> Vec<u8> {
    let mut sorted: Vec<&KeyValue> = attributes.iter().collect();
    sorted.sort_by(|a, b| a.key.cmp(&b.key));
    KeyValueList {
        values: sorted.into_iter().map(key_value_to_wire).collect(),
    }
    .encode_to_vec()
}

fn temporality_code(temporality: Temporality) -> u8 {
    match temporality {
        Temporality::Unspecified => 0,
        Temporality::Delta => 1,
        Temporality::Cumulative => 2,
    }
}

/// Kind, monotonic and temporality of a Series.
fn series_parts(value: &PointValue) -> (u8, bool, u8) {
    match value {
        PointValue::Gauge(_) => (1, false, 0),
        PointValue::Sum {
            monotonic,
            temporality,
            ..
        } => (2, *monotonic, temporality_code(*temporality)),
        PointValue::Histogram { temporality, .. } => (3, false, temporality_code(*temporality)),
        PointValue::Summary(_) => (4, false, 0),
    }
}

/// FNV-1a 64 over length-prefixed fields. It must give the ids of the `SQLite` adapter.
fn series_id(point: &Point, resource: &[u8], attributes: &[u8]) -> i64 {
    let (kind, monotonic, temporality) = series_parts(&point.value);
    let labels = [kind, u8::from(monotonic), temporality];
    let fields: [&[u8]; 5] = [
        point.name.as_bytes(),
        point.unit.as_bytes(),
        &labels,
        resource,
        attributes,
    ];
    let mut hash = FNV_OFFSET;
    for field in fields {
        hash = fnv(hash, &(field.len() as u64).to_le_bytes());
        hash = fnv(hash, field);
    }
    hash.cast_signed()
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub(crate) fn hash(bytes: &[u8]) -> u64 {
    fnv(FNV_OFFSET, bytes)
}

fn number(number: Number) -> Value {
    match number {
        Number::Int(v) => Value::Int(v),
        Number::Double(v) => Value::Double(v),
    }
}

/// The row of a Point and its encoded attributes. `resource` is `encode_sorted` of its resource.
pub(crate) fn encode_point(point: &Point, resource: &[u8]) -> (Row, Vec<u8>) {
    let attributes = encode_sorted(&point.attributes);
    let id = series_id(point, resource, &attributes);
    let mut bounds = None;
    let value = match &point.value {
        PointValue::Gauge(n) | PointValue::Sum { value: n, .. } => number(*n),
        PointValue::Histogram { histogram, .. } => {
            let explicit_bounds = histogram.buckets.bounds();
            if !explicit_bounds.is_empty() {
                bounds = Some(
                    Histogram {
                        explicit_bounds: explicit_bounds.to_vec(),
                        ..Default::default()
                    }
                    .encode_to_vec()
                    .into(),
                );
            }
            Value::Blob(
                Histogram {
                    count: histogram.count,
                    sum: histogram.sum,
                    bucket_counts: histogram.buckets.counts().to_vec(),
                    explicit_bounds: Vec::new(),
                    min: histogram.min,
                    max: histogram.max,
                }
                .encode_to_vec()
                .into(),
            )
        }
        PointValue::Summary(summary) => Value::Blob(
            Summary {
                count: summary.count,
                sum: summary.sum,
                quantile_values: summary
                    .quantiles
                    .iter()
                    .map(|&(quantile, value)| ValueAtQuantile { quantile, value })
                    .collect(),
            }
            .encode_to_vec()
            .into(),
        ),
    };
    let row = Row {
        series: id,
        time: point.time_unix_nano,
        start_time: point.start_time_unix_nano,
        flags: point.flags,
        bounds,
        value: Some(value),
    };
    (row, attributes)
}

pub(crate) fn new_series(point: &Point, id: i64, resource: &[u8], attributes: Vec<u8>) -> Series {
    let (kind, monotonic, temporality) = series_parts(&point.value);
    Series {
        id,
        name: point.name.to_string(),
        unit: point.unit.to_string(),
        kind: kind.into(),
        monotonic,
        temporality: temporality.into(),
        resource: resource.to_vec(),
        attributes,
        first_row: 0,
        rows: 0,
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

fn key_value_from_wire(kv: WireKeyValue) -> KeyValue {
    KeyValue {
        key: kv.key,
        value: kv.value.map(any_from_wire),
    }
}

pub(crate) fn decode_attributes(blob: &[u8]) -> Result<Vec<KeyValue>, Error> {
    let list = KeyValueList::decode(blob)?;
    Ok(list.values.into_iter().map(key_value_from_wire).collect())
}

pub(crate) fn metric_kind(series: &Series) -> Result<MetricKind, Error> {
    let temporality = match series.temporality {
        0 => Temporality::Unspecified,
        1 => Temporality::Delta,
        2 => Temporality::Cumulative,
        _ => return Err(Error::Corrupt("temporality")),
    };
    Ok(match series.kind {
        1 => MetricKind::Gauge,
        2 => MetricKind::Sum {
            monotonic: series.monotonic,
            temporality,
        },
        3 => MetricKind::Histogram { temporality },
        4 => MetricKind::Summary,
        _ => return Err(Error::Corrupt("kind")),
    })
}

pub(crate) fn decode_value(name: &str, kind: MetricKind, row: &Row) -> Result<PointValue, Error> {
    // The SQLite adapter stores any NaN as NULL, so it reads back the canonical one.
    let number = || match row.value {
        Some(Value::Int(v)) => Ok(Number::Int(v)),
        Some(Value::Double(v)) if v.is_nan() => Ok(Number::Double(f64::NAN)),
        Some(Value::Double(v)) => Ok(Number::Double(v)),
        _ => Err(Error::Corrupt("value")),
    };
    let blob = || match &row.value {
        Some(Value::Blob(blob)) => Ok(blob.as_ref()),
        _ => Err(Error::Corrupt("value")),
    };
    Ok(match kind {
        MetricKind::Gauge => PointValue::Gauge(number()?),
        MetricKind::Sum {
            monotonic,
            temporality,
        } => PointValue::Sum {
            value: number()?,
            monotonic,
            temporality,
        },
        MetricKind::Histogram { temporality } => {
            let (blob, bounds) = (blob()?, row.bounds.as_deref().unwrap_or_default());
            // Sized up front: prost grows a list value by value, which is slow under musl.
            let mut histogram = Histogram {
                bucket_counts: Vec::with_capacity(blob.len() / size_of::<u64>()),
                explicit_bounds: Vec::with_capacity(bounds.len() / size_of::<f64>()),
                ..Histogram::default()
            };
            histogram.merge(blob)?;
            histogram.merge(bounds)?;
            PointValue::Histogram {
                histogram: telemetry::Histogram {
                    count: histogram.count,
                    sum: histogram.sum,
                    min: histogram.min,
                    max: histogram.max,
                    buckets: telemetry::Buckets::new(
                        name,
                        histogram.bucket_counts,
                        histogram.explicit_bounds,
                    )
                    .map_err(QueryError::from)?,
                },
                temporality,
            }
        }
        MetricKind::Summary => {
            let summary = Summary::decode(blob()?)?;
            PointValue::Summary(telemetry::Summary {
                count: summary.count,
                sum: summary.sum,
                quantiles: summary
                    .quantile_values
                    .into_iter()
                    .map(|q| (q.quantile, q.value))
                    .collect(),
            })
        }
    })
}

pub(crate) fn decode_point(series: &Series, row: &Row) -> Result<Point, Error> {
    Ok(Point {
        name: series.name.as_str().into(),
        unit: series.unit.as_str().into(),
        resource_attributes: decode_attributes(&series.resource)?.into(),
        attributes: decode_attributes(&series.attributes)?,
        start_time_unix_nano: row.start_time,
        time_unix_nano: row.time,
        flags: row.flags,
        value: decode_value(&series.name, metric_kind(series)?, row)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_id_is_pinned() {
        let point = Point {
            name: "http.requests".into(),
            unit: "1".into(),
            resource_attributes: vec![].into(),
            attributes: vec![],
            start_time_unix_nano: 0,
            time_unix_nano: 0,
            flags: 0,
            value: PointValue::Sum {
                value: Number::Int(1),
                monotonic: true,
                temporality: Temporality::Cumulative,
            },
        };
        assert_eq!(
            series_id(&point, b"res", b"attrs"),
            4_718_263_856_945_159_666
        );
    }

    #[test]
    fn unknown_stored_codes_are_corrupt() {
        let series = |kind, temporality| Series {
            kind,
            temporality,
            ..Series::default()
        };
        assert!(matches!(
            metric_kind(&series(2, 9)),
            Err(Error::Corrupt("temporality"))
        ));
        assert!(matches!(
            metric_kind(&series(9, 0)),
            Err(Error::Corrupt("kind"))
        ));

        // A value in the column of another kind.
        for (kind, value) in [
            (MetricKind::Gauge, Value::Blob(Vec::new().into())),
            (MetricKind::Summary, Value::Int(1)),
        ] {
            let row = Row {
                series: 0,
                time: 0,
                start_time: 0,
                flags: 0,
                bounds: None,
                value: Some(value),
            };
            assert!(matches!(
                decode_value("m", kind, &row),
                Err(Error::Corrupt("value"))
            ));
        }
    }

    #[test]
    fn day_names() {
        for index in [0, 11_016, 20_809] {
            assert_eq!(day_index(&day_name(index)), Some(index));
        }
        for name in ["2027-02-29", "2026-1-01", "today", "1969-12-31"] {
            assert_eq!(day_index(name), None, "{name}");
        }
    }
}
