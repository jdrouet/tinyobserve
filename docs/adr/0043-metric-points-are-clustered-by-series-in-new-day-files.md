# Metric points are clustered by Series in new day files

Amended by ADR 0044: in day files created from this version, points also have a nullable bounds column, and histogram bounds are kept once per file in a bounds table.
Amended by ADR 0060: this layout is that of the `sqlite` engine. The `parquet` engine stores points differently.

Issue #572. A metric day file stores points in arrival order, so one Series is spread over every page written in the range. On a small VM most of a day file is not in the page cache, and a cold read of a Series touches one scattered page per point. A 6 hour query over `http.server.request.duration` timed out.

## Decision

1. **The `points` table.** A new metrics day file creates `points` as `WITHOUT ROWID, STRICT` with `PRIMARY KEY(series, time, seq)`. The columns are `series`, `time`, `seq`, `start_time`, `flags` and `value`. The index `points_series_time` is no longer created. The page size stays at the default 4 KiB.
2. **`seq`.** The INSERT computes `seq` as `coalesce(max(seq)+1, 0)` over the same Series and time. The first stored point of a Series and time gets 0. `seq` is never a bound parameter, so a retried Batch has the same Batch key and is stored once (ADR 0016).
3. **Detection per file.** A day file is clustered when its `points` table has a `seq` column, read with `pragma_table_info`. Each read connection and each write transaction checks this. A file gets the new layout only when it is created. If the upgrade day's file already exists, it keeps the rowid layout until midnight UTC. No file is converted.
4. **Reads by layout.** A clustered file runs the same queries as a rowid file, with `seq` in the order where the rowid file has `rowid`.
5. **Tie rules, unchanged.** In the range, the first stored point wins: `ORDER BY time, seq`. At a tie before the range, the last stored point is the reference: `ORDER BY time DESC, seq DESC`.
6. **Metric scan order.** `scan_metrics` reads a clustered file in the order `p.time, p.series, p.seq`. A rowid file keeps its order.

## Consequences

- Downgrade: metrics day files created by this version cannot be written or read by earlier versions. After a downgrade, every metric write to such a file fails. If 6 writes in a row fail (of any signal; a successful write resets the count), the storage writer stops and tinyobserve exits, and it fails the same way on restart. Metric queries over those days fail. To downgrade, stop tinyobserve and move the metrics day files in the new layout, with their `-wal` and `-shm` files, out of the metrics data directory. Their metrics are then unavailable. Day files created before the upgrade work in both versions.
- Ingest, memory-proof A/B at the same rate, branch against base: `memory.peak` 0.88x and CPU 1.01x, inside the 20% budget. A replay of 2026-12-10's traffic gave writer CPU 1.25x and write bytes per point 1.24x. A spike on traffic since infrastructure#57 at 4 KiB gave write CPU 1.10x and write bytes 1.11x.
- File size: 1,038 MB against 1,275 MB on 2026-12-10's full traffic (0.81x). On the same day thinned to the traffic oracle1 receives since infrastructure#57, 346 MB against 502 MB (0.69x).
- Cold reads, 6 hour p95 of `http.server.request.duration` by `service.name`:
  - SQL only on a clustered file built in bulk: 1.02 s.
  - SQL only on a clustered file written in arrival order by the real write path: 4.23 s. The real `aggregate_metrics` on that file takes 4.34 s, against 5.91 s on a rowid file.
  - The bulk-built file is faster because arrival-order inserts spread a Series over many pages. Warm reads are equal.
  - On oracle1 copies built in bulk, SQL only: rowid 70.4 s and 79.1 s cold, clustered 6.7 s and 8.8 s cold. An estimate of 28 to 37 s for oracle1 was computed from these on traffic before infrastructure#57.
  - On the spike's traffic since infrastructure#57, through the real path: rowid 1.41 s, clustered at 4 KiB 1.05 s.
  - Live on oracle1 with the rowid layout and traffic since infrastructure#57: 3.4 s on the first run, then about 0.5 s. The first run was probably not fully cold.
  - The product manager confirms the 10 s criterion on oracle1 after the v0.11.0 deploy.
- Old files stay slow until Retention deletes them. If the upgrade day's file already exists, it stays a rowid file until midnight UTC.
- When an earlier version opens a clustered file for writing, it adds the index `points_series_time` to it. After a re-upgrade that file keeps the extra index. Reads use the same queries, and each write also updates that index.
- `search_timeout_secs` is unchanged.

## Considered Options

- **Raise `search_timeout_secs`**: rejected. The product owner kept it at 10 s. The criterion is to answer under it.
- **A covering index on (series, time) with every point column**: rejected. It stores every point twice, and the rowid table stays.
- **Rewrite only closed day files**: rejected. Re-clustering a day file after midnight writes each day twice and needs a background job. The issue puts converting files out of scope.
- **Convert existing files at upgrade**: rejected. The issue puts it out of scope, and it means rewriting a 1.3 GB file at startup on a small VM.
- **Parquet (#574) or an in-house columnar format (#342)**: rejected. Each is a much larger change. This story is the cheaper step within SQLite, and its measurements are the baseline #342 asks for.
- **Raise MemoryMax (#161)**: rejected. A 1 GB VM has about 570 MB of page cache for a day file of 1.3 GB that keeps growing, so most reads stay cold.
- **A primary key (series, time) that drops later duplicates**: rejected. It changes baseline values and drops stored points.
- **16 KiB or 64 KiB pages**: rejected. Cold reads are faster (0.52 s and 0.35 s), but write CPU is 1.53x and 2.36x and write bytes are 3.30x and 9.25x, over the 20% ingest budget.
- **Buffer points per Series before insert, or re-cluster sealed hours**: rejected. It adds memory or write I/O, and is close to the rejected rewrite of closed files.
- **Hourly files instead of daily**: rejected. It is a larger change to ADR 0005 and Retention.
