# Histogram points with invalid bounds are set aside

Amends ADR 0014 and ADR 0022. The OTLP proto says explicit bounds must be strictly increasing. A point with NaN, infinite, equal or descending bounds used to be stored, and quantile queries skipped it silently (issue #417).

1. **One rule.** `Buckets::bounds_ascend` in the telemetry domain crate is true when every bound is finite and each is greater than the one before. Ingest and the quantile skip both use it.
2. **Ingest.** The OTLP adapter sets such a point aside. The reply is a 200 with a partial success, the other points of the Batch are stored, and the point is counted as `invalid_bucket_bounds` in `tinyobserve.ingest.set_aside`. The message part reads "are histograms with bounds that are NaN, infinite or not strictly ascending". No log line is written.
3. **Length stays separate.** `Buckets::new` still checks only the length, so stored rows decode and quantiles skip them. A length mismatch stays a 400 for the whole Batch, and it wins over invalid bounds.
4. **Self-metrics.** There are 7 counters, 1 disk gauge and 3 size gauges. Each flush writes up to 11 points, about 15,840 per day (11 points x 1440 flushes).
5. **Not breaking.** Senders that sent valid bounds see no change.

Consequences:

- A Batch with a bad-bounds histogram point, first sent to an older binary and retried after the upgrade, gets a different content key (ADR 0016) for its day files. Its other rows can be stored twice. This holds for a multi-day Batch that committed some days before the upgrade, and for a single-day Batch whose 200 was lost before the upgrade. We accept it, with no migration.
- Bad-bounds points stored before the upgrade stay, and quantiles skip them.
- Senders see the count through the partial success. Operators see it through the self-metric.

## Considered Options

- **Refuse the Batch with 400**: rejected. The other points are lost. The OpenTelemetry Collector, Prometheus and the Datadog mapping do not refuse the request, and Prometheus drops single bad points with a warning.
- **Store and skip at read only**: rejected. The sender never learns that its data is dropped.
- **Reject in `Buckets::new`**: rejected. Stored rows would fail queries with a 500 instead of being skipped.
