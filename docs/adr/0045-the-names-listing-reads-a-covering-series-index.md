# The names listing reads a covering Series index

Issue #235. `metric_names` holds the files lock for the whole call. Its query scanned `series` with `NOT INDEXED`, then sorted the rows in a temp B-tree. Series rows are keyed by a hash id, so a cold scan reads pages scattered over the file, and the lock stays held while it does.

## Measurements

A scratch harness on the release build calls `metric_names(range, 1001)` over 31 day files. It uses two datasets:

- Memory-proof shape: 10,020 Series per day, built through the write path in 1440 per-minute Batches.
- Real data: 31 copies of one production day file in the rowid layout, 4,445 Series.

Cold means the files were evicted with `posix_fadvise` and `fincore` showed 0 bytes resident. Warm means the call ran right after. Each case ran 3 times in a fresh process, and the table shows the median. The lock hold equals the wall time. Machine: 8 cores, 15 GB, SATA SSD.

| Dataset | Cold before | Cold after | Warm before | Warm after |
|---|---|---|---|---|
| Memory-proof shape | 1391 ms | 304 ms | 360 ms | 250 ms |
| Real data | 2610 ms | 208 ms | 210 ms | 140 ms |

The one-time backfill over 31 cold files takes about 1.0 s for the memory-proof shape and about 5.0 s for the real data. Production cold reads were 8 to 10 times slower than this machine in the measurements of #572. The production figure after the change is not measured. At that factor the memory-proof shape projects to about 2.4 to 3 s cold and the real data to about 1.7 to 2.1 s, so the memory-proof shape may still take over 2 s on the VM.

## Decision

1. **A second index.** Every metrics layout (rowid, clustered, clustered with bounds) gets `series_names_list ON series(name, kind, monotonic, unit, id)` next to `series_name`.
2. **Writer.** The writer creates both indexes on a new file, each statement on its own, so one failure does not skip the other.
3. **Backfill.** The startup backfill of ADR 0031 adds whichever index is missing to older files, with the same log lines.
4. **Names listing.** The query drops `NOT INDEXED`. It reads the covering index in order, so there is no temp B-tree.

## Consequences

- Each day file grows by about 0.3 MB, and each new Series adds one more index entry.
- The first start after the upgrade takes longer, once, by the backfill time above.
- The tags read may use the new index too, because the planner has no ANALYZE statistics to prefer `series_name`.
- A file whose new index failed to build is read through `series_name`, with a row lookup per Series and a partial sort. That is slower cold than the old full scan, until a later start builds the index.
- Not breaking: operators do nothing, and older binaries ignore the index.

## Considered Options

- **Replace `series_name`**: rejected. The aggregate read `WHERE name = ? ORDER BY id` would need a temp B-tree.
- **`INDEXED BY`**: rejected. The query would fail on a file without the index.
- **Sorting by Series on the server and changing the lock**: rejected here. It is outside #235.
