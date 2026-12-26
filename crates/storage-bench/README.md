# tinyobserve-storage-bench

Times a storage adapter on the dataset of `tinyobserve-dataset-gen` (ADR 0046, ADR 0047, #612). The release build never compiles this crate, and CI never runs it.

## Where to measure

Measurements are taken only on oracle2, through `scripts/oracle2.sh`, which writes the results described in [docs/experiments/results/README.md](../../docs/experiments/results/README.md). A local run on the `small` dataset is a smoke check that the tool works, and its timings are not results.

## What is measured

The timed region is one call of a storage port: `append` for ingest, and `aggregate`, `names`, `scan`, `count_filters`, `search_traces` or `trace` for a query. There is no HTTP, no OTLP decoding and no Retention job in it. The tool decodes each file and converts it to a Batch before the timer starts, and it counts and drops the response after the timer stops.

There is no benchmark framework. Timing is `std::time::Instant` and the spread is the minimum and maximum of the samples.

## Usage

```
tinyobserve-storage-bench --store logs|metrics|traces --scenario NAME --data DIR --db DIR --commit SHA [--engine sqlite|parquet] [--runs N] [--warmup N] [--merge-every N]
tinyobserve-storage-bench --scenario verify --db DIR --against DIR --data DIR|--from DIR --day DATE [--metric NAME]
tinyobserve-storage-bench --scenario replay --from DIR --day DATE --batch-points N --db DIR --commit SHA [--engine sqlite|parquet] [--merge-every N]
```

- `--data` is the output directory of `tinyobserve-dataset-gen`, generated with the default `--start`, because the query windows are built from that start and from the number of files. A query first reads the first metrics file and exits 1 when its Points do not start at the default `--start`.
- `--db` is the parent directory for `ingest` and an existing store directory for a query.
- `--commit` is required. Pass `"$(git rev-parse HEAD)"`; a copy built in Docker has no `.git`.
- `--runs` is the number of timed samples, at least 1, default 5.
- `--warmup` is the number of untimed calls before the samples, default 1, `0` allowed. `ingest` ignores it.
- `--engine` is the storage adapter, default `sqlite`. `parquet` takes `--store logs` or `--store metrics` (see Parquet engine).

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

## Parquet engine

`parquet` is a Cargo feature of this crate, on by default. Build with `--no-default-features` to get a binary without the engine, to compare sizes; it refuses `--engine parquet` and has no `verify`.

`ingest` leaves the store as an acknowledged Batch does: the Points that no automatic flush wrote stay in the WAL and in memory. The tool never calls `flush`. A query replays that WAL when it opens the store, outside the timed region. The replay still counts in the CPU time and peak memory of the process.

`compact` (`--store logs` or `--store metrics`, with `--engine parquet`) times one `compact()` of the store at `--db`, which includes the flush of the buffer. Opening the store is not timed. There is no warm-up, `--runs` is 1 and can be omitted, and `items` is 0. The store is changed: ingest again to repeat it.

## Verify

`verify` compares the SQLite store `--db` with the Parquet store `--against`, both ingested from `--data`. It exits 1 at the first difference and names it. Otherwise it prints one JSON line with what it compared. It compares:

- every Point of `scan_metrics`, in 5-minute windows, bit for bit except that any NaN equals any NaN, and their number with the dataset's;
- the three bench queries;
- for the first metric of each kind, every aggregation that kind accepts, ungrouped and grouped by `service.name`, over a window at the start of the dataset and one at its middle.

`last` is compared on integer metrics only. The aggregation adds the last values of the Series of a group in an order that varies, so the same store can answer differently twice when the values are doubles or integers above 2^53. The dataset's integers are below that.

`queries_refused_by_both` counts the queries for which both stores returned the same error, such as the row cap. SQLite gets a 1 hour statement deadline here. Opening a store can change it: the Parquet store replays its WAL and truncates a torn tail.

## Replayed days

`replay` reads one UTC day of a SQLite store and appends it to a new store in `DB/run-1`, to measure the engines on recorded data. It needs the `parquet` feature.

- `--from` is a data directory that holds `metrics/DATE.sqlite`, a closed day file: replay and `verify` refuse one with a non-empty `-wal` file.
- The source is read with `scan_metrics`, which opens the day file for writing. The content of a closed day file stays the same, but SQLite may create `-wal` and `-shm` files next to it, and empty `logs` and `traces` directories appear in `--from`. Point `--from` at a copy, never at a live data directory.
- Batch boundaries are not stored. Consecutive Points with the same resource and the same timestamp second form a group, and groups are joined in time order while the Batch holds at most `--batch-points` Points. A larger group is one Batch. Pass the day's Points per Batch: `SELECT (SELECT count(*) FROM points) / (SELECT count(*) FROM batches)` on the day file. Both engines get the same Batches.
- The rebuilt Batches differ from the original ones in their size and members. The original ones followed the requests of the senders and the order of arrival. The rebuilt ones follow time order, so late Points are never late and a Batch never spans a wide time range. Retried Batches are not replayed.
- The JSON has the fields of `ingest`, with one sample, the summed time of the `append` calls, and `batches` and `batch_points`.
- `--merge-every N`, with `--engine parquet`, on `ingest` too, runs a thread that calls `merge_segments(N)` while the appends go on: a day with at least N segments is merged into its `D.parquet`. Nothing is merged after the last append, so up to N-1 segments stay, or more if they were flushed during the last merge. The JSON adds `merge_every`, `merges`, `merge_total_ns` and `merge_max_ns`.

A query on a replayed store takes `--day DATE` instead of `--data`. `p95-by-service` and `rate` cover the last 6 hours of the day, `names` the whole day. `--metric NAME` replaces the metric of `p95-by-service` or `rate`. `compact` takes `--day` too.

`verify --from DIR --day DATE` compares two replayed stores: every Point of the day, the Point count of each 5-minute window with the source's, `names`, and the aggregations above for the first metric of each kind and for `--metric`. It scans with up to 4 threads. Its summary holds counts and no metric name. A difference names the window or the query, and the metric, but shows no value.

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
| `store`, `scenario`, `engine` | what was measured |
| `runs`, `warmup` | as passed |
| `unit` | always `ns` |
| `median` | median of the samples; an even count takes the lower middle plus half the gap |
| `min`, `max` | the spread |
| `samples` | one value per run, in run order |
| `items` | items of one run (ingest) or of the last call (query) |
| `items_per_second` | `items * 1e9 / median` for ingest, `null` for a query |
| `append_max_ns` | the slowest single `append` of all runs for `ingest`, `null` otherwise |
| `commit`, `host` | the `--commit` value and the kernel host name, `unknown` if unreadable |

An ingest sample is the summed time of the `append` calls of every file of one run.

## Exit codes

- `0`: one JSON line on stdout.
- `1`: a difference found by `verify`, an I/O or store error, a query that returned nothing, a query on a dataset not generated with the default `--start`, or a query that failed. A statement that reaches its 10 s deadline prints a line ending in `storage read timed out` on stderr and no JSON (#619).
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
