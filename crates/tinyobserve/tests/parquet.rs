#![cfg(feature = "parquet")]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use prost::Message;
use serde_json::{Value, json};
use tinyobserve_telemetry::{LogCountQuery, LogStore, Number, Point, PointValue, Query, day_name};
use tinyobserve_telemetry_otlp::{
    AnyValue, ExportLogsServiceRequest, ExportMetricsServiceRequest, ExportTraceServiceRequest,
    Gauge, Histogram, HistogramDataPoint, LogRecord, Metric, NumberDataPoint, Resource,
    ResourceLogs, ResourceMetrics, ResourceSpans, ScopeLogs, ScopeMetrics, ScopeSpans, Span,
    SpanEvent, SpanLink, SpanStatus, Sum, Summary, SummaryDataPoint, ValueAtQuantile, any_value,
    metric, number_data_point,
};
use tinyobserve_telemetry_parquet::{ParquetLogHandle, ParquetMetricStore};
use tinyobserve_telemetry_sqlite::SqliteLogStore;

mod common;

use common::{attr, exchange, ingest_metrics, now_nanos, string};

const SEC: u64 = 1_000_000_000;
const DAY: u64 = 86_400 * SEC;

struct Server {
    child: common::KillOnDrop,
    ingest: SocketAddr,
    api: SocketAddr,
    lines: Receiver<String>,
    /// The lines logged before the server listened.
    startup: Vec<String>,
    // Last, so the folder is removed only after the process has stopped.
    dir: common::Tree,
}

impl Server {
    /// Metrics on `engine`, the rest on `SQLite`.
    fn start(dir: common::Tree, engine: &str) -> Self {
        Self::launch(dir, ["sqlite", engine, "sqlite"], 99, "")
    }

    /// Logs on `engine`, the rest on `SQLite`.
    fn start_logs(dir: common::Tree, engine: &str) -> Self {
        Self::launch(dir, [engine, "sqlite", "sqlite"], 99, "")
    }

    /// Traces on `engine`, the rest on `SQLite`.
    fn start_traces(dir: common::Tree, engine: &str) -> Self {
        Self::launch(dir, ["sqlite", "sqlite", engine], 99, "")
    }

    fn launch(
        dir: common::Tree,
        [logs, metrics, traces]: [&str; 3],
        disk_cap_percent: u8,
        extra: &str,
    ) -> Self {
        let config = write_config(&dir, [logs, metrics, traces], disk_cap_percent, extra);
        let mut command = Command::new(env!("CARGO_BIN_EXE_tinyobserve"));
        command.arg("--config").arg(&config);
        let (mut child, lines) = common::spawn(command);
        let mut startup = Vec::new();
        common::wait_for(&lines, common::TIMEOUT, |line| {
            startup.push(line.to_string());
            line.starts_with("alerting loaded").then_some(())
        })
        .expect("server did not start");
        let (ingest, api) = common::listening(&mut child, &lines, true);
        Self {
            child,
            ingest,
            api: api.unwrap(),
            lines,
            startup,
            dir,
        }
    }

    /// Kills the server as a crash would and hands back its folder for a restart.
    fn kill(self) -> common::Tree {
        let Self { mut child, dir, .. } = self;
        let _ = child.kill();
        let _ = child.wait();
        dir
    }

    /// Ends the server cleanly and hands back its folder.
    fn stop(self) -> common::Tree {
        let Self { child, dir, .. } = self;
        drop(child);
        dir
    }

    fn metrics_dir(&self) -> PathBuf {
        self.dir.join("data/metrics")
    }

    fn logs_dir(&self) -> PathBuf {
        self.dir.join("data/logs")
    }

    fn traces_dir(&self) -> PathBuf {
        self.dir.join("data/traces")
    }

    /// The root names the trace search returns, newest first.
    fn roots(&self) -> Vec<String> {
        let found = self.post("/api/traces/search", &range());
        let traces = found["traces"].as_array().unwrap().iter();
        traces
            .map(|trace| trace["root"]["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The bodies the search returns, newest first.
    fn bodies(&self) -> Vec<String> {
        let found = self.post("/api/logs/search", &range());
        bodies(&found)
    }

    fn mcp(&self, tool: &str, arguments: &Value) -> Value {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments}});
        let answer = self.post("/mcp", &call);
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    }

    fn post(&self, path: &str, body: &Value) -> Value {
        let body = body.to_string();
        let length = body.len().to_string();
        let headers = [
            ("authorization", "Bearer reader"),
            ("content-type", "application/json"),
            ("content-length", &length),
        ];
        let response = exchange(self.api, "POST", path, &headers, body.as_bytes());
        let text = String::from_utf8_lossy(&response.body);
        assert_eq!(response.status, 200, "{text}");
        serde_json::from_slice(&response.body).unwrap()
    }

    fn names(&self) -> Vec<String> {
        let found = self.post("/api/metrics/names", &range());
        let metrics = found["metrics"].as_array().unwrap().iter();
        metrics
            .map(|metric| metric["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The line that counts the days of the engine that is not selected.
    fn unselected(&self, noun: &str) -> Option<&str> {
        let start = format!("{noun} days of the ");
        let mut lines = self.startup.iter();
        let line = lines.find(|line| line.starts_with(&start));
        line.map(String::as_str)
    }
}

fn write_config(
    dir: &Path,
    [logs, metrics, traces]: [&str; 3],
    disk_cap_percent: u8,
    extra: &str,
) -> PathBuf {
    let config = dir.join("config.toml");
    fs::write(
        &config,
        format!(
            "[ingest]\nlisten = \"127.0.0.1:0\"\ntokens = [\"secret\"]\n[api]\nlisten = \"127.0.0.1:0\"\ntokens = [\"reader\"]\n[storage]\ndata_dir = {:?}\nlogs = \"{logs}\"\nmetrics = \"{metrics}\"\ntraces = \"{traces}\"\n[telemetry]\ndisk_cap_percent = {disk_cap_percent}\n{extra}",
            dir.join("data").display().to_string()
        ),
    )
    .unwrap();
    config
}

fn unselected_line(noun: &str, engine: &str, days: usize) -> String {
    format!(
        "{noun} days of the {engine} engine, which is not selected, kept until retention but not queried: {days}"
    )
}

fn bodies(found: &Value) -> Vec<String> {
    let logs = found["logs"].as_array().unwrap().iter();
    logs.map(|log| log["body"].as_str().unwrap().to_string())
        .collect()
}

fn line(time: u64, body: &str) -> LogRecord {
    LogRecord {
        time_unix_nano: time,
        severity_number: 17,
        body: string(body),
        ..Default::default()
    }
}

fn logs_request(service: &str, records: Vec<LogRecord>) -> Vec<u8> {
    ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: Some(Resource {
                attributes: vec![attr("service.name", string(service))],
            }),
            scope_logs: vec![ScopeLogs {
                scope: None,
                log_records: records,
            }],
        }],
    }
    .encode_to_vec()
}

fn ingest_logs(server: &Server, records: Vec<LogRecord>) {
    ingest_service_logs(server, "svc", records);
}

/// Sends the `records` of one service.
fn ingest_service_logs(server: &Server, service: &str, records: Vec<LogRecord>) {
    let body = logs_request(service, records);
    let length = body.len().to_string();
    let headers = [
        ("authorization", "Bearer secret"),
        ("content-type", "application/x-protobuf"),
        ("content-length", &length),
    ];
    let response = exchange(server.ingest, "POST", "/v1/logs", &headers, &body);
    assert_eq!(response.status, 200);
}

fn span(trace: u8, id: u8, parent: Option<u8>, name: &str, start: u64) -> Span {
    Span {
        trace_id: vec![trace; 16],
        span_id: vec![id; 8],
        parent_span_id: parent.map_or_else(Vec::new, |parent| vec![parent; 8]),
        name: name.into(),
        start_time_unix_nano: start,
        end_time_unix_nano: start + SEC,
        ..Default::default()
    }
}

fn traces_request(service: &str, spans: Vec<Span>) -> Vec<u8> {
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: vec![attr("service.name", string(service))],
            }),
            scope_spans: vec![ScopeSpans { scope: None, spans }],
        }],
    }
    .encode_to_vec()
}

fn ingest_traces(server: &Server, spans: Vec<Span>) {
    ingest_service_spans(server, "svc", spans);
}

/// Sends the `spans` of one service.
fn ingest_service_spans(server: &Server, service: &str, spans: Vec<Span>) {
    let body = traces_request(service, spans);
    let length = body.len().to_string();
    let headers = [
        ("authorization", "Bearer secret"),
        ("content-type", "application/x-protobuf"),
        ("content-length", &length),
    ];
    let response = exchange(server.ingest, "POST", "/v1/traces", &headers, &body);
    assert_eq!(response.status, 200);
}

/// A signal with a Parquet engine, and how to store and see one named item of it.
struct Subject {
    noun: &'static str,
    folder: &'static str,
    ingest: fn(&Server, &str),
    shown: fn(&Server) -> Vec<String>,
}

const METRICS: Subject = Subject {
    noun: "metric",
    folder: "data/metrics",
    ingest: |server, name| {
        ingest_metrics(server.ingest, "svc", vec![gauge(name, now_nanos(), 1)]);
    },
    shown: Server::names,
};

const LOGS: Subject = Subject {
    noun: "log",
    folder: "data/logs",
    ingest: |server, name| ingest_logs(server, vec![line(now_nanos(), name)]),
    shown: Server::bodies,
};

const TRACES: Subject = Subject {
    noun: "trace",
    folder: "data/traces",
    // The trace id comes from the name, so each name is its own trace.
    ingest: |server, name| {
        let root = span(name.as_bytes()[0], 1, None, name, now_nanos() - SEC);
        ingest_traces(server, vec![root]);
    },
    shown: Server::roots,
};

impl Subject {
    /// `engine` for this signal, `SQLite` for the others.
    fn launch(&self, dir: common::Tree, engine: &str, disk_cap_percent: u8) -> Server {
        let engines = ["log", "metric", "trace"]
            .map(|noun| if noun == self.noun { engine } else { "sqlite" });
        Server::launch(dir, engines, disk_cap_percent, "")
    }
}

/// The last hour and the next minute.
fn range() -> Value {
    let now = now_nanos();
    json!({
        "start_unix_nano": (now - 3600 * SEC).to_string(),
        "end_unix_nano": (now + 60 * SEC).to_string(),
    })
}

fn sum_of(name: &str) -> Value {
    let mut query = range();
    query["name"] = name.into();
    query["step_nanos"] = (3660 * SEC).to_string().into();
    query["aggregation"] = "sum".into();
    query
}

fn gauge(name: &str, time: u64, value: i64) -> Metric {
    Metric {
        name: name.into(),
        unit: "1".into(),
        data: Some(metric::Data::Gauge(Gauge {
            data_points: vec![NumberDataPoint {
                time_unix_nano: time,
                value: Some(number_data_point::Value::AsInt(value)),
                attributes: vec![attr("host", string("a"))],
                ..Default::default()
            }],
        })),
    }
}

#[test]
fn points_are_stored_in_parquet_queried_and_kept_once_over_a_retry() {
    let server = Server::start(common::tmp("parquet_query"), "parquet");
    assert_eq!(server.unselected("metric"), None);
    let batch = vec![gauge("temp", now_nanos() - SEC, 7)];
    ingest_metrics(server.ingest, "svc", batch.clone());

    assert_eq!(server.names(), ["temp"]);
    let result = server.post("/api/metrics/query", &sum_of("temp"));
    assert_eq!(result["groups"][0]["values"], json!([7.0]), "{result}");
    let mut body = range();
    body["name"] = "temp".into();
    let tags = server.post("/api/metrics/tags", &body);
    assert_eq!(tags["series"], 1, "{tags}");
    assert!(tags.to_string().contains("\"host\""), "{tags}");
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "query_metrics", "arguments": sum_of("temp")}});
    let answer = server.post("/mcp", &call);
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    assert!(answer.to_string().contains("7.0"), "{answer}");

    let server = Server::start(server.kill(), "parquet");
    ingest_metrics(server.ingest, "svc", batch);
    let tags = server.post("/api/metrics/tags", &body);
    assert_eq!(tags["series"], 1, "{tags}");
    let metrics = server.metrics_dir();
    let dir = server.stop();
    let copy = copy_of(&dir, "metrics");
    let store = ParquetMetricStore::open(&copy).unwrap();
    assert_eq!(store.scan_metrics(0, u64::MAX).unwrap().len(), 1);
    let mut files = fs::read_dir(metrics).unwrap();
    assert!(files.all(|file| !file.unwrap().path().to_string_lossy().contains(".sqlite")));
}

#[test]
fn logs_are_stored_in_parquet_searched_counted_and_kept_once_over_a_retry() {
    let server = Server::start_logs(common::tmp("parquet_logs"), "parquet");
    // The second record has no time, so only its receipt tells a retry apart.
    let batch = vec![line(now_nanos() - SEC, "timed"), line(0, "untimed")];
    ingest_logs(&server, batch.clone());

    let stored = ["untimed", "timed"];
    assert_eq!(server.bodies(), stored);
    let counts = server.post("/api/logs/counts", &range());
    assert_eq!(counts["total"], 2, "{counts}");
    assert_eq!(counts["severity"]["error"], 2, "{counts}");
    assert_eq!(
        counts["services"]["top"],
        json!([{"name": "svc", "count": 2}])
    );
    assert_eq!(bodies(&server.mcp("search_logs", &range())), stored);
    assert_eq!(server.mcp("count_logs", &range())["total"], 2);

    let server = Server::start_logs(server.kill(), "parquet");
    assert_eq!(server.bodies(), stored);
    ingest_logs(&server, batch);
    assert_eq!(server.bodies(), stored);
    let mut files = fs::read_dir(server.logs_dir()).unwrap();
    assert!(files.all(|file| !file.unwrap().path().to_string_lossy().contains(".sqlite")));
}

#[test]
fn traces_are_stored_in_parquet_searched_looked_up_and_kept_once_over_a_retry() {
    let server = Server::start_traces(common::tmp("parquet_traces"), "parquet");
    // A root before midnight and its child after it.
    let today = now_nanos() / DAY * DAY;
    let batch = vec![
        span(1, 1, None, "root", today - 10 * SEC),
        span(1, 2, Some(1), "child", today + SEC),
    ];
    ingest_traces(&server, batch.clone());

    let id = "01".repeat(16);
    let todays = json!({
        "start_unix_nano": today.to_string(),
        "end_unix_nano": (today + DAY).to_string(),
    });
    let check = |server: &Server| {
        let found = server.post("/api/traces/search", &todays);
        assert_eq!(found["traces"].as_array().unwrap().len(), 1, "{found}");
        assert_eq!(found["traces"][0]["span_count"], 2, "{found}");
        assert_eq!(found["traces"][0]["root"]["name"], "root", "{found}");
        let trace = server.post("/api/traces/get", &json!({"trace_id": id}));
        let spans = trace["spans"].as_array().unwrap().iter();
        let names: Vec<_> = spans.map(|span| span["name"].clone()).collect();
        assert_eq!(names, ["root", "child"], "{trace}");
        assert_eq!(server.mcp("search_traces", &todays), found);
        assert_eq!(server.mcp("get_trace", &json!({"trace_id": id})), trace);
    };
    check(&server);

    let server = Server::start_traces(server.kill(), "parquet");
    check(&server);
    ingest_traces(&server, batch);
    check(&server);
    let mut files = fs::read_dir(server.traces_dir()).unwrap();
    assert!(files.all(|file| !file.unwrap().path().to_string_lossy().contains(".sqlite")));
}

#[test]
fn each_signal_uses_its_own_engine() {
    for engines in [
        ["parquet", "sqlite", "sqlite"],
        ["sqlite", "parquet", "sqlite"],
        ["sqlite", "sqlite", "parquet"],
    ] {
        let [logs, metrics, traces] = engines;
        let dir = common::tmp(&format!("parquet_mixed_{logs}_{metrics}"));
        let server = Server::launch(dir, engines, 99, "");
        ingest_logs(&server, vec![line(now_nanos(), "hello")]);
        ingest_metrics(server.ingest, "svc", vec![gauge("temp", now_nanos(), 1)]);
        ingest_traces(&server, vec![span(1, 1, None, "op", now_nanos())]);
        let server = Server::launch(server.kill(), engines, 99, "");
        assert_eq!(server.roots(), ["op"], "{traces} traces");
        assert_eq!(server.bodies(), ["hello"], "{logs} logs");
        assert_eq!(server.names(), ["temp"], "{metrics} metrics");
        for (folder, engine) in [
            (server.logs_dir(), logs),
            (server.metrics_dir(), metrics),
            (server.traces_dir(), traces),
        ] {
            let mut files = fs::read_dir(&folder).unwrap();
            let sqlite = files.any(|file| {
                let name = file.unwrap().file_name().into_string().unwrap();
                name.ends_with(".sqlite")
            });
            assert_eq!(sqlite, engine == "sqlite", "{}", folder.display());
        }
    }
}

/// Waits for the Monitor `hot` to fire.
fn fires(server: &Server) {
    common::wait_for(&server.lines, common::TIMEOUT, |line| {
        (line.starts_with("alert hot ") && line.ends_with("ok -> firing")).then_some(())
    })
    .expect("the Monitor never fired");
}

#[test]
fn a_monitor_on_logs_fires_from_parquet() {
    let monitor = "[[alerting.monitors]]\nname = \"hot\"\ninterval_secs = 1\ncondition = { comparison = \">\", threshold = 1 }\nquery = { signal = \"logs\", min_severity = \"error\", step_secs = 1 }\n";
    let dir = common::tmp("parquet_log_alert");
    let server = Server::launch(dir, ["parquet", "sqlite", "sqlite"], 99, monitor);
    // Into the future, so a late evaluation still has lines in its Step.
    let start = now_nanos() - 3 * SEC;
    let records = (0..600)
        .map(|n| line(start + n * SEC / 10, "boom"))
        .collect();
    ingest_logs(&server, records);
    fires(&server);
}

#[test]
fn a_monitor_on_a_metric_fires_from_parquet() {
    let monitor = "[[alerting.monitors]]\nname = \"hot\"\ninterval_secs = 1\ncondition = { comparison = \">\", threshold = 50 }\nquery = { metric = \"temp\", aggregation = \"max\", step_secs = 1 }\nno_data = false\n";
    let dir = common::tmp("parquet_alert");
    let server = Server::launch(dir, ["sqlite", "parquet", "sqlite"], 99, monitor);
    // Into the future, so a late evaluation still has data in its Step.
    let start = now_nanos() - 3 * SEC;
    let points = (0..600)
        .map(|n| gauge("temp", start + n * SEC / 10, 90))
        .collect();
    ingest_metrics(server.ingest, "svc", points);
    fires(&server);
}

/// Sends `body` once the log of its day cannot be created, and expects the process to end.
fn write_ends_the_process(mut server: Server, folder: &Path, path: &str, body: &[u8]) {
    // A folder where the log of the day has to be created.
    let day = day_name(now_nanos() / DAY);
    fs::create_dir(folder.join(format!("{day}.0.wal"))).unwrap();
    let length = body.len().to_string();
    let headers = [
        ("authorization", "Bearer secret"),
        ("content-type", "application/x-protobuf"),
        ("content-length", &length),
    ];
    // The process can end before it answers, so the response is not read as HTTP.
    let mut stream = TcpStream::connect(server.ingest).unwrap();
    stream.set_read_timeout(Some(common::TIMEOUT)).unwrap();
    let head = common::head("POST", path, &headers);
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body));
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    assert!(!answer.starts_with(b"HTTP/1.1 200"));
    let mut log = Vec::new();
    common::wait_for(&server.lines, common::TIMEOUT, |line| {
        log.push(line.to_string());
        line.starts_with("error: ").then_some(())
    })
    .expect("no error line");
    assert_eq!(log.last().unwrap(), "error: storage writer stopped");
    assert_eq!(common::wait_for_exit(&mut server.child), 1);
}

#[test]
fn a_failed_parquet_write_ends_the_process() {
    let server = Server::start(common::tmp("parquet_writer"), "parquet");
    let body = ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: None,
            scope_metrics: vec![ScopeMetrics {
                scope: None,
                metrics: vec![gauge("temp", now_nanos(), 1)],
            }],
        }],
    }
    .encode_to_vec();
    let folder = server.metrics_dir();
    write_ends_the_process(server, &folder, "/v1/metrics", &body);
}

#[test]
fn a_failed_parquet_log_write_ends_the_process() {
    let server = Server::start_logs(common::tmp("parquet_log_writer"), "parquet");
    let body = logs_request("svc", vec![line(now_nanos(), "lost")]);
    let folder = server.logs_dir();
    write_ends_the_process(server, &folder, "/v1/logs", &body);
}

#[test]
fn a_failed_parquet_trace_write_ends_the_process() {
    let server = Server::start_traces(common::tmp("parquet_trace_writer"), "parquet");
    let body = traces_request("svc", vec![span(1, 1, None, "lost", now_nanos())]);
    let folder = server.traces_dir();
    write_ends_the_process(server, &folder, "/v1/traces", &body);
}

#[test]
fn each_engine_shows_its_own_days_again_after_switching_back() {
    for subject in [METRICS, LOGS, TRACES] {
        let Subject {
            noun,
            ingest,
            shown,
            ..
        } = subject;
        let dir = common::tmp(&format!("parquet_switch_{noun}"));
        let server = subject.launch(dir, "sqlite", 99);
        assert_eq!(server.unselected(noun), None);
        ingest(&server, "first");

        let server = subject.launch(server.stop(), "parquet", 99);
        let hidden = unselected_line(noun, "sqlite", 1);
        assert_eq!(server.unselected(noun), Some(&*hidden));
        assert!(shown(&server).is_empty(), "{noun}");
        ingest(&server, "second");
        assert_eq!(shown(&server), ["second"]);

        let server = subject.launch(server.stop(), "sqlite", 99);
        let hidden = unselected_line(noun, "parquet", 1);
        assert_eq!(server.unselected(noun), Some(&*hidden));
        assert_eq!(shown(&server), ["first"]);

        let server = subject.launch(server.stop(), "parquet", 99);
        assert_eq!(shown(&server), ["second"]);
    }
}

#[test]
fn retention_and_the_disk_cap_delete_days_of_the_unselected_engine() {
    for subject in [METRICS, LOGS, TRACES] {
        for (engine, other, ext) in [
            ("sqlite", "parquet", "parquet"),
            ("parquet", "sqlite", "sqlite"),
        ] {
            let Subject {
                noun,
                ingest,
                shown,
                ..
            } = subject;
            let case = format!("{noun}s on {engine}");
            let dir = common::tmp(&format!("parquet_delete_{noun}_{engine}"));
            let server = subject.launch(dir, engine, 99);
            ingest(&server, "temp");
            let folder = server.dir.join(subject.folder);
            let expired = folder.join(format!("1970-01-01.{ext}"));
            let old = folder.join(format!("{}.{ext}", day_name(now_nanos() / DAY - 3)));
            let dir = server.stop();
            fs::write(&expired, b"x").unwrap();
            fs::write(&old, b"x").unwrap();

            let server = subject.launch(dir, engine, 99);
            assert!(!expired.exists(), "{case}");
            assert!(old.exists(), "{case}");
            let hidden = unselected_line(noun, other, 1);
            assert_eq!(server.unselected(noun), Some(&*hidden));

            // A cap of 1 relies on the host disk being more than 1% used.
            let server = subject.launch(server.stop(), engine, 1);
            assert!(!old.exists(), "{case}");
            assert_eq!(server.unselected(noun), None, "{case}");
            assert_eq!(shown(&server), ["temp"], "{case}");
        }
    }
}

#[test]
fn a_corrupt_parquet_file_is_named_when_it_stops_the_start() {
    let server = Server::start(common::tmp("parquet_corrupt"), "parquet");
    let file = server
        .metrics_dir()
        .join(format!("{}.parquet", day_name(now_nanos() / DAY)));
    let dir = server.stop();
    fs::write(&file, b"x").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tinyobserve"))
        .arg("--config")
        .arg(dir.join("config.toml"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(
        log.contains(&format!("cannot read {}: ", file.display())),
        "{log}"
    );
}

#[test]
fn a_second_process_on_the_data_directory_is_refused() {
    let server = Server::start(common::tmp("parquet_second"), "parquet");
    let mut command = Command::new(env!("CARGO_BIN_EXE_tinyobserve"));
    command.arg("--config").arg(server.dir.join("config.toml"));
    let (mut second, lines) = common::spawn(command);
    let refused = format!(
        "another tinyobserve process is using storage.data_dir {}",
        server.dir.join("data").display()
    );
    common::wait_for(&lines, common::TIMEOUT, |line| {
        line.ends_with(&refused).then_some(())
    })
    .expect("the second process did not say why it stopped");
    assert_eq!(common::wait_for_exit(&mut second), 1);
    ingest_metrics(server.ingest, "svc", vec![gauge("temp", now_nanos(), 1)]);
    assert_eq!(server.names(), ["temp"]);
    // A killed process leaves no lock behind.
    let server = Server::start(server.stop(), "parquet");
    assert_eq!(server.names(), ["temp"]);
}

#[test]
fn a_start_on_parquet_refused_by_the_lock_creates_nothing() {
    let dir = common::tmp("parquet_locked");
    let data = dir.join("data");
    fs::create_dir(&data).unwrap();
    let lock = fs::File::create(data.join("lock")).unwrap();
    lock.lock().unwrap();
    let config = write_config(&dir, ["parquet", "parquet", "parquet"], 99, "");

    let mut command = Command::new(env!("CARGO_BIN_EXE_tinyobserve"));
    command.arg("--config").arg(config);
    let run = Running::spawn(command).finish(String::new());
    let left: Vec<_> = fs::read_dir(&data)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["lock"]);
    assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
    assert!(
        run.stderr.contains("another tinyobserve process is using"),
        "{}",
        run.stderr
    );
}

#[test]
fn a_reload_keeps_the_engine() {
    let server = Server::start(common::tmp("parquet_reload"), "parquet");
    let config = server.dir.join("config.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replace("\"parquet\"", "\"sqlite\"")).unwrap();
    let pid = server.child.id().to_string();
    let sent = Command::new("kill").args(["-HUP", &pid]).status().unwrap();
    assert!(sent.success());
    common::wait_for(&server.lines, common::TIMEOUT, |line| {
        line.starts_with("config reloaded (").then_some(())
    })
    .expect("no reload");
    ingest_metrics(server.ingest, "svc", vec![gauge("temp", now_nanos(), 1)]);
    assert_eq!(server.names(), ["temp"]);
    let files = fs::read_dir(server.metrics_dir()).unwrap();
    let mut names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    assert!(names.all(|name| !name.ends_with(".sqlite")));
}

/// The oldest `points` table: rows in the order they were appended.
const ROWID: &str = "CREATE TABLE points(series INTEGER NOT NULL, time INTEGER NOT NULL, start_time INTEGER NOT NULL, flags INTEGER NOT NULL, value ANY) STRICT;";
/// A later `points` table: rows by Series and time, the histogram bounds in each value.
const INLINE: &str = "CREATE TABLE points(series INTEGER NOT NULL, time INTEGER NOT NULL, seq INTEGER NOT NULL, start_time INTEGER NOT NULL, flags INTEGER NOT NULL, value ANY, PRIMARY KEY(series, time, seq)) STRICT, WITHOUT ROWID;";

fn today() -> u64 {
    now_nanos() / DAY
}

fn number(time: u64, value: number_data_point::Value) -> NumberDataPoint {
    NumberDataPoint {
        time_unix_nano: time,
        value: Some(value),
        attributes: vec![attr("host", string("a"))],
        ..Default::default()
    }
}

/// Every kind of metric, with two gauge points of one Series at one time.
fn every_kind(day: u64) -> Vec<Metric> {
    use number_data_point::Value::{AsDouble, AsInt};
    let at = |second: u64| day * DAY + second * SEC;
    let named = |name: &str, data| Metric {
        name: name.into(),
        unit: "1".into(),
        data: Some(data),
    };
    let sum = |temporality, values: [f64; 3]| {
        metric::Data::Sum(Sum {
            data_points: (1..)
                .zip(values)
                .map(|(n, value)| number(at(n * 3600), AsDouble(value)))
                .collect(),
            aggregation_temporality: temporality,
            is_monotonic: true,
        })
    };
    let histogram = |n: u64, counts: [u64; 3]| HistogramDataPoint {
        time_unix_nano: at(n * 3600),
        count: counts.iter().sum(),
        sum: Some(1.5),
        bucket_counts: counts.to_vec(),
        explicit_bounds: vec![0.1, 1.0],
        ..Default::default()
    };
    let summary = |n: u64, value: f64| SummaryDataPoint {
        time_unix_nano: at(n * 3600),
        count: 4 * n,
        sum: 2.0,
        quantile_values: vec![ValueAtQuantile {
            quantile: 0.5,
            value,
        }],
        ..Default::default()
    };
    vec![
        named(
            "g",
            metric::Data::Gauge(Gauge {
                data_points: vec![
                    number(at(3600), AsInt(3)),
                    number(at(7200), AsDouble(2.5)),
                    number(at(10_800), AsInt(9)),
                    number(at(10_800), AsInt(4)),
                ],
            }),
        ),
        named("cumulative", sum(2, [1.0, 5.0, 12.0])),
        named("delta", sum(1, [4.0, 2.0, 8.0])),
        named(
            "h",
            metric::Data::Histogram(Histogram {
                data_points: vec![histogram(1, [1, 2, 0]), histogram(2, [2, 5, 3])],
                aggregation_temporality: 2,
            }),
        ),
        named(
            "s",
            metric::Data::Summary(Summary {
                data_points: vec![summary(1, 0.3), summary(2, 0.7)],
            }),
        ),
    ]
}

/// Stores `every_kind` in `SQLite` on each day, then stops the service.
fn seed(dir: common::Tree, days: &[u64]) -> common::Tree {
    let server = Server::start(dir, "sqlite");
    for &day in days {
        ingest_metrics(server.ingest, "svc", every_kind(day));
    }
    server.stop()
}

fn sqlite_file(dir: &Path, day: u64) -> PathBuf {
    day_file_of(dir, "metrics", day)
}

fn day_file_of(dir: &Path, signal: &str, day: u64) -> PathBuf {
    dir.join(format!("data/{signal}/{}.sqlite", day_name(day)))
}

fn parquet_file(dir: &Path, day: u64) -> PathBuf {
    dir.join(format!("data/metrics/{}.parquet", day_name(day)))
}

fn sql(file: &Path, statement: &str) {
    let conn = rusqlite::Connection::open(file).unwrap();
    conn.execute_batch(statement).unwrap();
}

/// Adds `count` points of random values to a day that holds one gauge.
fn grow(dir: &Path, day: u64, count: u32) {
    sql(
        &sqlite_file(dir, day),
        &format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {count})
             INSERT INTO points(series, time, seq, start_time, flags, bounds, value)
             SELECT series, time + i, 0, start_time, flags, bounds, random()
             FROM (SELECT * FROM points LIMIT 1), n;"
        ),
    );
}

/// Three days of which the second is large, the other two holding `every_kind`.
fn large_middle_day(
    dir: common::Tree,
    [first, second, third]: [u64; 3],
    count: u32,
) -> common::Tree {
    let server = Server::start(dir, "sqlite");
    ingest_metrics(server.ingest, "svc", every_kind(first));
    ingest_metrics(server.ingest, "svc", vec![gauge("big", second * DAY, 1)]);
    ingest_metrics(server.ingest, "svc", every_kind(third));
    let dir = server.stop();
    grow(&dir, second, count);
    dir
}

/// The bytes of every file under `dir` whose path holds `part`.
fn files(dir: &Path, part: &str) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path, part));
        } else if path.to_string_lossy().contains(part) {
            found.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    found
}

/// The files that are missing, new or have other bytes. A new `-shm` beside a `-wal` is accepted:
/// a server can exit while `SQLite` closes, and reading that day then creates the `-shm` again.
fn changed(before: &BTreeMap<PathBuf, Vec<u8>>, after: &BTreeMap<PathBuf, Vec<u8>>) -> Vec<String> {
    let mut found = Vec::new();
    for (path, bytes) in before {
        match after.get(path) {
            None => found.push(format!("missing: {}", path.display())),
            Some(now) if now != bytes => found.push(format!("changed: {}", path.display())),
            Some(_) => {}
        }
    }
    for path in after.keys().filter(|path| !before.contains_key(*path)) {
        let name = path.to_string_lossy();
        let of_a_wal = name
            .strip_suffix("-shm")
            .is_some_and(|main| before.contains_key(Path::new(&format!("{main}-wal"))));
        if !of_a_wal {
            found.push(format!("new: {}", path.display()));
        }
    }
    found
}

#[test]
fn only_a_new_shm_beside_its_wal_is_not_a_change() {
    let tree = |files: &[(&str, u8)]| {
        let files = files.iter();
        files
            .map(|&(name, byte)| (PathBuf::from(name), vec![byte]))
            .collect::<BTreeMap<_, _>>()
    };
    let before = tree(&[("a-wal", 0), ("d", 0), ("e-shm", 0), ("f", 0), ("g-shm", 0)]);
    let after = tree(&[
        ("a-shm", 0),
        ("a-wal", 0),
        ("b-shm", 0),
        ("c", 0),
        ("f", 1),
        ("g-shm", 1),
        ("h-shm", 0),
        ("h-wal", 0),
    ]);
    assert_eq!(
        changed(&before, &after),
        [
            "missing: d",
            "missing: e-shm",
            "changed: f",
            "changed: g-shm",
            "new: b-shm",
            "new: c",
            "new: h-shm",
            "new: h-wal",
        ]
    );
}

struct Run {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

/// A process with both outputs read as they come.
struct Running {
    child: common::KillOnDrop,
    lines: Receiver<String>,
    stderr: JoinHandle<String>,
}

impl Running {
    fn spawn(mut command: Command) -> Self {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = common::KillOnDrop(command.spawn().unwrap());
        let (sender, lines) = mpsc::channel();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        let mut pipe = child.stderr.take().unwrap();
        let stderr = thread::spawn(move || {
            let mut text = String::new();
            pipe.read_to_string(&mut text).unwrap();
            text
        });
        Self {
            child,
            lines,
            stderr,
        }
    }

    /// Waits for the exit. `stdout` holds the lines already received.
    fn finish(mut self, mut stdout: String) -> Run {
        let end = Instant::now() + common::TIMEOUT;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < end, "the process did not exit");
            thread::sleep(Duration::from_millis(20));
        };
        while let Ok(line) = self.lines.recv_timeout(common::TIMEOUT) {
            stdout += &line;
            stdout += "\n";
        }
        Run {
            status,
            stdout,
            stderr: self.stderr.join().unwrap(),
        }
    }
}

fn convert_command(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tinyobserve"));
    command
        .args(["convert", "--config"])
        .arg(dir.join("config.toml"));
    command
}

/// Converts with every signal on `SQLite` but the metrics.
fn convert(dir: &Path) -> Run {
    convert_with(dir, ["sqlite", "parquet", "sqlite"])
}

fn convert_with(dir: &Path, engines: [&str; 3]) -> Run {
    write_config(dir, engines, 99, "");
    Running::spawn(convert_command(dir)).finish(String::new())
}

const OTHERS: &str = "logs: not converted, storage.logs is \"sqlite\"
traces: not converted, storage.traces is \"sqlite\"
";

/// What the output ends with once `days` are in Parquet.
fn summary(dir: &Path, days: &[u64]) -> String {
    summary_of(dir, "metric", "your dashboards show", days)
}

fn summary_of(dir: &Path, noun: &str, shown: &str, days: &[u64]) -> String {
    let mut bytes = 0;
    let mut removals = String::new();
    for &day in days {
        let main = day_file_of(dir, &format!("{noun}s"), day);
        let mut names = Vec::new();
        for suffix in ["", "-wal", "-shm"] {
            let path = PathBuf::from(format!("{}{suffix}", main.display()));
            if let Ok(file) = fs::metadata(&path) {
                bytes += file.len();
                names.push(path.display().to_string());
            }
        }
        writeln!(removals, "rm -- {}", names.join(" ")).unwrap();
    }
    let mut text = format!(
        "{noun} days converted: {}, their SQLite files use {} MB\n",
        days.len(),
        bytes.div_ceil(1_000_000)
    );
    if !days.is_empty() {
        writeln!(
            text,
            "Once {shown} these days, delete their SQLite files with:"
        )
        .unwrap();
        text += &removals;
    }
    text
}

/// Every metric answer over the days from `first` up to `end`, none of them empty.
fn answers(server: &Server, first: u64, end: u64) -> Vec<Value> {
    let range = json!({
        "start_unix_nano": (first * DAY).to_string(),
        "end_unix_nano": (end * DAY).to_string(),
    });
    let names = server.post("/api/metrics/names", &range);
    assert_eq!(names["metrics"].as_array().unwrap().len(), 5, "{names}");
    let mut answers = vec![names];
    for (name, aggregations) in [
        ("g", &["last", "sum", "max", "min", "avg"][..]),
        ("cumulative", &["rate", "last"]),
        ("delta", &["sum", "rate"]),
        ("h", &["p50", "p95"]),
        ("s", &["p50", "rate"]),
    ] {
        let mut query = range.clone();
        query["name"] = name.into();
        let tags = server.post("/api/metrics/tags", &query);
        assert_eq!(tags["series"], 1, "{name}: {tags}");
        answers.push(tags);
        query["step_nanos"] = (DAY / 4).to_string().into();
        for aggregation in aggregations {
            query["aggregation"] = (*aggregation).into();
            let result = server.post("/api/metrics/query", &query);
            let values = result["groups"][0]["values"].as_array();
            assert!(
                values.is_some_and(|values| values.iter().any(|value| !value.is_null())),
                "{name} {aggregation}: {result}"
            );
            answers.push(result);
        }
    }
    answers
}

#[test]
fn a_converted_history_answers_like_sqlite_did() {
    let now = today();
    let days = [now - 3, now - 2, now - 1];
    let dir = common::tmp("convert_history");
    let metrics = dir.join("data/metrics");
    fs::create_dir_all(&metrics).unwrap();
    sql(&sqlite_file(&dir, days[0]), ROWID);
    sql(&sqlite_file(&dir, days[1]), INLINE);
    let dir = seed(dir, &days);
    let server = Server::start(dir, "sqlite");
    let expected = answers(&server, days[0], now);
    let dir = server.stop();
    for (day, columns) in [(days[0], 5), (days[1], 6), (days[2], 7)] {
        let conn = rusqlite::Connection::open(sqlite_file(&dir, day)).unwrap();
        let found: u32 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('points')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(found, columns, "the layout of {}", day_name(day));
    }

    let run = convert(&dir);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let lines: String = days
        .iter()
        .map(|&day| format!("{}: 14 metric points converted\n", day_name(day)))
        .collect();
    let printed = format!("{OTHERS}{lines}{}", summary(&dir, &days));

    let server = Server::start(dir, "parquet");
    assert_eq!(answers(&server, days[0], now), expected);
    assert_eq!(run.stdout, printed);
    assert_eq!(run.stderr, "");
}

#[test]
fn converting_changes_no_sqlite_file() {
    let days = [today() - 2, today() - 1];
    let dir = seed(common::tmp("convert_unchanged"), &days[..1]);
    let server = Server::start(dir, "sqlite");
    ingest_metrics(server.ingest, "svc", every_kind(days[1]));
    let dir = server.kill();
    let wal = fs::metadata(format!("{}-wal", sqlite_file(&dir, days[1]).display()));
    assert!(wal.is_ok_and(|wal| wal.len() > 0), "no live WAL to read");
    let before = files(&dir.join("data"), ".sqlite");

    let run = convert(&dir);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let from_wal = format!("{}: 14 metric points converted\n", day_name(days[1]));
    assert!(run.stdout.contains(&from_wal), "{}", run.stdout);
    assert!(
        run.stdout.contains("metric days converted: 2"),
        "{}",
        run.stdout
    );
    let after = files(&dir.join("data"), ".sqlite");
    assert_eq!(changed(&before, &after), [""; 0]);
}

/// Runs the `rm` lines of `stdout` from the directory `from`.
fn remove_as_printed(stdout: &str, from: &Path) {
    let commands: String = stdout
        .lines()
        .filter(|line| line.starts_with("rm "))
        .map(|line| format!("{line}\n"))
        .collect();
    let shell = Command::new("sh")
        .args(["-ec", &commands])
        .current_dir(from)
        .status()
        .unwrap();
    assert!(shell.success(), "{commands}");
}

/// `tree` without the `SQLite` files of `day`.
fn without_sqlite_day(
    mut tree: BTreeMap<PathBuf, Vec<u8>>,
    dir: &Path,
    day: u64,
) -> BTreeMap<PathBuf, Vec<u8>> {
    let main = sqlite_file(dir, day);
    assert!(tree.remove(&main).is_some(), "{}", main.display());
    for suffix in ["-wal", "-shm"] {
        tree.remove(Path::new(&format!("{}{suffix}", main.display())));
    }
    tree
}

#[test]
fn the_printed_commands_delete_the_converted_files_and_nothing_else() {
    let [kept, day] = [today() - 2, today() - 1];
    let dir = seed(common::tmp("convert it's removal"), &[kept]);
    sql(
        &sqlite_file(&dir, kept),
        "DELETE FROM series WHERE name = 'delta';",
    );
    let server = Server::start(dir, "sqlite");
    ingest_metrics(server.ingest, "svc", every_kind(day));
    let dir = server.kill();
    let backup = PathBuf::from(format!("{}.backup", sqlite_file(&dir, day).display()));
    fs::write(backup, b"mine").unwrap();

    let run = convert(&dir);
    assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
    let before = files(&dir.join("data"), "");
    remove_as_printed(&run.stdout, &dir);
    let after = files(&dir.join("data"), "");
    let expected = without_sqlite_day(before, &dir, day);
    assert_eq!(
        after.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>()
    );
    assert!(after == expected, "a file that was kept changed");
}

#[test]
fn the_printed_commands_of_a_relative_data_dir_work_from_any_directory() {
    let day = today() - 1;
    let dir = seed(common::tmp("convert_relative"), &[day]);
    let config = write_config(&dir, ["sqlite", "parquet", "sqlite"], 99, "");
    let text = fs::read_to_string(&config).unwrap();
    let relative = text.replace(&format!("{:?}", dir.join("data")), "\"data\"");
    assert_ne!(relative, text);
    fs::write(config, relative).unwrap();
    let elsewhere = dir.join("elsewhere");
    let decoy = sqlite_file(&elsewhere, day);
    fs::create_dir_all(decoy.parent().unwrap()).unwrap();
    fs::write(&decoy, b"another installation").unwrap();

    let mut command = convert_command(&dir);
    command.current_dir(&*dir);
    let run = Running::spawn(command).finish(String::new());
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let before = files(&dir, "");
    remove_as_printed(&run.stdout, &elsewhere);
    assert!(decoy.exists(), "{}", run.stdout);
    let after = files(&dir, "");
    let expected = without_sqlite_day(before, &dir, day);
    assert!(after == expected, "{:?}", after.keys());
}

#[test]
fn the_summary_lists_the_shm_that_reading_a_wal_created() {
    let day = today() - 1;
    let server = Server::start(common::tmp("convert_no_shm"), "sqlite");
    ingest_metrics(server.ingest, "svc", every_kind(day));
    let dir = server.kill();
    let main = sqlite_file(&dir, day);
    let [wal, shm] =
        ["-wal", "-shm"].map(|suffix| PathBuf::from(format!("{}{suffix}", main.display())));
    fs::remove_file(&shm).unwrap();
    let before = files(&dir.join("data"), ".sqlite");
    assert!(!before[&wal].is_empty(), "no live WAL to read");

    let run = convert(&dir);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let from_wal = format!("{}: 14 metric points converted\n", day_name(day));
    assert!(run.stdout.contains(&from_wal), "{}", run.stdout);
    assert_eq!(stored_points(&dir, day).len(), 14);
    let removal = format!(
        "rm -- {} {} {}\n",
        main.display(),
        wal.display(),
        shm.display()
    );
    assert!(shm.exists(), "a file that does not exist: {}", run.stdout);
    assert!(run.stdout.ends_with(&removal), "{}", run.stdout);
    let after = files(&dir.join("data"), ".sqlite");
    assert_eq!(changed(&before, &after), [""; 0]);
}

/// A copy of the Parquet store of `signal`, whose writer has ended. A child that another test forks
/// can hold the lock of a store this process closed; nothing else ever opens the lock of a copy.
fn copy_of(dir: &Path, signal: &str) -> common::Tree {
    let copy = common::Tree(dir.join("copy"));
    let to = copy.join(signal);
    fs::create_dir_all(&to).unwrap();
    for file in fs::read_dir(dir.join("data").join(signal)).unwrap() {
        let file = file.unwrap();
        if !file.file_name().to_string_lossy().contains(".sqlite") {
            fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
    }
    copy
}

/// The Points of `day` as the Parquet store holds them.
fn stored_points(dir: &Path, day: u64) -> Vec<Point> {
    let copy = copy_of(dir, "metrics");
    let store = ParquetMetricStore::open(&copy).unwrap();
    store.scan_metrics(day * DAY, (day + 1) * DAY).unwrap()
}

#[test]
fn a_lock_left_on_a_closed_store_does_not_stop_a_test_from_reading_it() {
    let server = Server::start(common::tmp("parquet_left_lock"), "parquet");
    let time = now_nanos();
    ingest_metrics(server.ingest, "svc", vec![gauge("temp", time, 7)]);
    let dir = server.stop();
    // Stands for the copy of the lock file that a forked child holds.
    let held = fs::File::open(dir.join("data/metrics/lock")).unwrap();
    held.try_lock().unwrap();
    assert_eq!(stored_points(&dir, time / DAY).len(), 1);
}

fn times_and_values(dir: &Path, day: u64) -> Vec<(u64, PointValue)> {
    let points = stored_points(dir, day).into_iter();
    points
        .map(|point| (point.time_unix_nano, point.value))
        .collect()
}

#[test]
fn the_day_of_the_switch_holds_both_parts_once() {
    let day = today();
    let dir = common::tmp("convert_switch");
    let server = Server::start(dir, "sqlite");
    ingest_metrics(
        server.ingest,
        "svc",
        vec![gauge("temp", day * DAY + SEC, 1)],
    );
    let server = Server::start(server.stop(), "parquet");
    ingest_metrics(
        server.ingest,
        "svc",
        vec![gauge("temp", day * DAY + 2 * SEC, 2)],
    );
    let dir = server.stop();
    let both = [
        (day * DAY + SEC, PointValue::Gauge(Number::Int(1))),
        (day * DAY + 2 * SEC, PointValue::Gauge(Number::Int(2))),
    ];
    let query = json!({
        "name": "temp",
        "start_unix_nano": (day * DAY).to_string(),
        "end_unix_nano": ((day + 1) * DAY).to_string(),
        "step_nanos": DAY.to_string(),
        "aggregation": "sum",
    });

    let run = convert(&dir);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    assert_eq!(times_and_values(&dir, day), both);
    let server = Server::start(dir, "parquet");
    let result = server.post("/api/metrics/query", &query);
    assert_eq!(result["groups"][0]["values"], json!([3.0]), "{result}");
    let dir = server.stop();

    let run = convert(&dir);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    assert!(
        run.stdout
            .contains(&format!("{}: already converted\n", day_name(day))),
        "{}",
        run.stdout
    );
    assert_eq!(times_and_values(&dir, day), both);
    let server = Server::start(dir, "parquet");
    let result = server.post("/api/metrics/query", &query);
    assert_eq!(result["groups"][0]["values"], json!([3.0]), "{result}");
}

#[test]
fn a_day_that_gained_points_is_named_and_the_others_are_converted() {
    let [first, second, third] = [today() - 3, today() - 2, today() - 1];
    let dir = seed(common::tmp("convert_gained"), &[first, second]);
    let run = convert(&dir);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let converted = fs::read(parquet_file(&dir, second)).unwrap();
    let server = Server::start(dir, "sqlite");
    ingest_metrics(server.ingest, "svc", vec![gauge("g", second * DAY, 1)]);
    ingest_metrics(server.ingest, "svc", every_kind(third));
    let dir = server.stop();

    let run = convert(&dir);
    assert_eq!(run.status.code(), Some(1), "{}", run.stdout);
    assert_eq!(
        run.stderr,
        format!(
            "{}: not converted: SQLite has 15 rows and had 14 when the day was converted\nerror: metric days not converted: 1\n",
            day_name(second)
        )
    );
    assert_eq!(
        run.stdout,
        format!(
            "{OTHERS}{}: already converted\n{}: 14 metric points converted\n{}",
            day_name(first),
            day_name(third),
            summary(&dir, &[first, third])
        )
    );
    assert!(fs::read(parquet_file(&dir, second)).unwrap() == converted);
}

#[test]
fn a_day_whose_counts_differ_is_reported_and_not_converted() {
    let days = [today() - 3, today() - 2, today() - 1];
    let dir = seed(common::tmp("convert_counts"), &days);
    sql(
        &sqlite_file(&dir, days[1]),
        "DELETE FROM series WHERE name = 'delta';",
    );

    let run = convert(&dir);
    assert!(!parquet_file(&dir, days[1]).exists(), "{}", run.stdout);
    assert_eq!(run.status.code(), Some(1), "{}", run.stdout);
    assert_eq!(
        run.stderr,
        format!(
            "{}: not converted: expected 14 rows and 11 were written\nerror: metric days not converted: 1\n",
            day_name(days[1])
        )
    );
    assert!(parquet_file(&dir, days[2]).exists());
    assert_eq!(
        run.stdout,
        format!(
            "{OTHERS}{}: 14 metric points converted\n{}: 14 metric points converted\n{}",
            day_name(days[0]),
            day_name(days[2]),
            summary(&dir, &[days[0], days[2]])
        )
    );
}

#[test]
fn a_day_that_cannot_be_read_does_not_stop_the_others() {
    let days = [today() - 4, today() - 3, today() - 2, today() - 1];
    let dir = seed(common::tmp("convert_unreadable"), &days);
    let garbage = sqlite_file(&dir, days[1]);
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", garbage.display()));
    }
    fs::write(&garbage, [b'x'; 4096]).unwrap();
    sql(
        &sqlite_file(&dir, days[2]),
        "UPDATE series SET attributes = x'ff';",
    );

    let run = convert(&dir);
    assert!(parquet_file(&dir, days[3]).exists(), "{}", run.stderr);
    assert_eq!(run.status.code(), Some(1), "{}", run.stdout);
    let lines: Vec<_> = run.stderr.lines().collect();
    assert_eq!(lines.len(), 3, "{}", run.stderr);
    let start = format!("{}: not converted: ", day_name(days[1]));
    assert_eq!(lines[0], format!("{start}file is not a database"));
    let start = format!("{}: not converted: ", day_name(days[2]));
    assert!(
        lines[1].starts_with(&format!("{start}failed to decode Protobuf message")),
        "{}",
        lines[1]
    );
    assert_eq!(lines[2], "error: metric days not converted: 2");
    assert_eq!(
        run.stdout,
        format!(
            "{OTHERS}{}: 14 metric points converted\n{}: 14 metric points converted\n{}",
            day_name(days[0]),
            day_name(days[3]),
            summary(&dir, &[days[0], days[3]])
        )
    );
}

/// `convert` under a file size limit of 512 kB, which only the large day passes.
fn limited(dir: &Path, before: &str) -> Run {
    limited_with(dir, ["sqlite", "parquet", "sqlite"], before)
}

fn limited_with(dir: &Path, engines: [&str; 3], before: &str) -> Run {
    write_config(dir, engines, 99, "");
    let mut command = Command::new("sh");
    command
        .args(["-c", &format!("{before}ulimit -f 1000; exec \"$0\" \"$@\"")])
        .arg(env!("CARGO_BIN_EXE_tinyobserve"))
        .args(["convert", "--config"])
        .arg(dir.join("config.toml"))
        // A coverage profile is larger than the limit, and its write error would reach stderr.
        .env("LLVM_PROFILE_FILE", "/dev/null");
    Running::spawn(command).finish(String::new())
}

/// The next run converts what a stopped one left, the second day holding `large` added points.
fn finishes(dir: &Path, [first, second, third]: [u64; 3], large: usize) {
    let run = convert(dir);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!(
            "{OTHERS}{}: already converted\n{}: {} metric points converted\n{}: 14 metric points converted\n{}",
            day_name(first),
            day_name(second),
            large + 1,
            day_name(third),
            summary(dir, &[first, second, third])
        )
    );
    let counts = [first, second, third].map(|day| stored_points(dir, day).len());
    assert_eq!(counts, [14, large + 1, 14]);
}

/// Nothing was written for `day`.
fn untouched(dir: &Path, day: u64) {
    let found = files(&dir.join("data/metrics"), &day_name(day));
    assert!(
        found
            .keys()
            .all(|path| path.to_string_lossy().contains(".sqlite")),
        "{:?}",
        found.keys()
    );
}

#[test]
fn a_killed_conversion_keeps_the_finished_days() {
    let days = [today() - 3, today() - 2, today() - 1];
    let dir = large_middle_day(common::tmp("convert_killed"), days, 200_000);

    let run = limited(&dir, "");
    untouched(&dir, days[2]);
    // SIGXFSZ
    assert_eq!(run.status.signal(), Some(25), "{}", run.stderr);
    assert!(parquet_file(&dir, days[0]).exists());
    let second = files(&dir.join("data/metrics"), &day_name(days[1]));
    assert!(
        second.keys().all(|path| {
            let path = path.to_string_lossy();
            path.contains(".sqlite") || path.ends_with(".tmp")
        }),
        "{:?}",
        second.keys()
    );
    finishes(&dir, days, 200_000);
}

#[test]
fn a_full_disk_stops_the_conversion() {
    let days = [today() - 3, today() - 2, today() - 1];
    let dir = large_middle_day(common::tmp("convert_full"), days, 200_000);

    // With the signal ignored, a write past the limit returns EFBIG.
    let run = limited(&dir, "trap '' XFSZ; ");
    assert!(!parquet_file(&dir, days[2]).exists(), "{}", run.stdout);
    assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
    let stopped = format!("error: stopped at {}: ", day_name(days[1]));
    assert!(run.stderr.starts_with(&stopped), "{}", run.stderr);
    assert!(
        run.stderr.ends_with(
            "File too large (os error 27). Run the command again to convert the days left\n"
        ),
        "{}",
        run.stderr
    );
    assert_eq!(files(&dir.join("data/metrics"), ".tmp").len(), 0);
    assert!(!parquet_file(&dir, days[1]).exists());
    assert_eq!(
        run.stdout,
        format!(
            "{OTHERS}{}: 14 metric points converted\n{}",
            day_name(days[0]),
            summary(&dir, &days[..1])
        )
    );
    finishes(&dir, days, 200_000);
}

fn send(running: &Running, option: &str) {
    let pid = running.child.id().to_string();
    let sent = Command::new("kill").args([option, &pid]).status().unwrap();
    assert!(sent.success());
}

#[test]
fn a_signal_during_the_config_read_stops_the_conversion() {
    let dir = common::tmp("convert_signal_config");
    let config = dir.join("config.toml");
    let made = Command::new("mkfifo").arg(&config).status().unwrap();
    assert!(made.success());
    let running = Running::spawn(convert_command(&dir));
    // Opening for writing returns once the command has opened the FIFO to read it.
    let (send_writer, opened) = mpsc::channel();
    thread::spawn(move || send_writer.send(fs::File::options().write(true).open(config)));
    let writer = opened
        .recv_timeout(common::TIMEOUT)
        .expect("the config was not opened")
        .unwrap();
    send(&running, "-TERM");

    let run = running.finish(String::new());
    drop(writer);
    assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
    assert_eq!(
        run.stderr,
        "error: stopped by SIGTERM. Run the command again to convert the days left\n"
    );
    assert_eq!(run.stdout, "");
}

#[test]
fn a_signal_stops_the_conversion() {
    let days = [today() - 3, today() - 2, today() - 1];
    for (option, name) in [("-TERM", "SIGTERM"), ("-INT", "SIGINT")] {
        let dir = large_middle_day(common::tmp(&format!("convert_{name}")), days, 500_000);
        write_config(&dir, ["sqlite", "parquet", "sqlite"], 99, "");
        let running = Running::spawn(convert_command(&dir));
        let first = format!("{}: 14 metric points converted", day_name(days[0]));
        let mut stdout = String::new();
        common::wait_for(&running.lines, common::TIMEOUT, |line| {
            stdout += line;
            stdout += "\n";
            (line == first).then_some(())
        })
        .expect("the first day was not converted");
        send(&running, option);

        let run = running.finish(stdout);
        untouched(&dir, days[2]);
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert_eq!(
            run.stderr,
            format!("error: stopped by {name}. Run the command again to convert the days left\n")
        );
        assert_eq!(
            run.stdout,
            format!("{OTHERS}{first}\n{}", summary(&dir, &days[..1]))
        );
        assert!(!parquet_file(&dir, days[1]).exists());
        finishes(&dir, days, 500_000);
    }
}

#[test]
fn converting_while_the_service_runs_is_refused() {
    for engine in ["sqlite", "parquet"] {
        let dir = seed(
            common::tmp(&format!("convert_running_{engine}")),
            &[today() - 1],
        );
        let server = Server::start(dir, engine);
        let data = server.dir.join("data");
        // The running service may rewrite a -shm file at any time.
        let contents = || {
            let mut found = files(&data, "");
            for (path, bytes) in &mut found {
                if path.to_string_lossy().ends_with("-shm") {
                    bytes.fill(0);
                }
            }
            found
        };
        let before = contents();

        let run = convert(&server.dir);
        assert_eq!(changed(&before, &contents()), [""; 0], "{engine}");
        assert_eq!(run.status.code(), Some(1), "{engine}: {}", run.stdout);
        assert_eq!(run.stdout, "", "{engine}");
        assert_eq!(
            run.stderr,
            format!(
                "error: another tinyobserve process is using storage.data_dir {}\n",
                data.display()
            )
        );
    }
}

#[test]
fn signals_that_are_not_converted_are_named() {
    let dir = seed(common::tmp("convert_signals"), &[today() - 1]);
    write_config(&dir, ["sqlite", "sqlite", "sqlite"], 99, "");
    let before = files(&dir.join("data/metrics"), "");
    let run = Running::spawn(convert_command(&dir)).finish(String::new());
    let after = files(&dir.join("data/metrics"), "");
    assert_eq!(changed(&before, &after), [""; 0]);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "logs: not converted, storage.logs is \"sqlite\"
traces: not converted, storage.traces is \"sqlite\"
metrics: not converted, storage.metrics is \"sqlite\"
"
    );
}

#[test]
fn a_conversion_with_nothing_to_convert_opens_no_store() {
    let dir = common::tmp("convert_nothing");
    fs::create_dir(dir.join("data")).unwrap();

    let run = convert(&dir);
    assert!(!dir.join("data/metrics").exists(), "{}", run.stdout);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!(
            "{OTHERS}metrics: no SQLite days to convert\n{}",
            summary(&dir, &[])
        )
    );
}

#[test]
fn converting_a_missing_data_directory_creates_nothing() {
    let dir = common::tmp("convert_no_data");

    let run = convert(&dir);
    assert!(!dir.join("data").exists(), "{}", run.stdout);
    assert_eq!(run.status.code(), Some(1), "{}", run.stdout);
    assert_eq!(run.stdout, "");
    let start = format!(
        "error: cannot use storage.data_dir {}: ",
        dir.join("data").display()
    );
    assert!(run.stderr.starts_with(&start), "{}", run.stderr);
}

const LOGS_ONLY: [&str; 3] = ["parquet", "sqlite", "sqlite"];

const NOT_LOGS: &str = "traces: not converted, storage.traces is \"sqlite\"
metrics: not converted, storage.metrics is \"sqlite\"
";

fn log_summary(dir: &Path, days: &[u64]) -> String {
    summary_of(dir, "log", "your log searches show", days)
}

/// Four Batches of two services for `day`, each with a record at its first nanosecond.
fn varied_logs(server: &Server, day: u64) {
    for (batch, service) in (0..4_i64).zip(["api", "web"].into_iter().cycle()) {
        let records = (0..)
            .zip([1, 5, 9, 13, 17, 21])
            .map(|(n, severity)| {
                let outcome = if n % 2 == 0 { "failed" } else { "done" };
                let mut record = line(
                    day * DAY + n * SEC,
                    &format!("Request {batch}-{n} {outcome}"),
                );
                record.severity_number = severity;
                let k = if n < 3 { "a" } else { "b" };
                record.attributes = vec![attr("k", string(k))];
                if n == 4 {
                    record.body = Some(AnyValue {
                        value: Some(any_value::Value::IntValue(batch)),
                    });
                }
                record
            })
            .collect();
        ingest_service_logs(server, service, records);
    }
}

/// Every item the search of `signal` gives for `filter`, over pages of `limit`.
fn searched(server: &Server, signal: &str, filter: &Value, limit: usize) -> Vec<Value> {
    let mut request = filter.clone();
    request["limit"] = limit.into();
    let mut found = Vec::new();
    for _ in 0..1000 {
        let page = server.post(&format!("/api/{signal}/search"), &request);
        found.extend(page[signal].as_array().unwrap().iter().cloned());
        if page["next_cursor"].is_null() {
            return found;
        }
        request["cursor"] = page["next_cursor"].clone();
    }
    panic!("the pages do not end: {request}");
}

/// Every log answer over the days from `first` up to `end`, none of them empty.
fn log_answers(server: &Server, first: u64, end: u64) -> Vec<Value> {
    let range = json!({
        "start_unix_nano": (first * DAY).to_string(),
        "end_unix_nano": (end * DAY).to_string(),
    });
    let mut all = range.clone();
    all["service"] = "api".into();
    all["min_severity"] = "warn".into();
    all["attributes"] = json!({"k": "b"});
    all["text"] = "DONE".into();
    let mut filters = vec![range.clone(), all];
    for (key, value) in [
        ("service", json!("web")),
        ("min_severity", json!("error")),
        ("attributes", json!({"k": "a"})),
        ("text", json!("failed")),
    ] {
        let mut filter = range.clone();
        filter[key] = value;
        filters.push(filter);
    }
    let mut answers = Vec::new();
    for filter in filters {
        for limit in [1000, 3] {
            let found = searched(server, "logs", &filter, limit);
            assert!(!found.is_empty(), "{filter}");
            answers.push(found.into());
        }
        let counts = server.post("/api/logs/counts", &filter);
        assert_ne!(counts["total"], 0, "{filter}");
        answers.push(counts);
    }
    answers
}

/// The count of the port of log Monitors by service, the groups sorted.
fn counted(store: &impl LogStore, first: u64, end: u64) -> Vec<String> {
    let query = LogCountQuery {
        query: Query {
            start_unix_nano: first * DAY,
            end_unix_nano: end * DAY,
            service: None,
            min_severity_number: None,
            attributes: Vec::new(),
            text: None,
        },
        by: vec!["service.name".into()],
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut groups: Vec<_> = runtime
        .block_on(store.count(query))
        .unwrap()
        .iter()
        .map(|group| format!("{group:?}"))
        .collect();
    groups.sort();
    assert_eq!(groups.len(), 2, "{groups:?}");
    groups
}

#[test]
fn converted_logs_answer_like_sqlite_did() {
    let now = today();
    let days = [now - 3, now - 2, now - 1];
    let server = Server::start_logs(common::tmp("convert_logs"), "sqlite");
    for day in days {
        varied_logs(&server, day);
    }
    let expected = log_answers(&server, days[0], now);
    let dir = server.stop();

    let run = convert_with(&dir, LOGS_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let lines: String = days
        .iter()
        .map(|&day| format!("{}: 24 log records converted\n", day_name(day)))
        .collect();
    let printed = format!("{NOT_LOGS}{lines}{}", log_summary(&dir, &days));
    let data = dir.join("data");
    let groups = counted(&SqliteLogStore::start(&data).unwrap(), days[0], now);
    let copy = copy_of(&dir, "logs");
    assert_eq!(
        counted(&ParquetLogHandle::start(&copy).unwrap(), days[0], now),
        groups
    );

    let server = Server::start_logs(dir, "parquet");
    assert_eq!(log_answers(&server, days[0], now), expected);
    assert_eq!(run.stdout, printed);
    assert_eq!(run.stderr, "");
}

/// The bodies of the day, read one record a page.
fn bodies_one_by_one(server: &Server, day: u64) -> Vec<String> {
    let range = json!({
        "start_unix_nano": (day * DAY).to_string(),
        "end_unix_nano": ((day + 1) * DAY).to_string(),
    });
    let found = searched(server, "logs", &range, 1);
    found
        .iter()
        .map(|log| log["body"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_day_of_the_switch_holds_the_logs_of_both_parts_once() {
    let day = today();
    let shared = day * DAY + SEC;
    let server = Server::start_logs(common::tmp("convert_log_switch"), "sqlite");
    // Each part numbers its record at the shared nanosecond first.
    ingest_logs(
        &server,
        vec![line(shared, "sqlite"), line(shared + SEC, "sqlite later")],
    );
    let server = Server::start_logs(server.stop(), "parquet");
    ingest_logs(
        &server,
        vec![
            line(shared, "parquet"),
            line(shared - SEC, "parquet earlier"),
        ],
    );
    let dir = server.kill();
    let wal = files(&dir.join("data/logs"), ".wal");
    assert!(wal.values().any(|log| !log.is_empty()), "no live WAL");

    let run = convert_with(&dir, LOGS_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let server = Server::start_logs(dir, "parquet");
    let both = ["sqlite later", "sqlite", "parquet", "parquet earlier"];
    assert_eq!(bodies_one_by_one(&server, day), both);
    ingest_logs(&server, vec![line(shared, "after")]);
    let all = [
        "sqlite later",
        "after",
        "sqlite",
        "parquet",
        "parquet earlier",
    ];
    assert_eq!(bodies_one_by_one(&server, day), all);
    let dir = server.stop();

    let run = convert_with(&dir, LOGS_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let again = format!("{}: logs already converted\n", day_name(day));
    assert!(run.stdout.contains(&again), "{}", run.stdout);
    let server = Server::start_logs(dir, "parquet");
    assert_eq!(bodies_one_by_one(&server, day), all);
}

#[test]
fn a_log_day_that_is_not_converted_stops_no_other() {
    let [gained, garbage, good] = [today() - 3, today() - 2, today() - 1];
    let records = |day: u64| vec![line(day * DAY, "first"), line(day * DAY + SEC, "second")];
    let server = Server::start_logs(common::tmp("convert_log_failures"), "sqlite");
    ingest_logs(&server, records(gained));
    let dir = server.stop();
    let run = convert_with(&dir, LOGS_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);

    let server = Server::start_logs(dir, "sqlite");
    ingest_logs(&server, vec![line(gained * DAY + 2 * SEC, "third")]);
    ingest_logs(&server, records(good));
    ingest_metrics(server.ingest, "svc", every_kind(good));
    let dir = server.stop();
    for signal in ["logs", "metrics"] {
        fs::write(day_file_of(&dir, signal, garbage), [b'x'; 4096]).unwrap();
    }

    let run = convert_with(&dir, ["parquet", "parquet", "sqlite"]);
    assert_eq!(
        run.stderr,
        format!(
            "{}: not converted: file is not a database\n{}: logs not converted: SQLite has 3 rows and had 2 when the day was converted\n{}: logs not converted: file is not a database\nerror: metric days not converted: 1, log days not converted: 2\n",
            day_name(garbage),
            day_name(gained),
            day_name(garbage)
        )
    );
    assert_eq!(run.status.code(), Some(1), "{}", run.stdout);
    let name = day_name(good);
    assert_eq!(
        run.stdout,
        format!(
            "traces: not converted, storage.traces is \"sqlite\"\n{name}: 14 metric points converted\n{name}: 2 log records converted\n{}{}",
            summary(&dir, &[good]),
            log_summary(&dir, &[good])
        )
    );
    let before = files(&dir.join("data"), "");
    remove_as_printed(&run.stdout, &dir);
    let after = files(&dir.join("data"), "");
    let removed: Vec<_> = before
        .keys()
        .filter(|path| !after.contains_key(*path))
        .collect();
    let mains = [
        day_file_of(&dir, "logs", good),
        day_file_of(&dir, "metrics", good),
    ];
    assert!(mains.iter().all(|main| removed.contains(&main)));
    assert!(
        removed.iter().all(|path| {
            let path = path.to_string_lossy();
            mains
                .iter()
                .any(|main| path.starts_with(&*main.to_string_lossy()))
        }),
        "{removed:?}"
    );
}

#[test]
fn a_store_failure_stops_every_signal() {
    let days = [today() - 3, today() - 2, today() - 1];
    let dir = large_middle_day(common::tmp("convert_store_failure"), days, 200_000);
    let server = Server::start_logs(dir, "sqlite");
    ingest_logs(&server, vec![line(days[0] * DAY, "kept in SQLite")]);
    let dir = server.stop();

    let run = limited_with(&dir, ["parquet", "parquet", "sqlite"], "trap '' XFSZ; ");
    assert_eq!(files(&dir.join("data/logs"), ".parquet").len(), 0);
    assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
    let stopped = format!("error: stopped at {}: ", day_name(days[1]));
    assert!(run.stderr.starts_with(&stopped), "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!(
            "traces: not converted, storage.traces is \"sqlite\"\n{}: 14 metric points converted\n{}",
            day_name(days[0]),
            summary(&dir, &days[..1])
        )
    );
}

#[test]
fn a_full_disk_in_the_logs_part_keeps_the_converted_metrics() {
    let [metric_day, log_day] = [today() - 2, today() - 1];
    let server = Server::start(common::tmp("convert_log_full"), "sqlite");
    ingest_metrics(server.ingest, "svc", every_kind(metric_day));
    // Pseudo-random text, so the Parquet file passes the size limit.
    let mut state = 1_u64;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        char::from(b' ' + state.to_le_bytes()[0] % 95)
    };
    let records = (0..2000)
        .map(|n| {
            let body: String = std::iter::repeat_with(&mut random).take(1000).collect();
            line(log_day * DAY + n * SEC, &body)
        })
        .collect();
    ingest_logs(&server, records);
    let dir = server.stop();

    let run = limited_with(&dir, ["parquet", "parquet", "sqlite"], "trap '' XFSZ; ");
    let stopped = format!("error: stopped at logs {}: ", day_name(log_day));
    assert!(run.stderr.starts_with(&stopped), "{}", run.stderr);
    assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
    let logs = dir.join("data/logs");
    assert_eq!(files(&logs, ".parquet").len(), 0);
    assert_eq!(files(&logs, ".tmp").len(), 0);
    assert_eq!(
        run.stdout,
        format!(
            "traces: not converted, storage.traces is \"sqlite\"\n{}: 14 metric points converted\n{}{}",
            day_name(metric_day),
            summary(&dir, &[metric_day]),
            log_summary(&dir, &[])
        )
    );
}

const TRACES_ONLY: [&str; 3] = ["sqlite", "sqlite", "parquet"];

fn trace_summary(dir: &Path, days: &[u64]) -> String {
    summary_of(dir, "trace", "your trace searches show", days)
}

/// Four Batches of two services for the day of index `index`, each with three traces of a root
/// and a child. The roots of all Batches start at the same three times.
fn varied_spans(server: &Server, day: u64, index: u8) {
    for (batch, service) in (0..4_u8).zip(["api", "web"].into_iter().cycle()) {
        let spans = (0..3_u8)
            .flat_map(|n| {
                let trace = index * 12 + batch * 3 + n + 1;
                let start = day * DAY + u64::from(n) * SEC;
                let mut root = span(trace, 1, None, if n == 0 { "get" } else { "put" }, start);
                root.end_time_unix_nano = start + if n == 1 { SEC } else { 5 * SEC };
                let k = if n == 1 { "b" } else { "a" };
                root.attributes = vec![attr("k", string(k))];
                let mut child = span(trace, 2, Some(1), "query", start + SEC / 2);
                if n == 0 {
                    child.status = Some(SpanStatus {
                        code: 2,
                        message: "failed".into(),
                    });
                }
                [root, child]
            })
            .collect();
        ingest_service_spans(server, service, spans);
    }
}

/// Every search answer over the days from `first` up to `end`, then the lookup of every trace.
fn trace_answers(server: &Server, first: u64, end: u64) -> Vec<Value> {
    let range = json!({
        "start_unix_nano": (first * DAY).to_string(),
        "end_unix_nano": (end * DAY).to_string(),
    });
    let conditions = [
        ("service", json!("api")),
        ("operation", json!("get")),
        ("min_duration_nanos", json!((3 * SEC).to_string())),
        ("attributes", json!({"k": "a"})),
        ("errors_only", json!(true)),
    ];
    let mut all = range.clone();
    let mut filters = vec![range.clone()];
    for (key, value) in conditions {
        let mut filter = range.clone();
        filter[key] = value.clone();
        all[key] = value;
        filters.push(filter);
    }
    filters.push(all);
    let everything = searched(server, "traces", &range, 100);
    let mut answers = Vec::new();
    for (n, filter) in filters.iter().enumerate() {
        for limit in [100, 2] {
            let found = searched(server, "traces", filter, limit);
            assert!(!found.is_empty(), "{filter}");
            assert_eq!(found.len() < everything.len(), n > 0, "{filter}");
            answers.push(found.into());
        }
    }
    for trace in &everything {
        let id = json!({"trace_id": trace["trace_id"]});
        answers.push(server.post("/api/traces/get", &id));
    }
    answers
}

#[test]
fn converted_traces_answer_like_sqlite_did() {
    let now = today();
    let days = [now - 3, now - 2, now - 1];
    let server = Server::start_traces(common::tmp("convert_traces"), "sqlite");
    for (index, day) in (0..).zip(days) {
        varied_spans(&server, day, index);
    }
    // One trace over the midnight between the first two days.
    let midnight = days[1] * DAY;
    let mut root = span(100, 1, None, "midnight", midnight - 10 * SEC);
    root.kind = 2;
    root.events = vec![SpanEvent {
        time_unix_nano: midnight - 9 * SEC,
        name: "retried".into(),
        attributes: vec![attr("attempt", string("2"))],
    }];
    root.links = vec![SpanLink {
        trace_id: vec![101; 16],
        span_id: vec![3; 8],
        ..Default::default()
    }];
    let child = span(100, 2, Some(1), "after midnight", midnight + SEC);
    ingest_service_spans(&server, "api", vec![root, child]);
    let expected = trace_answers(&server, days[0], now);
    let dir = server.stop();
    // As a day file of a version from before the index.
    sql(
        &day_file_of(&dir, "traces", days[1]),
        "DROP INDEX spans_start_time",
    );

    let run = convert_with(&dir, TRACES_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let lines: String = days
        .iter()
        .zip([25, 25, 24])
        .map(|(&day, spans)| format!("{}: {spans} spans converted\n", day_name(day)))
        .collect();
    let printed = format!(
        "logs: not converted, storage.logs is \"sqlite\"
metrics: not converted, storage.metrics is \"sqlite\"
{lines}{}",
        trace_summary(&dir, &days)
    );

    let server = Server::start_traces(dir, "parquet");
    let id = json!({"trace_id": "64".repeat(16)});
    let root = &server.post("/api/traces/get", &id)["spans"][0];
    assert_eq!(root["kind"], 2, "{root}");
    assert_eq!(root["events"][0]["attributes"]["attempt"], "2", "{root}");
    assert_eq!(root["links"][0]["span_id"], "03".repeat(8), "{root}");
    assert_eq!(trace_answers(&server, days[0], now), expected);
    assert_eq!(run.stdout, printed);
    assert_eq!(run.stderr, "");
}

#[test]
fn the_day_of_the_switch_holds_the_spans_of_both_parts_once() {
    let day = today();
    let server = Server::start_traces(common::tmp("convert_trace_switch"), "sqlite");
    // Each part numbers its span at the shared time first.
    ingest_traces(
        &server,
        vec![
            span(5, 1, None, "sqlite", day * DAY + SEC),
            span(1, 1, None, "root", day * DAY + SEC),
            span(3, 1, None, "root", day * DAY - 10 * SEC),
        ],
    );
    let server = Server::start_traces(server.stop(), "parquet");
    ingest_traces(
        &server,
        vec![
            span(4, 1, None, "parquet", day * DAY + SEC),
            span(1, 2, Some(1), "child", day * DAY + 2 * SEC),
            span(3, 2, Some(1), "child", day * DAY + 3 * SEC),
        ],
    );
    let dir = server.kill();
    let wal = files(&dir.join("data/traces"), ".wal");
    assert!(wal.values().any(|log| !log.is_empty()), "no live WAL");

    let run = convert_with(&dir, TRACES_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let check = |server: &Server| {
        let range = json!({
            "start_unix_nano": (day * DAY).to_string(),
            "end_unix_nano": ((day + 1) * DAY).to_string(),
        });
        let found = searched(server, "traces", &range, 1);
        let ids: Vec<_> = found.iter().map(|trace| &trace["trace_id"]).collect();
        let expected = [3, 1, 5, 4].map(|trace| format!("0{trace}").repeat(16));
        assert_eq!(json!(ids), json!(expected));
        for trace in [1, 3] {
            let id = format!("0{trace}").repeat(16);
            let got = server.post("/api/traces/get", &json!({"trace_id": id}));
            let spans = got["spans"].as_array().unwrap().iter();
            let names: Vec<_> = spans.map(|span| span["name"].clone()).collect();
            assert_eq!(names, ["root", "child"], "{got}");
            assert_eq!(got["span_count"], 2, "{got}");
            assert_eq!(got["incomplete"], false, "{got}");
        }
    };
    let server = Server::start_traces(dir, "parquet");
    check(&server);
    let dir = server.stop();

    let run = convert_with(&dir, TRACES_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let again = format!("{}: traces already converted\n", day_name(day));
    assert!(run.stdout.contains(&again), "{}", run.stdout);
    check(&Server::start_traces(dir, "parquet"));
}

#[test]
fn a_trace_day_that_is_not_converted_stops_no_other() {
    let [gained, garbage, good] = [today() - 3, today() - 2, today() - 1];
    let spans = |day: u64| {
        vec![
            span(1, 1, None, "first", day * DAY),
            span(1, 2, Some(1), "second", day * DAY + SEC),
        ]
    };
    let server = Server::start_traces(common::tmp("convert_trace_failures"), "sqlite");
    ingest_traces(&server, spans(gained));
    let dir = server.stop();
    let run = convert_with(&dir, TRACES_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);

    let server = Server::start_traces(dir, "sqlite");
    ingest_traces(
        &server,
        vec![span(2, 1, None, "third", gained * DAY + 2 * SEC)],
    );
    ingest_traces(&server, spans(good));
    let dir = server.stop();
    fs::write(day_file_of(&dir, "traces", garbage), [b'x'; 4096]).unwrap();
    // A failure of the metrics, which come first.
    fs::create_dir_all(dir.join("data/metrics")).unwrap();
    fs::write(sqlite_file(&dir, garbage), [b'x'; 4096]).unwrap();

    let run = convert_with(&dir, ["parquet", "parquet", "parquet"]);
    assert_eq!(
        run.stderr,
        format!(
            "{}: not converted: file is not a database\n{}: traces not converted: SQLite has 3 rows and had 2 when the day was converted\n{}: traces not converted: file is not a database\nerror: metric days not converted: 1, trace days not converted: 2\n",
            day_name(garbage),
            day_name(gained),
            day_name(garbage)
        )
    );
    assert_eq!(run.status.code(), Some(1), "{}", run.stdout);
    assert_eq!(
        run.stdout,
        format!(
            "logs: no SQLite days to convert\n{}: 2 spans converted\n{}{}{}",
            day_name(good),
            summary(&dir, &[]),
            log_summary(&dir, &[]),
            trace_summary(&dir, &[good])
        )
    );
}

/// Sends one row of each signal at the start of `day`.
fn one_of_each(server: &Server, day: u64) {
    ingest_logs(server, vec![line(day * DAY, "one")]);
    ingest_metrics(server.ingest, "svc", vec![gauge("one", day * DAY, 1)]);
    ingest_traces(server, vec![span(1, 1, None, "one", day * DAY)]);
}

#[test]
fn the_startup_line_counts_only_the_days_not_converted() {
    const SQLITE: [&str; 3] = ["sqlite"; 3];
    const PARQUET: [&str; 3] = ["parquet"; 3];
    let [first, second] = [today() - 2, today() - 1];
    let launch = |dir, engines| Server::launch(dir, engines, 99, "");
    let check = |server: &Server, line: Option<(&str, usize)>| {
        for noun in ["log", "metric", "trace"] {
            let expected = line.map(|(engine, days)| unselected_line(noun, engine, days));
            assert_eq!(server.unselected(noun), expected.as_deref(), "{noun}");
        }
    };
    let server = launch(common::tmp("convert_startup_line"), SQLITE);
    one_of_each(&server, first);
    let dir = server.stop();
    let run = convert_with(&dir, PARQUET);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);

    let server = launch(dir, PARQUET);
    check(&server, None);
    one_of_each(&server, second);
    let server = launch(server.stop(), SQLITE);
    check(&server, Some(("parquet", 2)));
    one_of_each(&server, second);
    let server = launch(server.stop(), PARQUET);
    check(&server, Some(("sqlite", 1)));
}

#[test]
fn a_day_with_one_row_is_converted_in_the_singular() {
    let day = today() - 1;
    let server = Server::launch(common::tmp("convert_one_row"), ["sqlite"; 3], 99, "");
    one_of_each(&server, day);
    let dir = server.stop();

    let run = convert_with(&dir, ["parquet"; 3]);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let lines: String = ["metric point", "log record", "span"]
        .map(|row| format!("{}: 1 {row} converted\n", day_name(day)))
        .concat();
    assert!(run.stdout.starts_with(&lines), "{}", run.stdout);
}

#[test]
fn a_day_deleted_and_written_again_is_not_the_converted_one() {
    const SQLITE: [&str; 3] = ["sqlite"; 3];
    const PARQUET: [&str; 3] = ["parquet"; 3];
    let day = today() - 1;
    let launch = |dir| Server::launch(dir, SQLITE, 99, "");
    let server = launch(common::tmp("convert_written_again"));
    one_of_each(&server, day);
    let dir = server.stop();
    let data = dir.join("data");
    let backup = files(&data, ".sqlite");
    let run = convert_with(&dir, PARQUET);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    remove_as_printed(&run.stdout, &dir);

    // The same counts and times as before: only the Batch keys differ.
    let server = launch(dir);
    ingest_logs(&server, vec![line(day * DAY, "two")]);
    ingest_metrics(server.ingest, "svc", vec![gauge("two", day * DAY, 2)]);
    ingest_traces(&server, vec![span(2, 2, None, "two", day * DAY)]);
    let dir = server.kill();
    // The state of a server that exited while SQLite closed: a live WAL without its -shm.
    let shms = ["logs", "metrics", "traces"].map(|signal| {
        let main = day_file_of(&dir, signal, day);
        let wal = fs::metadata(format!("{}-wal", main.display()));
        assert!(wal.is_ok_and(|wal| wal.len() > 0), "no live WAL: {signal}");
        let shm = PathBuf::from(format!("{}-shm", main.display()));
        fs::remove_file(&shm).unwrap();
        shm
    });
    let before = files(&data, "");

    let run = convert_with(&dir, PARQUET);
    assert_eq!(run.status.code(), Some(1), "{}", run.stdout);
    let name = day_name(day);
    let refused = "not converted: SQLite has as many rows as when the day was converted, but their times, Batch keys or receipts differ";
    assert_eq!(
        run.stderr,
        format!(
            "{name}: {refused}\n{name}: logs {refused}\n{name}: traces {refused}\nerror: metric days not converted: 1, log days not converted: 1, trace days not converted: 1\n"
        )
    );
    assert!(!run.stdout.contains("rm "), "{}", run.stdout);
    assert_eq!(changed(&before, &files(&data, "")), [""; 0]);
    assert!(shms.iter().all(|shm| shm.exists()), "no -shm was created");

    for path in files(&data, ".sqlite").keys() {
        fs::remove_file(path).unwrap();
    }
    for (path, bytes) in &backup {
        fs::write(path, bytes).unwrap();
    }
    let run = convert_with(&dir, PARQUET);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let again = format!(
        "{name}: already converted\n{name}: logs already converted\n{name}: traces already converted\n"
    );
    assert!(run.stdout.starts_with(&again), "{}", run.stdout);
}

/// What tells a logs file from another by the rule without receipts.
fn keys_and_times(file: &Path) -> (Vec<i64>, (i64, i64, i64)) {
    let conn = rusqlite::Connection::open(file).unwrap();
    let mut select = conn
        .prepare("SELECT key FROM batches ORDER BY key")
        .unwrap();
    let keys = select.query_map([], |row| row.get(0)).unwrap();
    let times = conn
        .query_row(
            "SELECT count(*), min(time), max(time) FROM logs",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    (keys.map(Result::unwrap).collect(), times)
}

/// Stores each record in its own request, the second without a time, all received at noon.
fn store_around_an_untimed_record(data: &Path, day: u64, untimed: &str) {
    let store = SqliteLogStore::start(data).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for (time, body) in [
        (day * DAY + SEC, "early"),
        (0, untimed),
        ((day + 1) * DAY - SEC, "late"),
    ] {
        let record = tinyobserve_telemetry::LogRecord {
            time_unix_nano: time,
            observed_time_unix_nano: 0,
            severity_number: 17,
            severity_text: String::new(),
            body: Some(tinyobserve_telemetry::AnyValue::String(body.into())),
            attributes: Vec::new(),
            resource_attributes: Vec::new().into(),
            scope_name: "".into(),
            scope_version: "".into(),
            trace_id: Vec::new(),
            span_id: Vec::new(),
            flags: 0,
        };
        runtime
            .block_on(store.append(vec![record], day * DAY + DAY / 2))
            .unwrap();
    }
    drop(store);
    // The writer thread closes the file on its own time, and the last close removes the WAL.
    let wal = data.join(format!("logs/{}.sqlite-wal", day_name(day)));
    let end = Instant::now() + common::TIMEOUT;
    while wal.exists() {
        assert!(Instant::now() < end, "the store did not close");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_logs_day_that_differs_only_in_records_without_a_time_is_not_the_converted_one() {
    let day = today() - 1;
    let dir = common::tmp("convert_untimed_written_again");
    let data = dir.join("data");
    let file = day_file_of(&dir, "logs", day);
    store_around_an_untimed_record(&data, day, "converted");
    let converted = keys_and_times(&file);
    let backup = files(&data, ".sqlite");
    let run = convert_with(&dir, LOGS_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    remove_as_printed(&run.stdout, &dir);

    store_around_an_untimed_record(&data, day, "never converted");
    assert_eq!(keys_and_times(&file), converted);
    let before = files(&data, "");

    let run = convert_with(&dir, LOGS_ONLY);
    assert_eq!(run.status.code(), Some(1), "{}", run.stdout);
    let name = day_name(day);
    let refused = format!(
        "{name}: logs not converted: SQLite has as many rows as when the day was converted, but their times, Batch keys or receipts differ\n"
    );
    assert!(run.stderr.contains(&refused), "{}", run.stderr);
    assert!(!run.stdout.contains("rm "), "{}", run.stdout);
    assert_eq!(changed(&before, &files(&data, "")), [""; 0]);

    for path in files(&data, ".sqlite").keys() {
        fs::remove_file(path).unwrap();
    }
    for (path, bytes) in &backup {
        fs::write(path, bytes).unwrap();
    }
    let run = convert_with(&dir, LOGS_ONLY);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let again = format!("{name}: logs already converted\n");
    assert!(run.stdout.contains(&again), "{}", run.stdout);
}
