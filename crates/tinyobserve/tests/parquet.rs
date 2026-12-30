#![cfg(feature = "parquet")]

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;

use prost::Message;
use serde_json::{Value, json};
use tinyobserve_telemetry::day_name;
use tinyobserve_telemetry_otlp::{
    ExportLogsServiceRequest, ExportMetricsServiceRequest, ExportTraceServiceRequest, Gauge,
    LogRecord, Metric, NumberDataPoint, Resource, ResourceLogs, ResourceMetrics, ResourceSpans,
    ScopeLogs, ScopeMetrics, ScopeSpans, Span, metric, number_data_point,
};
use tinyobserve_telemetry_parquet::ParquetMetricStore;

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
        let config = dir.join("config.toml");
        fs::write(
            &config,
            format!(
                "[ingest]\nlisten = \"127.0.0.1:0\"\ntokens = [\"secret\"]\n[api]\nlisten = \"127.0.0.1:0\"\ntokens = [\"reader\"]\n[storage]\ndata_dir = {:?}\nlogs = \"{logs}\"\nmetrics = \"{metrics}\"\ntraces = \"{traces}\"\n[telemetry]\ndisk_cap_percent = {disk_cap_percent}\n{extra}",
                dir.join("data").display().to_string()
            ),
        )
        .unwrap();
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

fn logs_request(records: Vec<LogRecord>) -> Vec<u8> {
    ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: Some(Resource {
                attributes: vec![attr("service.name", string("svc"))],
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
    let body = logs_request(records);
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

fn traces_request(spans: Vec<Span>) -> Vec<u8> {
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: vec![attr("service.name", string("svc"))],
            }),
            scope_spans: vec![ScopeSpans { scope: None, spans }],
        }],
    }
    .encode_to_vec()
}

fn ingest_traces(server: &Server, spans: Vec<Span>) {
    let body = traces_request(spans);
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
    let data = server.dir.join("data");
    let metrics = server.metrics_dir();
    let dir = server.stop();
    let store = ParquetMetricStore::open(&data).unwrap();
    assert_eq!(store.scan_metrics(0, u64::MAX).unwrap().len(), 1);
    let mut files = fs::read_dir(metrics).unwrap();
    assert!(files.all(|file| !file.unwrap().path().to_string_lossy().contains(".sqlite")));
    drop(dir);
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
    let body = logs_request(vec![line(now_nanos(), "lost")]);
    let folder = server.logs_dir();
    write_ends_the_process(server, &folder, "/v1/logs", &body);
}

#[test]
fn a_failed_parquet_trace_write_ends_the_process() {
    let server = Server::start_traces(common::tmp("parquet_trace_writer"), "parquet");
    let body = traces_request(vec![span(1, 1, None, "lost", now_nanos())]);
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
