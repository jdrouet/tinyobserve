# Self-metrics are written straight to the metrics store

tinyobserve records counts about its own ingest, plus its disk use and stored size, and writes them as metrics under the service `tinyobserve`. The counts are kept in memory by `Ingest` and flushed every 60 s by a `SelfMetrics` use case through the `MetricStore` port (ADR 0003). The flush does not go through OTLP or `Ingest`, so a broken ingest path still reports, and tinyobserve's own points are never set aside, refused or counted. There is no feedback loop.

1. **Counted in `Ingest`.** `Ingest` (crates/telemetry) owns atomic counters, read as `IngestCounts`. A refused Batch is counted per domain `Error` variant: `disk_full`, `storage_unavailable` and `write_failed`. A set-aside record is counted per reason: `unsupported_point_kind` (exponential histogram points), `invalid_bucket_bounds` (histogram points whose bounds are NaN, infinite or not strictly ascending, see below), `invalid_span_id` and `out_of_window` (a log record, point or span whose timestamp is older than the Retention of its Signal, more than 1 hour after receipt, or above `i64::MAX`). Log records can be set aside too. Set-aside records are counted when the Batch is accepted and never when it is refused. The OTLP adapter logs one warning line per Signal per minute for out-of-window records. Through the OTLP server, every Batch is refused before its body is read while the disk gate is full and counted as `disk_full`, including empty, all-set-aside and malformed ones, so their set-aside records are not counted. Direct `Ingest` calls keep their empty-input semantics. Each refused attempt counts, so a Batch that the collector retries counts each time.
2. **Most adapter refusals are not counted.** The OTLP adapter refuses before the domain sees the Batch: 401, 404, 405, 413, 415, 400 on decode, 408, and 503 for too many requests in flight. None of these is counted. The early 503 for a full disk gate is the exception: the adapter makes it through `Ingest::refuse_if_full`, so it is counted as `disk_full`.
3. **Two counters.** `tinyobserve.ingest.set_aside` (unit `{record}`) and `tinyobserve.ingest.refused` (unit `{batch}`). Both are monotonic, cumulative Int Sums whose start time is the process start. Each flush writes one point per known reason, zeros included, with a single label `reason`. There is no `signal` label on these. The resource attribute is `service.name = tinyobserve`.
4. **Flushed every 60 s, first flush one interval after start.** Nothing is written at startup.
5. **Skipped while the disk gate is full.** ADR 0011 says nothing is written when the gate is full. The cumulative values catch up on the first flush after space is freed.
6. **Disk use and stored size are gauges in the same flush.**
   - `tinyobserve.disk.used` (unit `%`, 0 to 100, no labels) is the last percent that `DiskCap` measured. It is the same fraction the cap compares with `disk_cap_percent`, and it can be up to 10 s old. There is no point before the first measurement or after a failed one.
   - `tinyobserve.storage.size` (unit `By`, label `signal` with `logs`, `metrics` or `traces`) is the size of the owned day files, including the `-wal`, `-shm` and `-journal` sidecars and future-dated days. It is read on the storage reader thread at each flush: one readdir per signal directory and one stat per owned file, about 50 stats per minute at default retention. A failed read omits only these 3 points.
   - Gauges have start time 0. Both are skipped while the gate is full, as in item 5. Gauges are not backfilled, while the cumulative counters catch up.

## Invalid histogram bounds

The OTLP proto says explicit bounds must be strictly increasing. A point with NaN, infinite, equal or descending bounds used to be stored, and quantile queries skipped it silently (issue #417).

1. **One rule.** `Buckets::bounds_ascend` in the telemetry domain crate is true when every bound is finite and each is greater than the one before. Ingest and the quantile skip both use it.
2. **Ingest.** The OTLP adapter sets such a point aside. The reply is a 200 with a partial success, and the other points of the Batch are stored. The message part reads "are histograms with bounds that are NaN, infinite or not strictly ascending". No log line is written.
3. **Length stays separate.** `Buckets::new` still checks only the length, so stored rows decode and quantiles skip them. A length mismatch stays a 400 for the whole Batch, and it wins over invalid bounds.

Consequences:

- A crash or a kill loses up to 1 minute of counts. Counts reset on restart, and the start time of the Sums moves with them.
- The flush shares the writer queue with ingest. A successful flush resets the consecutive write failure counter of ADR 0010, as a successful ingest write does.
- Each flush writes up to 11 points (7 sums, 1 disk and 3 sizes), so up to about 15,840 points per day (11 points x 1440 flushes). They are kept for `metrics_retention_days` like other metrics.
- Senders see the set-aside points through the partial success of the reply. Operators see them through the self-metric.
- A Batch with a bad-bounds histogram point, first sent to a binary older than the `invalid_bucket_bounds` rule and retried after the upgrade, gets a different content key (ADR 0016) for its day files. Its other rows can be stored twice. This holds for a multi-day Batch that committed some days before the upgrade, and for a single-day Batch whose 200 was lost before the upgrade. We accept it, with no migration. Bad-bounds points stored before the upgrade stay, and quantiles skip them.
- There is no disk point while the disk is above the cap, so a chart shows a gap exactly when the cap acts.
- The size read waits behind searches on the storage reader. Its queue is bounded, and a full queue omits the size points for that flush.
- `alerting.sqlite` is not part of the stored size.
- Refusals made by the OTLP adapter are invisible in these metrics, except the disk full refusal, which is counted.
- A server clock that is badly wrong sets aside good records. It is visible in `out_of_window`.
- A retry that crosses the +1 hour boundary or the retention cutoff can see a different accepted subset. The content key of ADR 0016 may then differ, and some rows can be stored twice. The case is narrow and is documented, not fixed.

## Considered Options

- **OTLP loopback**: rejected. It fails when the ingest path fails, and its own points could be refused and counted, which can loop.
- **Delta temporality**: rejected. A skipped flush would lose the counts of that interval.
- **A write per event**: rejected. The write cost is too high on a 1/8 OCPU VM.
- **A separate file**: rejected. The metrics would not be queryable or retained like other metrics.
- **Writing through a full gate**: rejected. It breaks ADR 0011.
- **A separate statvfs call**: rejected. ADR 0011 already measures the disk every 10 s.
- **Cached per-day sizes**: rejected. The cache can drift from the files, and the gain is not measurable.
- **SQLite `page_count`**: rejected. It opens connections and misses the WAL.
- **Size deltas pushed by ingest**: rejected. They drift from the real files.
- **Refusing the whole Batch with a 400 for a bad timestamp**: rejected. One bad record, often from a broken clock, then loses every good record of the Batch, and the collector drops it.
- **Refusing the whole Batch with a 400 for invalid bounds**: rejected. The other points are lost. The OpenTelemetry Collector, Prometheus and the Datadog mapping do not refuse the request, and Prometheus drops single bad points with a warning.
- **Storing invalid bounds and skipping them at read only**: rejected. The sender never learns that its data is dropped.
- **Rejecting invalid bounds in `Buckets::new`**: rejected. Stored rows would fail queries with a 500 instead of being skipped.
- **Clamping a bad timestamp to the receipt time**: rejected. It stores a wrong time as if it were right, and hides the clock fault.
