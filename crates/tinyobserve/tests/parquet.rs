#![cfg(feature = "parquet")]

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::Receiver;

use prost::Message;
use serde_json::{Value, json};
use tinyobserve_telemetry::day_name;
use tinyobserve_telemetry_otlp::{
    ExportMetricsServiceRequest, Gauge, Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics,
    metric, number_data_point,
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
    fn start(dir: common::Tree, engine: &str) -> Self {
        Self::launch(dir, engine, 99, "")
    }

    fn launch(dir: common::Tree, engine: &str, disk_cap_percent: u8, extra: &str) -> Self {
        let config = dir.join("config.toml");
        fs::write(
            &config,
            format!(
                "[ingest]\nlisten = \"127.0.0.1:0\"\ntokens = [\"secret\"]\n[api]\nlisten = \"127.0.0.1:0\"\ntokens = [\"reader\"]\n[storage]\ndata_dir = {:?}\nmetrics = \"{engine}\"\n[telemetry]\ndisk_cap_percent = {disk_cap_percent}\n{extra}",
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
    fn unselected(&self) -> Option<&str> {
        let mut lines = self.startup.iter();
        let line = lines.find(|line| line.starts_with("metric days of the "));
        line.map(String::as_str)
    }
}

fn unselected_line(engine: &str, days: usize) -> String {
    format!(
        "metric days of the {engine} engine, which is not selected, kept until retention but not queried: {days}"
    )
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
    assert_eq!(server.unselected(), None);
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
fn a_monitor_on_a_metric_fires_from_parquet() {
    let monitor = "[[alerting.monitors]]\nname = \"hot\"\ninterval_secs = 1\ncondition = { comparison = \">\", threshold = 50 }\nquery = { metric = \"temp\", aggregation = \"max\", step_secs = 1 }\nno_data = false\n";
    let server = Server::launch(common::tmp("parquet_alert"), "parquet", 99, monitor);
    // Into the future, so a late evaluation still has data in its Step.
    let start = now_nanos() - 3 * SEC;
    let points = (0..600)
        .map(|n| gauge("temp", start + n * SEC / 10, 90))
        .collect();
    ingest_metrics(server.ingest, "svc", points);
    common::wait_for(&server.lines, common::TIMEOUT, |line| {
        (line.starts_with("alert hot ") && line.ends_with("ok -> firing")).then_some(())
    })
    .expect("the Monitor never fired");
}

#[test]
fn a_failed_parquet_write_ends_the_process() {
    let mut server = Server::start(common::tmp("parquet_writer"), "parquet");
    let time = now_nanos() - SEC;
    // A folder where the log of the day has to be created.
    let day = day_name(time / DAY);
    fs::create_dir(server.metrics_dir().join(format!("{day}.0.wal"))).unwrap();
    let body = ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: None,
            scope_metrics: vec![ScopeMetrics {
                scope: None,
                metrics: vec![gauge("temp", time, 1)],
            }],
        }],
    }
    .encode_to_vec();
    let length = body.len().to_string();
    let headers = [
        ("authorization", "Bearer secret"),
        ("content-type", "application/x-protobuf"),
        ("content-length", &length),
    ];
    // The process can end before it answers, so the response is not read as HTTP.
    let mut stream = TcpStream::connect(server.ingest).unwrap();
    stream.set_read_timeout(Some(common::TIMEOUT)).unwrap();
    let head = common::head("POST", "/v1/metrics", &headers);
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(&body));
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
fn each_engine_shows_its_own_days_again_after_switching_back() {
    let server = Server::start(common::tmp("parquet_switch"), "sqlite");
    assert_eq!(server.unselected(), None);
    ingest_metrics(server.ingest, "svc", vec![gauge("first", now_nanos(), 1)]);

    let server = Server::start(server.stop(), "parquet");
    assert_eq!(server.unselected(), Some(&*unselected_line("sqlite", 1)));
    assert!(server.names().is_empty());
    ingest_metrics(server.ingest, "svc", vec![gauge("second", now_nanos(), 2)]);
    assert_eq!(server.names(), ["second"]);

    let server = Server::start(server.stop(), "sqlite");
    assert_eq!(server.unselected(), Some(&*unselected_line("parquet", 1)));
    assert_eq!(server.names(), ["first"]);

    let server = Server::start(server.stop(), "parquet");
    assert_eq!(server.names(), ["second"]);
}

#[test]
fn retention_and_the_disk_cap_delete_days_of_the_unselected_engine() {
    for (engine, other, ext) in [
        ("sqlite", "parquet", "parquet"),
        ("parquet", "sqlite", "sqlite"),
    ] {
        let server = Server::start(common::tmp(&format!("parquet_delete_{engine}")), engine);
        ingest_metrics(server.ingest, "svc", vec![gauge("temp", now_nanos(), 1)]);
        let metrics = server.metrics_dir();
        let expired = metrics.join(format!("1970-01-01.{ext}"));
        let old = metrics.join(format!("{}.{ext}", day_name(now_nanos() / DAY - 3)));
        let dir = server.stop();
        fs::write(&expired, b"x").unwrap();
        fs::write(&old, b"x").unwrap();

        let server = Server::start(dir, engine);
        assert!(!expired.exists(), "{engine}");
        assert!(old.exists(), "{engine}");
        assert_eq!(server.unselected(), Some(&*unselected_line(other, 1)));

        // A cap of 1 relies on the host disk being more than 1% used.
        let server = Server::launch(server.stop(), engine, 1, "");
        assert!(!old.exists(), "{engine}");
        assert_eq!(server.unselected(), None, "{engine}");
        assert_eq!(server.names(), ["temp"], "{engine}");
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
        "another process has the metric store in {} open",
        server.metrics_dir().display()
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
