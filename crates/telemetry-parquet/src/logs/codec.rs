//! The private prost types of the log WAL and footer blobs (ADR 0003), and the row every
//! reader and writer shares.

use std::collections::HashMap;
use std::sync::Arc;

use prost::Message;
use prost::bytes::Bytes;
use tinyobserve_telemetry::{AnyValue, KeyValue, LogRecord, Signal};

use crate::wire::{
    KeyValueList, WireAnyValue, any_from_wire, any_to_wire, decode_attributes, key_value_to_wire,
};
use crate::{Error, FNV_OFFSET, fnv};

#[derive(Clone, PartialEq, Eq, Message)]
pub struct Row {
    #[prost(uint64, tag = "1")]
    pub time: u64,
    #[prost(uint64, tag = "2")]
    pub observed: u64,
    #[prost(int32, tag = "3")]
    pub severity_number: i32,
    #[prost(bytes = "bytes", tag = "4")]
    pub severity_text: Bytes,
    #[prost(bytes = "bytes", tag = "5")]
    pub scope_name: Bytes,
    #[prost(bytes = "bytes", tag = "6")]
    pub scope_version: Bytes,
    /// A string body, as UTF-8.
    #[prost(bytes = "bytes", optional, tag = "7")]
    pub body: Option<Bytes>,
    /// Any other body, as an encoded `AnyValue`.
    #[prost(bytes = "bytes", optional, tag = "8")]
    pub body_other: Option<Bytes>,
    #[prost(bytes = "bytes", tag = "9")]
    pub attributes: Bytes,
    /// Index in the resources of the WAL record.
    #[prost(uint32, tag = "10")]
    pub resource: u32,
    #[prost(bytes = "bytes", tag = "11")]
    pub trace_id: Bytes,
    #[prost(bytes = "bytes", tag = "12")]
    pub span_id: Bytes,
    #[prost(uint32, tag = "13")]
    pub flags: u32,
}

/// One WAL record: a Batch's part for one day.
#[derive(Clone, PartialEq, Eq, Message)]
pub struct Record {
    /// The Batch key, absent when no row of it has a time.
    #[prost(fixed64, optional, tag = "1")]
    pub key: Option<u64>,
    /// The rows are numbered from this one.
    #[prost(uint64, tag = "2")]
    pub first_sequence: u64,
    #[prost(bytes = "bytes", repeated, tag = "3")]
    pub resources: Vec<Bytes>,
    #[prost(message, repeated, tag = "4")]
    pub rows: Vec<Row>,
    /// The content of each record that had no time, received at `received`.
    #[prost(fixed64, repeated, tag = "5")]
    pub receipts: Vec<u64>,
    #[prost(fixed64, tag = "6")]
    pub received: u64,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub(crate) struct Receipts {
    #[prost(fixed64, repeated, tag = "1")]
    content: Vec<u64>,
    #[prost(fixed64, repeated, tag = "2")]
    received: Vec<u64>,
}

impl Receipts {
    pub(crate) fn encode(pairs: impl Iterator<Item = (u64, u64)>) -> Vec<u8> {
        let (content, received) = pairs.unzip();
        Self { content, received }.encode_to_vec()
    }

    pub(crate) fn pairs(self) -> impl Iterator<Item = (u64, u64)> {
        self.content.into_iter().zip(self.received)
    }
}

/// A stored row, in the buffer or read from a file. Its `row.resource` index means nothing.
#[derive(Clone, Default)]
pub struct Buffered {
    pub sequence: u64,
    /// Encoded `KeyValueList`.
    pub resource: Bytes,
    pub row: Row,
}

impl Buffered {
    /// The order of a search, and its `Cursor`.
    pub(crate) fn position(&self) -> (u64, u64) {
        (self.row.time, self.sequence)
    }

    /// The bytes of the record as the `SQLite` adapter counts them.
    pub(crate) fn size(&self) -> usize {
        let row = &self.row;
        let body = row.body.as_ref().map_or_else(
            || row.body_other.as_ref().map_or(0, Bytes::len),
            // A string body is stored there as an encoded `AnyValue`.
            |body| 1 + prost::length_delimiter_len(body.len()) + body.len(),
        );
        row.severity_text.len()
            + row.scope_name.len()
            + row.scope_version.len()
            + body
            + row.attributes.len()
            + self.resource.len()
            + row.trace_id.len()
            + row.span_id.len()
    }
}

/// Encodes the records of one WAL record, each distinct resource once.
#[derive(Default)]
pub(crate) struct Encoder {
    resources: Vec<Bytes>,
    indexes: HashMap<Bytes, u32>,
    /// Records of one request share their resource and scope.
    resource: Option<(Arc<[KeyValue]>, u32)>,
    scope: Option<(Arc<str>, Arc<str>, Bytes, Bytes)>,
}

pub(crate) fn encode_attributes(attributes: &[KeyValue]) -> Bytes {
    KeyValueList {
        values: attributes.iter().map(key_value_to_wire).collect(),
    }
    .encode_to_vec()
    .into()
}

impl Encoder {
    /// The row of a record, and the hash of its content with the time it has.
    pub(crate) fn row(&mut self, record: LogRecord) -> (Row, u64) {
        let index = match &self.resource {
            Some((cached, index)) if Arc::ptr_eq(cached, &record.resource_attributes) => *index,
            _ => {
                let encoded = encode_attributes(&record.resource_attributes);
                let next = u32::try_from(self.resources.len()).unwrap_or(u32::MAX);
                let index = *self.indexes.entry(encoded.clone()).or_insert(next);
                if index == next {
                    self.resources.push(encoded);
                }
                self.resource = Some((record.resource_attributes, index));
                index
            }
        };
        let (name, version) = match &self.scope {
            Some((name, version, encoded, encoded_version))
                if Arc::ptr_eq(name, &record.scope_name)
                    && Arc::ptr_eq(version, &record.scope_version) =>
            {
                (encoded.clone(), encoded_version.clone())
            }
            _ => {
                let name = Bytes::copy_from_slice(record.scope_name.as_bytes());
                let version = Bytes::copy_from_slice(record.scope_version.as_bytes());
                let cached = (record.scope_name, record.scope_version);
                self.scope = Some((cached.0, cached.1, name.clone(), version.clone()));
                (name, version)
            }
        };
        let (body, body_other) = match record.body {
            Some(AnyValue::String(body)) => (Some(body.into_bytes().into()), None),
            Some(other) => (None, Some(any_to_wire(&other).encode_to_vec().into())),
            None => (None, None),
        };
        let mut row = Row {
            time: record.time_unix_nano,
            observed: record.observed_time_unix_nano,
            severity_number: record.severity_number,
            severity_text: record.severity_text.into_bytes().into(),
            scope_name: name,
            scope_version: version,
            body,
            body_other,
            attributes: encode_attributes(&record.attributes),
            resource: 0,
            trace_id: record.trace_id.into(),
            span_id: record.span_id.into(),
            flags: record.flags,
        };
        let encoded = row.encode_to_vec();
        let content = fnv(FNV_OFFSET, &(encoded.len() as u64).to_le_bytes());
        let content = fnv(fnv(content, &encoded), &self.resources[index as usize]);
        row.resource = index;
        (row, content)
    }

    pub(crate) fn into_resources(self) -> Vec<Bytes> {
        self.resources
    }
}

fn text(bytes: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(bytes).map_err(|_| Error::Corrupt(Signal::Logs, "text is not UTF-8"))
}

/// The record of a row. Columns that were not read are empty.
pub(crate) fn record(
    stored: &Buffered,
    resource_attributes: Arc<[KeyValue]>,
) -> Result<LogRecord, Error> {
    let row = &stored.row;
    let body = match (&row.body, &row.body_other) {
        (Some(body), _) => Some(AnyValue::String(text(body)?.to_owned())),
        (None, Some(other)) => Some(any_from_wire(WireAnyValue::decode(other.as_ref())?)),
        (None, None) => None,
    };
    Ok(LogRecord {
        time_unix_nano: row.time,
        observed_time_unix_nano: row.observed,
        severity_number: row.severity_number,
        severity_text: text(&row.severity_text)?.to_owned(),
        body,
        attributes: decode_attributes(&row.attributes)?,
        resource_attributes,
        scope_name: text(&row.scope_name)?.into(),
        scope_version: text(&row.scope_version)?.into(),
        trace_id: row.trace_id.to_vec(),
        span_id: row.span_id.to_vec(),
        flags: row.flags,
    })
}
