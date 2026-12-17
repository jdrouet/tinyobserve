# tinyobserve-storage-bench

Times the storage adapter on the dataset of `tinyobserve-dataset-gen` (ADR 0046, ADR 0047, #612). The release build never compiles this crate, and CI never runs it.

## Where to measure

Measurements are taken only on oracle2, through `scripts/oracle2.sh`, which writes the results described in [docs/experiments/results/README.md](../../docs/experiments/results/README.md). A local run on the `small` dataset is a smoke check that the tool works, and its timings are not results.

## What is measured

The timed region is one call of a storage port: `append` for ingest, and `aggregate`, `names`, `scan`, `count_filters`, `search_traces` or `trace` for a query. There is no HTTP, no OTLP decoding and no Retention job in it. The tool decodes each file and converts it to a Batch before the timer starts, and it counts and drops the response after the timer stops.

There is no benchmark framework. Timing is `std::time::Instant` and the spread is the minimum and maximum of the samples.

## Usage

```
tinyobserve-storage-bench --store logs|metrics|traces --scenario NAME --data DIR --db DIR --commit SHA [--runs N] [--warmup N]
```

- `--data` is the output directory of `tinyobserve-dataset-gen`, generated with the default `--start`, because the query windows are built from that start and from the number of files. A query first reads the first metrics file and exits 1 when its Points do not start at the default `--start`.
- `--db` is the parent directory for `ingest` and an existing store directory for a query.
- `--commit` is required. Pass `"$(git rev-parse HEAD)"`; a copy built in Docker has no `.git`.
- `--runs` is the number of timed samples, at least 1, default 5.
- `--warmup` is the number of untimed calls before the samples, default 1, `0` allowed. `ingest` ignores it.

| Store | Scenario | Port call | Window | Items |
| --- | --- | --- | --- | --- |
| logs | `ingest` | `LogStore::append` | every file | log records |
| logs | `text-search` | `LogStore::scan`, text `accepted`, default limit | whole dataset | records returned |
| logs | `severity-counts` | `LogStore::count_filters`, no filter | whole dataset | severity total |
| metrics | `ingest` | `MetricStore::append` | every file | Points |
| metrics | `p95-by-service` | `MetricStore::aggregate`, `http.server.request.duration`, P95 by `service.name`, 60 s step | last 6 hours | groups |
| metrics | `rate` | `MetricStore::aggregate`, `traefik_00`, Rate, 60 s step | last 6 hours | groups |
| metrics | `names` | `MetricStore::names` | whole dataset | names |
| traces | `ingest` | `TraceStore::append` | every file | Spans |
| traces | `search` | `TraceStore::search_traces`, no filter, default limit | last 15 minutes | Traces |
| traces | `lookup` | `TraceStore::trace` | the first Trace of the first file | Spans |

A window is clipped to the dataset, so `small` (15 minutes) uses the whole dataset for every query. A query that returns no items exits 1 with "returned nothing: was --db ingested from this --data?".

On day data `severity-counts` can be partial: read it as a lower bound, not as a correctness check.

## Layout

`ingest` with `--runs N` writes `DB/run-1` to `DB/run-N`. Each directory is created before any timing, and an existing one is a usage error. Nothing is deleted, so N full copies stay on disk (approximately 0.75 GB of disk per run for a day of metrics). Pass `--runs` for day ingest with that in mind.

A query takes `--db DB/run-1`. It needs an existing directory, because opening a missing one would create an empty store.

Ingest appends one Batch at a time, with one Batch in flight. Its items per second are bounded by the latency of one append, so they are not comparable with the k6 load test of #613.

For a baseline, run `--runs 1` ingest once per process into a distinct parent directory, wait for the process to exit, and keep the whole run directory including the WAL sidecar files. With `--runs` above 1, a store of an earlier run can still be closing while a later run is timed. An interrupted ingest can leave partial output; retry with a fresh parent.

## Warm and cold

A warm measurement is one process with the defaults: the warm-up calls and the timed calls share one open store. SQLite opens its day-file connections inside the first call, warm or cold.

A cold measurement is one sample per process on a dropped page cache. Use a prebuilt binary and drop the cache before each process:

```
sudo sh -c 'echo 3 > /proc/sys/vm/drop_caches'
target/release/tinyobserve-storage-bench ... --runs 1 --warmup 0
```

## Results

Stdout is exactly one JSON line and progress goes to stderr. Redirect stdout to one file per invocation.

| Field | Meaning |
| --- | --- |
| `store`, `scenario` | what was measured |
| `runs`, `warmup` | as passed |
| `unit` | always `ns` |
| `median` | median of the samples; an even count takes the lower middle plus half the gap |
| `min`, `max` | the spread |
| `samples` | one value per run, in run order |
| `items` | items of one run (ingest) or of the last call (query) |
| `items_per_second` | `items * 1e9 / median` for ingest, `null` for a query |
| `commit`, `host` | the `--commit` value and the kernel host name, `unknown` if unreadable |

An ingest sample is the summed time of the `append` calls of every file of one run.

## Exit codes

- `0`: one JSON line on stdout.
- `1`: an I/O or store error, a query that returned nothing, a query on a dataset not generated with the default `--start`, or a query that failed. A statement that reaches its 10 s deadline prints a line ending in `storage read timed out` on stderr and no JSON (#619).
- `2`: a usage error, with the usage line on stderr.

## Walkthrough: local smoke check

This checks that the tool works on the `small` dataset. It is not a measurement. From the repository root:

```
cargo build --release -p tinyobserve-dataset-gen -p tinyobserve-storage-bench
W="$(mktemp -d)"
BENCH=target/release/tinyobserve-storage-bench
COMMIT="$(git rev-parse HEAD)"
target/release/tinyobserve-dataset-gen --out "$W/data" --size small

for store in logs metrics traces; do
  $BENCH --store "$store" --scenario ingest --data "$W/data" --db "$W/db-$store" \
    --commit "$COMMIT" --runs 3 > "$W/$store-ingest.json"
done

q() { $BENCH --store "$1" --scenario "$2" --data "$W/data" --db "$W/db-$1/run-1" \
    --commit "$COMMIT" > "$W/$1-$2.json"; }
q logs text-search; q logs severity-counts
q metrics p95-by-service; q metrics rate; q metrics names
q traces search; q traces lookup

cat "$W"/*.json
```
