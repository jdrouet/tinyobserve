# Storage benchmarks are a dev-tool binary over the storage adapter

Amended by ADR 0054: divan, which this ADR rejected, runs through codspeed-divan-compat as CodSpeed regression benchmarks in CI, where this ADR said benchmarks never run; storage timings still come only from this tool on oracle2.

Issue #612. Storage changes need numbers: how long a day of Batches takes to ingest, and how long the dashboard queries take on a day of data. The measurement must run on any machine against the dataset of ADR 0046 and must not depend on HTTP, OTLP decoding or a benchmark framework.

## Decision

1. **A dev-tool binary.** `crates/storage-bench`, package `tinyobserve-storage-bench`, is a binary crate. It decodes the dataset files with the OTLP adapter and calls the storage adapter's ports directly. `tinyobserve` does not depend on it, so the release build, the Dockerfile and the `-p tinyobserve` lines of the Gate never compile it.
2. **Only the port call is timed.** Reading and decoding a file, converting it to a Batch, and counting or dropping the response are outside the timed region. The sample is the `.await` of one `append`, `aggregate`, `names`, `scan`, `count_filters`, `search_traces` or `trace` call. The store is called directly, not through `Ingest`, because the Retention window would drop the Points of the default start.
3. **A fixed scenario set.** Each store has `ingest` and its dashboard queries (logs: `text-search`, `severity-counts`; metrics: `p95-by-service`, `rate`, `names`; traces: `search`, `lookup`). The query windows come from the default start of ADR 0046 and the number of files, so a query needs the dataset it was ingested from, and exits 1 when the first metrics file's Points do not start at the default `--start` (#625).
4. **Ingest keeps every run.** Run `i` of an ingest writes `DB/run-i`. Each directory is claimed with a non-recursive `create_dir` before any timing, so a concurrent or repeated invocation fails instead of sharing a store. Nothing is deleted. A query reads one of these directories, normally `DB/run-1`.
5. **Warm and cold.** One process measures `--warmup` untimed calls and then `--runs` timed calls on one open store. A cold sample is one call of a fresh process after the page cache was dropped, so the runner starts a prebuilt binary with `--runs 1 --warmup 0` once per cold sample.
6. **No framework.** Timing is `std::time::Instant`. Each sample is in nanoseconds. The result is the median with the minimum and maximum as the spread. There is no new dependency.
7. **One JSON line.** Stdout holds exactly one JSON line per invocation and progress goes to stderr. `--commit` is required, because a Docker-built copy has no `.git`. A failed query, including a statement that reaches its 10 s deadline (#619), exits 1 with no JSON.
8. **Never in CI.** Timings on shared runners are noise. The crate has unit tests on small fixtures, which `cargo test --workspace` runs. The benchmarks themselves run by hand, and results are measured only on oracle2 through the runner (#614).

## Consequences

- A storage change can be compared on the same dataset, commit and host, with one JSON file per invocation.
- An ingest of N runs leaves N full copies of the store on disk, about 0.75 GB per run for a day of metrics. The runner chooses `--runs`.
- Ingest appends one Batch at a time, so its throughput is bounded by the latency of one append. It is not comparable with the load test of #613, which posts concurrently over HTTP.
- A store of an earlier run can still be closing or checkpointing in a detached thread while a later run is timed. A multi-run ingest carries that noise. For a baseline, run `--runs 1` once per process into a distinct parent directory.
- ADR 0003 gets an amendment: a dev-tool binary outside the release build may also call the storage adapter with Batches decoded by the OTLP adapter.

## Considered Options

- **criterion or divan**: rejected. They add a dependency, they run many iterations in one process, and a cold sample needs a fresh process.
- **A `[[bench]]` in `telemetry-sqlite`**: rejected. It would need `telemetry-otlp`, and adapters must not depend on each other (ADR 0003).
- **Through `Ingest`**: rejected. Its Retention window drops the Points of the default start, and its work is not the storage call.
- **Through HTTP**: rejected here. The load test of #613 measures the whole path; this tool isolates storage.
- **Copy oracle1 data**: rejected, as in ADR 0046.
- **Delete and reuse one database path for each run**: rejected. The adapter does not await the close of its writer, so a deleted path can still be written by the previous store.
