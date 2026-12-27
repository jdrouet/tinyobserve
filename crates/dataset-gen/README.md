# tinyobserve-dataset-gen

Writes a seeded OTLP dataset for load tests and benchmarks (ADR 0046). The
shape follows counts read from a production instance. All names, addresses and
bodies are synthetic. The release build never compiles this crate.

```
cargo run --release -p tinyobserve-dataset-gen -- --out DIR [--seed N] [--size day|6h|small] [--start UNIX_SECONDS]
```

- `--out` is required and must be missing or empty.
- `--seed` defaults to 1. The same seed and size give byte-identical files.
- `--size` is `day` (1440 minutes, the default), `6h` (the first 360 minutes of the same catalogue, 720 metrics files) or `small` (the first 15 minutes of the same catalogue).
- `--start` defaults to 1796860800 (2026-12-10T00:00:00Z).

## Layout

```
DIR/metrics/NNNNNN.pb   one file per 30 s tick   (2880 for a day)
DIR/logs/NNNNNN.pb      one file per 60 s window (1440 for a day)
DIR/traces/NNNNNN.pb    one file per 60 s window (1440 for a day)
```

Each file is one uncompressed `ExportMetricsServiceRequest`,
`ExportLogsServiceRequest` or `ExportTraceServiceRequest`, so one file is one
Batch. File names are zero-padded, so lexical order is time order.

- The storage benchmarks (#612) read these files; see [../storage-bench/README.md](../storage-bench/README.md).
- The load scenarios (#613) POST each file once as `application/x-protobuf` to `/v1/metrics`, `/v1/logs` and `/v1/traces`; see [../../load/README.md](../../load/README.md).

A day holds about 10.5 million metric Points over 5359 Series, 27,360 log
records and 532,800 Spans. `small` is about 1/96 of that. The run prints the
Series count and kind split, the Points, log records and Spans per run and per
day, the log severity mix, the Trace count, and the bytes written per Signal.

## Times

Times are `--start` plus an offset. The offsets and values never depend on
`--start`, so the same content can be moved in time, except that cumulative
start times, which equal `--start`, become 1 ns at `--start 0`. The default
start is for benchmarks that read the data back. A script that POSTs it to a
running instance must pass a recent `--start`, because ingest sets aside
records older than Retention or more than 1 hour in the future. The default
Retention is 7 days for logs and traces and 30 days for metrics; all three are
configurable.

- `day`: pick `--start` between now - 7 days and now - 23 hours, so the last
  record of the run is at most 1 hour ahead.
- `6h`: pick `--start` between now - 7 days and now - 5 hours.
- `small`: any time within the last 7 days.

## Posting a file twice

The content key of ADR 0016 is per Batch part and per day file. Two different
files never collapse, but the same file posted twice to one instance is stored
once. A scenario that loops over the dataset gets the repeats deduplicated.
