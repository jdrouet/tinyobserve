#![allow(dead_code)]

use std::fmt::Write as _;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;

use flate2::Compression;
use flate2::write::GzEncoder;
use prost::Message;
use tinyobserve_telemetry::{self as telemetry, DiskCap, Ingest, Signal, StoredSize};
use tinyobserve_telemetry_otlp::{
    AnyValue, ExportLogsServiceRequest, ExportMetricsServiceRequest, ExportTraceServiceRequest,
    InstrumentationScope, KeyValue, LogRecord, Metric, NumberDataPoint, Resource, ResourceLogs,
    ResourceMetrics, ResourceSpans, ScopeLogs, ScopeMetrics, ScopeSpans, Span, Sum, any_value,
    decode, decode_metrics, decode_traces, into_points, into_records, into_spans, metric,
    number_data_point,
};
use tinyobserve_telemetry_sqlite::SqliteLogStore;
use tokio::runtime::{Builder, Runtime};

/// 2026-01-01T12:00:00Z in nanoseconds; no bench reads the wall clock.
pub const BASE: u64 = 1_767_268_800_000_000_000;

pub fn fresh_dir(name: &str) -> PathBuf {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    match fs::remove_dir_all(&dir) {
        Err(err) if err.kind() != ErrorKind::NotFound => panic!("{err}"),
        _ => {}
    }
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn start(name: &str) -> (Runtime, SqliteLogStore, Ingest<SqliteLogStore>) {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let store = SqliteLogStore::start(&fresh_dir(name)).unwrap();
    // A new gate starts full; enforcing a cap of 99 percent opens it.
    let cap = DiskCap::new(store.clone(), store.clone(), 99);
    runtime.block_on(cap.enforce(BASE)).unwrap();
    let ingest = Ingest::new(store.clone(), cap.gate(), telemetry::Config::default());
    (runtime, store, ingest)
}

fn string(value: &str) -> Option<AnyValue> {
    Some(AnyValue {
        value: Some(any_value::Value::StringValue(value.into())),
    })
}

fn attr(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.into(),
        value: string(value),
    }
}

fn resource() -> Option<Resource> {
    Some(Resource {
        attributes: vec![attr("service.name", "bench")],
    })
}

fn scope() -> Option<InstrumentationScope> {
    Some(InstrumentationScope {
        name: "bench".into(),
        version: String::new(),
    })
}

fn encode(body: Vec<u8>, gzip: bool) -> Vec<u8> {
    if !gzip {
        return body;
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&body).unwrap();
    encoder.finish().unwrap()
}

pub fn logs_body(n: u64, received: u64, gzip: bool) -> Vec<u8> {
    let log_records = (0..n)
        .map(|i| LogRecord {
            time_unix_nano: received - i,
            severity_number: 9,
            body: string(&if i % 10 == 0 {
                format!("request {i} accepted")
            } else {
                format!("request {i} ok")
            }),
            attributes: vec![attr("http.route", "/health")],
            ..Default::default()
        })
        .collect();
    let request = ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: resource(),
            scope_logs: vec![ScopeLogs {
                scope: scope(),
                log_records,
            }],
        }],
    };
    encode(request.encode_to_vec(), gzip)
}

pub fn metrics_body(n: u64, received: u64, gzip: bool, spacing_ns: u64) -> Vec<u8> {
    let data_points = (0..n)
        .map(|i| NumberDataPoint {
            start_time_unix_nano: BASE,
            time_unix_nano: received - i * spacing_ns,
            value: Some(number_data_point::Value::AsInt(
                i64::try_from(received / spacing_ns - i).unwrap(),
            )),
            attributes: vec![attr("host", &format!("host-{}", i % 10))],
            ..Default::default()
        })
        .collect();
    let request = ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: resource(),
            scope_metrics: vec![ScopeMetrics {
                scope: None,
                metrics: vec![Metric {
                    name: "http.requests".into(),
                    unit: "1".into(),
                    data: Some(metric::Data::Sum(Sum {
                        data_points,
                        aggregation_temporality: 2,
                        is_monotonic: true,
                    })),
                }],
            }],
        }],
    };
    encode(request.encode_to_vec(), gzip)
}

pub fn trace_id(received: u64, trace: u64) -> [u8; 16] {
    let mut id = [0; 16];
    id[..8].copy_from_slice(&received.to_be_bytes());
    id[8..].copy_from_slice(&(trace + 1).to_be_bytes());
    id
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        write!(out, "{byte:02x}").unwrap();
        out
    })
}

pub fn traces_body(n: u64, received: u64, gzip: bool) -> Vec<u8> {
    let spans = (0..n)
        .map(|i| Span {
            trace_id: trace_id(received, i / 10).to_vec(),
            span_id: (i + 1).to_be_bytes().to_vec(),
            name: format!("GET /{}", i % 10),
            start_time_unix_nano: received - i,
            end_time_unix_nano: received - i + 1000,
            ..Default::default()
        })
        .collect();
    let request = ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: resource(),
            scope_spans: vec![ScopeSpans {
                scope: scope(),
                spans,
            }],
        }],
    };
    encode(request.encode_to_vec(), gzip)
}

/// Decodes `body` and commits it, as the OTLP server does after reading a request.
pub fn ingest(
    runtime: &Runtime,
    ingest: &Ingest<SqliteLogStore>,
    signal: Signal,
    body: &[u8],
    gzip: bool,
    received: u64,
) {
    let out_of_window = match signal {
        Signal::Logs => {
            let records = into_records(decode(body, gzip).unwrap()).unwrap();
            runtime.block_on(ingest.logs(records, received)).unwrap()
        }
        Signal::Metrics => {
            let (points, set_aside, invalid_bounds, _) =
                into_points(decode_metrics(body, gzip).unwrap()).unwrap();
            assert_eq!((set_aside, invalid_bounds), (0, 0));
            runtime
                .block_on(ingest.metrics(points, set_aside, invalid_bounds, received))
                .unwrap()
        }
        Signal::Traces => {
            let (spans, set_aside) = into_spans(decode_traces(body, gzip).unwrap()).unwrap();
            assert_eq!(set_aside, 0);
            runtime
                .block_on(ingest.traces(spans, set_aside, received))
                .unwrap()
        }
    };
    assert_eq!(out_of_window, 0);
}

pub fn stored_bytes(runtime: &Runtime, store: &SqliteLogStore, signal: Signal) -> u64 {
    let sizes = runtime.block_on(store.stored_bytes()).unwrap();
    let index = Signal::ALL.iter().position(|each| *each == signal).unwrap();
    sizes[index]
}
