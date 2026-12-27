# Histogram bounds are stored once per day file

Amended by ADR 0060: this layout is that of the `sqlite` engine. The `parquet` engine stores points differently.

Issue #573. Every histogram point stores its `explicit_bounds` in its value blob, although a Series almost always sends the same bounds on every point. On 2026-12-10's traffic, 238.0 MB of the 567.4 MB of histogram values is the `explicit_bounds` field, and the whole day holds 7 distinct sets of bounds.

## Decision

1. **The `bounds` table.** A new metrics day file also creates `bounds(id INTEGER PRIMARY KEY, value BLOB NOT NULL UNIQUE) STRICT`. A row is a `wire::Histogram` with only `explicit_bounds` set. There is one row per distinct set of bounds in the file.
2. **The `points.bounds` column.** `points` gets the nullable column `bounds INTEGER`, after `flags` and before `value`. A histogram point with at least one bound stores its value as the OTLP `Histogram` blob without `explicit_bounds`, and `bounds` holds the row id. The column is NULL for gauges, sums, summaries, histograms without bounds, and rows written by a build without the column.
3. **Detection per file.** One `layout` check reads `pragma_table_info('points')`. A `bounds` column means this layout. Else a `seq` column means the ADR 0043 layout, with bounds inline. Else the file is a rowid file. The check reads the `points` column and not the `bounds` table, because an older file opened for writing also gets an empty `bounds` table. A file gets this layout only when it is created. No file is converted.
4. **Idempotent insert (ADR 0016).** For each histogram point with bounds, the writer runs `INSERT OR IGNORE INTO bounds(value) VALUES (?1)` unkeyed, then the points INSERT. The INSERT computes the id as `(SELECT id FROM bounds WHERE value = ?6)`, so the id is never bound, as with `seq` in ADR 0043. The bounds blob is bound, so the Batch key covers it. A retried Batch is stored once. The writer has no cache of ids, so a rolled-back transaction leaves none stale.
5. **Older layouts.** Rowid and ADR 0043 files keep their statements and parameters, so their Batch keys do not change. A retry across the upgrade into such a file is stored once.
6. **Reads.** Every point query returns the bounds blob as one more column: `b.value` through `LEFT JOIN bounds b ON b.id = p.bounds` in this layout, `NULL` in the others. The read decodes the value and merges the bounds into it, so the result is the original histogram. `Buckets::new` stays the only validation. A value with counts and no bounds, for example when the `bounds` row is missing, fails with BucketMismatch.

## Consequences

Measured by replaying 2026-12-10's traffic through the real write path, 2 runs each, this change against main at 756ed71:

- Full day, 9,757,130 points: file 807.4 MB against 1,037.6 MB (0.78x). Writer CPU 278 s against 284 s (0.98x). Write bytes per point 12,499 against 13,096 (0.95x).
- The same day without `traefik_*` metrics, which is the traffic oracle1 receives since infrastructure#57, 6,612,223 points: file 540.7 MB against 699.2 MB (0.77x). Writer CPU 173 s against 184 s (0.94x). Write bytes per point 11,988 against 12,557 (0.95x).
- Peak memory is unchanged: about 22 MB writer VmHWM for both.
- Reads, for information, 6 hour p95 of `http.server.request.duration`. Cold: 3.76 s against 4.93 s on the full day, and 3.46 s against 4.94 s without traefik. Warm: 0.55 s against 0.70 s, and 0.54 s against 0.48 s.

Other consequences:

- Downgrade: v0.10.0 behaves as in ADR 0043. It cannot write these files or read their metric values. A build with ADR 0043 but not this change writes to these files, with `bounds` NULL and the bounds inline. Its histogram queries over these days fail with BucketMismatch (HTTP 500), while the other kinds read. A query never returns silently wrong quantiles. After a re-upgrade, rows written that way read correctly.
- A sender whose bounds change on every point makes `bounds` grow one row per point, and the UNIQUE index stores each blob a second time. The worst case is about twice the bounds bytes of the old layout.
- Old files keep their bounds inline until Retention deletes them. The upgrade day's file keeps its layout until midnight UTC. No file is converted.

## Considered Options

- **Convert existing day files at upgrade**: rejected. The issue puts it out of scope.
- **Bounds on the series row**: rejected. A mid-day change of bounds still needs a per-point fallback.
- **A 64-bit hash of the bounds as the id**: rejected. It costs 8 bytes per point, and a collision gives silently wrong quantiles.
- **A writer cache of bounds ids**: rejected. A rolled-back transaction leaves stale ids, and the measurement shows no need for the CPU saving.
- **Exponential histograms (#240)**: rejected here. It is a separate story.
- **The columnar format (#342) and Parquet (#574)**: rejected here. Each is a larger change, for later.
