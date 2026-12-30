//! The private prost types of the trace WAL (ADR 0003), and the row every reader and writer
//! shares. Events and links are encoded as the `SQLite` adapter does, so a span has one size.

use std::collections::HashMap;
use std::sync::Arc;

use prost::Message;
use prost::bytes::Bytes;
use tinyobserve_telemetry::{KeyValue, Signal, Span, SpanEvent, SpanLink};

use crate::wire::{KeyValueList, WireKeyValue, decode_attributes, key_value_to_wire};
use crate::{Error, FNV_OFFSET, fnv};

#[derive(Clone, PartialEq, Eq, Message)]
pub struct Row {
    #[prost(uint64, tag = "1")]
    pub start: u64,
    #[prost(uint64, tag = "2")]
    pub end: u64,
    #[prost(bytes = "bytes", tag = "3")]
    pub trace_id: Bytes,
    #[prost(bytes = "bytes", tag = "4")]
    pub span_id: Bytes,
    #[prost(bytes = "bytes", tag = "5")]
    pub parent_span_id: Bytes,
    #[prost(bytes = "bytes", tag = "6")]
    pub trace_state: Bytes,
    #[prost(uint32, tag = "7")]
    pub flags: u32,
    #[prost(bytes = "bytes", tag = "8")]
    pub name: Bytes,
    #[prost(int32, tag = "9")]
    pub kind: i32,
    #[prost(int32, tag = "10")]
    pub status_code: i32,
    #[prost(bytes = "bytes", tag = "11")]
    pub status_message: Bytes,
    #[prost(bytes = "bytes", tag = "12")]
    pub attributes: Bytes,
    #[prost(bytes = "bytes", tag = "13")]
    pub events: Bytes,
    #[prost(bytes = "bytes", tag = "14")]
    pub links: Bytes,
    #[prost(bytes = "bytes", tag = "15")]
    pub scope_name: Bytes,
    #[prost(bytes = "bytes", tag = "16")]
    pub scope_version: Bytes,
    /// Index in the resources of the WAL record.
    #[prost(uint32, tag = "17")]
    pub resource: u32,
}

/// One WAL record: a Batch's part for one day.
#[derive(Clone, PartialEq, Eq, Message)]
pub struct Record {
    /// None for spans converted from another store.
    #[prost(fixed64, optional, tag = "1")]
    pub key: Option<u64>,
    /// The rows are numbered from this one.
    #[prost(uint64, tag = "2")]
    pub first_sequence: u64,
    #[prost(bytes = "bytes", repeated, tag = "3")]
    pub resources: Vec<Bytes>,
    #[prost(message, repeated, tag = "4")]
    pub rows: Vec<Row>,
}

/// A stored row, in the buffer or read from a file. Its `row.resource` index means nothing.
#[derive(Default)]
pub struct Buffered {
    pub sequence: u64,
    /// Encoded `KeyValueList`.
    pub resource: Bytes,
    pub row: Row,
}

impl Buffered {
    /// A row of which only the position is known.
    pub(crate) fn at((start, sequence): (u64, u64)) -> Self {
        Self {
            sequence,
            row: Row {
                start,
                ..Row::default()
            },
            ..Self::default()
        }
    }

    /// The order of a search, and its `Cursor`.
    pub(crate) fn position(&self) -> (u64, u64) {
        (self.row.start, self.sequence)
    }

    /// The bytes of the span as the `SQLite` adapter counts them.
    pub(crate) fn size(&self) -> usize {
        let row = &self.row;
        row.trace_id.len()
            + row.span_id.len()
            + row.parent_span_id.len()
            + row.trace_state.len()
            + row.name.len()
            + row.status_message.len()
            + row.scope_name.len()
            + row.scope_version.len()
            + row.attributes.len()
            + self.resource.len()
            + row.events.len()
            + row.links.len()
    }
}

// Events and links use the tags they have in the OTLP span.
#[derive(Clone, PartialEq, Message)]
struct Event {
    #[prost(fixed64, tag = "1")]
    time_unix_nano: u64,
    #[prost(string, tag = "2")]
    name: String,
    #[prost(message, repeated, tag = "3")]
    attributes: Vec<WireKeyValue>,
}

#[derive(Clone, PartialEq, Message)]
struct Link {
    #[prost(bytes = "vec", tag = "1")]
    trace_id: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    span_id: Vec<u8>,
    #[prost(string, tag = "3")]
    trace_state: String,
    #[prost(message, repeated, tag = "4")]
    attributes: Vec<WireKeyValue>,
    #[prost(fixed32, tag = "6")]
    flags: u32,
}

#[derive(Clone, PartialEq, Message)]
struct Events {
    #[prost(message, repeated, tag = "11")]
    events: Vec<Event>,
}

#[derive(Clone, PartialEq, Message)]
struct Links {
    #[prost(message, repeated, tag = "13")]
    links: Vec<Link>,
}

fn encode_attributes(attributes: &[KeyValue]) -> Bytes {
    KeyValueList {
        values: attributes.iter().map(key_value_to_wire).collect(),
    }
    .encode_to_vec()
    .into()
}

fn encode_events(events: Vec<SpanEvent>) -> Bytes {
    let events = events.into_iter().map(|event| Event {
        time_unix_nano: event.time_unix_nano,
        name: event.name,
        attributes: event.attributes.iter().map(key_value_to_wire).collect(),
    });
    let events = events.collect();
    Events { events }.encode_to_vec().into()
}

fn encode_links(links: Vec<SpanLink>) -> Bytes {
    let links = links.into_iter().map(|link| Link {
        trace_id: link.trace_id,
        span_id: link.span_id,
        trace_state: link.trace_state,
        attributes: link.attributes.iter().map(key_value_to_wire).collect(),
        flags: link.flags,
    });
    let links = links.collect();
    Links { links }.encode_to_vec().into()
}

fn decode_wire_attributes(values: Vec<WireKeyValue>) -> Vec<KeyValue> {
    values
        .into_iter()
        .map(crate::wire::key_value_from_wire)
        .collect()
}

/// Encodes the spans of one WAL record, each distinct resource once.
#[derive(Default)]
pub(crate) struct Encoder {
    resources: Vec<Bytes>,
    indexes: HashMap<Bytes, u32>,
    /// Spans of one request share their resource.
    resource: Option<(Arc<[KeyValue]>, u32)>,
}

impl Encoder {
    /// The row of a span, and the hash of its content.
    pub(crate) fn row(&mut self, span: Span) -> (Row, u64) {
        let index = match &self.resource {
            Some((cached, index)) if Arc::ptr_eq(cached, &span.resource_attributes) => *index,
            _ => {
                let encoded = encode_attributes(&span.resource_attributes);
                let next = u32::try_from(self.resources.len()).unwrap_or(u32::MAX);
                let index = *self.indexes.entry(encoded.clone()).or_insert(next);
                if index == next {
                    self.resources.push(encoded);
                }
                self.resource = Some((span.resource_attributes, index));
                index
            }
        };
        let mut row = Row {
            start: span.start_time_unix_nano,
            end: span.end_time_unix_nano,
            trace_id: span.trace_id.into(),
            span_id: span.span_id.into(),
            parent_span_id: span.parent_span_id.into(),
            trace_state: span.trace_state.into_bytes().into(),
            flags: span.flags,
            name: span.name.into_bytes().into(),
            kind: span.kind,
            status_code: span.status_code,
            status_message: span.status_message.into_bytes().into(),
            attributes: encode_attributes(&span.attributes),
            events: encode_events(span.events),
            links: encode_links(span.links),
            scope_name: Bytes::copy_from_slice(span.scope_name.as_bytes()),
            scope_version: Bytes::copy_from_slice(span.scope_version.as_bytes()),
            resource: 0,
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

pub(crate) fn text(bytes: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(bytes).map_err(|_| Error::Corrupt(Signal::Traces, "text is not UTF-8"))
}

/// The span of a row with every column read.
pub(crate) fn span(stored: &Buffered, resource_attributes: Arc<[KeyValue]>) -> Result<Span, Error> {
    let row = &stored.row;
    let events = Events::decode(row.events.as_ref())?.events;
    let events = events.into_iter().map(|event| SpanEvent {
        time_unix_nano: event.time_unix_nano,
        name: event.name,
        attributes: decode_wire_attributes(event.attributes),
    });
    let links = Links::decode(row.links.as_ref())?.links;
    let links = links.into_iter().map(|link| SpanLink {
        trace_id: link.trace_id,
        span_id: link.span_id,
        trace_state: link.trace_state,
        attributes: decode_wire_attributes(link.attributes),
        flags: link.flags,
    });
    Ok(Span {
        trace_id: row.trace_id.to_vec(),
        span_id: row.span_id.to_vec(),
        parent_span_id: row.parent_span_id.to_vec(),
        trace_state: text(&row.trace_state)?.to_owned(),
        flags: row.flags,
        name: text(&row.name)?.to_owned(),
        kind: row.kind,
        start_time_unix_nano: row.start,
        end_time_unix_nano: row.end,
        attributes: decode_attributes(&row.attributes)?,
        events: events.collect(),
        links: links.collect(),
        status_code: row.status_code,
        status_message: text(&row.status_message)?.to_owned(),
        resource_attributes,
        scope_name: text(&row.scope_name)?.into(),
        scope_version: text(&row.scope_version)?.into(),
    })
}
