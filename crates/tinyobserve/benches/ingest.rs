use divan::Bencher;
use tinyobserve_telemetry::Signal;

mod common;

use common::{BASE, logs_body, metrics_body, traces_body};

fn main() {
    divan::main();
}

fn body(signal: Signal, n: u64, received: u64, gzip: bool) -> Vec<u8> {
    match signal {
        Signal::Logs => logs_body(n, received, gzip),
        Signal::Metrics => metrics_body(n, received, gzip, 1_000),
        Signal::Traces => traces_body(n, received, gzip),
    }
}

fn run(bencher: Bencher, signal: Signal, n: u64, gzip: bool) {
    let (runtime, store, ingest) = common::start(&format!("ingest-{}-{n}-{gzip}", signal.as_str()));
    let warm_up = BASE;
    common::ingest(
        &runtime,
        &ingest,
        signal,
        &body(signal, n, warm_up, gzip),
        gzip,
        warm_up,
    );
    assert!(common::stored_bytes(&runtime, &store, signal) > 0);
    let mut k = 0;
    bencher
        .with_inputs(|| {
            // Each batch needs its own times: an identical Batch is rolled back as a duplicate.
            k += 1;
            let received = BASE + k * n * 1_000;
            (body(signal, n, received, gzip), received)
        })
        .bench_local_values(|(body, received)| {
            common::ingest(&runtime, &ingest, signal, &body, gzip, received);
        });
}

#[divan::bench(args = [1, 1000])]
fn logs(bencher: Bencher, n: u64) {
    run(bencher, Signal::Logs, n, false);
}

#[divan::bench(args = [1, 1000])]
fn metrics(bencher: Bencher, n: u64) {
    run(bencher, Signal::Metrics, n, false);
}

#[divan::bench(args = [1, 1000])]
fn traces(bencher: Bencher, n: u64) {
    run(bencher, Signal::Traces, n, false);
}

#[divan::bench]
fn logs_gzip(bencher: Bencher) {
    run(bencher, Signal::Logs, 1000, true);
}

#[divan::bench]
fn metrics_gzip(bencher: Bencher) {
    run(bencher, Signal::Metrics, 1000, true);
}

#[divan::bench]
fn traces_gzip(bencher: Bencher) {
    run(bencher, Signal::Traces, 1000, true);
}
