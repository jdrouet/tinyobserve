use divan::Bencher;
use serde_json::{Value, json};
use tinyobserve_telemetry::{Search, Signal};
use tinyobserve_telemetry_api::Routes;
use tinyobserve_telemetry_sqlite::SqliteLogStore;
use tokio::runtime::Runtime;

mod common;

use common::{BASE, hex, logs_body, metrics_body, trace_id, traces_body};

const BATCHES: u64 = 10;
const SIZE: u64 = 1000;
const SECOND: u64 = 1_000_000_000;

fn main() {
    divan::main();
}

fn measure(
    bencher: Bencher,
    path: &str,
    body: &Value,
    routes: &Routes<SqliteLogStore>,
    rt: &Runtime,
) {
    let body = body.to_string();
    bencher.bench_local(|| {
        let (status, _) = rt.block_on(routes.post(path, body.as_bytes()));
        assert_eq!(status, 200);
    });
}

#[divan::bench]
fn logs(bencher: Bencher) {
    let (runtime, store, ingest) = common::start("query-logs");
    // Batch k spans `SIZE` ns ending at its receipt time, so no two batches are identical.
    for k in 1..=BATCHES {
        let received = BASE + k * SIZE;
        let body = logs_body(SIZE, received, false);
        common::ingest(&runtime, &ingest, Signal::Logs, &body, false, received);
    }
    let routes = Routes::new(Search::new(store), 10);
    let body = json!({
        "start_unix_nano": BASE.to_string(),
        "end_unix_nano": (BASE + BATCHES * SIZE + 1).to_string(),
        "text": "accepted",
        "limit": 1000,
    });
    let (status, reply) =
        runtime.block_on(routes.post("/api/logs/search", body.to_string().as_bytes()));
    assert_eq!(status, 200);
    // One log in ten says "accepted": 100 per batch, 1000 in all, and the limit holds them all.
    let reply: Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!(reply["logs"].as_array().unwrap().len(), 1000);
    assert!(reply["next_cursor"].is_null());
    measure(bencher, "/api/logs/search", &body, &routes, &runtime);
}

#[divan::bench]
fn metrics(bencher: Bencher) {
    let (runtime, store, ingest) = common::start("query-metrics");
    let span = SIZE * SECOND;
    for k in 1..=BATCHES {
        let received = BASE + k * span;
        let body = metrics_body(SIZE, received, false, SECOND);
        common::ingest(&runtime, &ingest, Signal::Metrics, &body, false, received);
    }
    let routes = Routes::new(Search::new(store), 10);
    let body = json!({
        "name": "http.requests",
        "start_unix_nano": BASE.to_string(),
        "end_unix_nano": (BASE + BATCHES * span).to_string(),
        "step_nanos": (60 * SECOND).to_string(),
        "aggregation": "rate",
        "by": ["host"],
    });
    let (status, reply) =
        runtime.block_on(routes.post("/api/metrics/query", body.to_string().as_bytes()));
    assert_eq!(status, 200);
    let reply: Value = serde_json::from_slice(&reply).unwrap();
    assert!(reply["timestamps_unix_nano"].as_array().unwrap().len() > 1);
    assert!(reply.to_string().contains("host-0"));
    measure(bencher, "/api/metrics/query", &body, &routes, &runtime);
}

#[divan::bench]
fn traces(bencher: Bencher) {
    let (runtime, store, ingest) = common::start("query-traces");
    let received = BASE + SIZE;
    let body = traces_body(SIZE, received, false);
    common::ingest(&runtime, &ingest, Signal::Traces, &body, false, received);
    let routes = Routes::new(Search::new(store), 10);
    let body = json!({ "trace_id": hex(&trace_id(received, 0)) });
    let (status, reply) =
        runtime.block_on(routes.post("/api/traces/get", body.to_string().as_bytes()));
    assert_eq!(status, 200);
    assert!(
        String::from_utf8(reply)
            .unwrap()
            .contains("0000000000000001")
    );
    measure(bencher, "/api/traces/get", &body, &routes, &runtime);
}
