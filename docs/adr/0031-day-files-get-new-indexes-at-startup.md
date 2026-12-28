# Day files get new indexes at startup

The `series` table of a metrics day file (ADR 0005) had no index on the name, so the tags of a metric read the whole table (issue #221). The names listing also held the files lock for the whole call while it scanned `series` with `NOT INDEXED` and sorted the rows in a temp B-tree (issue #235). Series rows are keyed by a hash id, so a cold scan reads pages scattered over the file. Every metrics layout (rowid, clustered, clustered with bounds) now has two indexes: `series_name ON series(name)` and the covering `series_names_list ON series(name, kind, monotonic, unit, id)`.

1. **Writer only.** Only the storage writer applies the day-file schema. Readers open day files read-only, so they cannot build an index. The writer creates both indexes on a new file, and adds them to a file it reopens that lacks them, each statement on its own, so one failure does not skip the other.
2. **Startup backfill.** The backfill is a writer job of its own, which the binary runs after the first Retention pass and before the first disk cap reading (ADR 0011). The storage writer adds whichever index is missing to every existing metrics day file, so the first disk cap reading includes the index bytes. It never creates a file for this. The writer logs `Series indexes added to metrics day files: N` when N is above 0, where N counts the files that lacked either index or both and got every missing one.
3. **An optimisation, not a duty.** A failed build is logged as `Series index <index> failed for metrics day file <day>: <err>`. A failure that concerns no single index logs `Series indexes failed for metrics day file <day>: <err>`, or `Series indexes failed: <err>` when the metrics folder cannot be listed. A failure never fails a write and never counts towards the consecutive write failures of ADR 0010. A later start tries again.
4. **Names listing.** It reads the covering index in order, so there is no temp B-tree. A file whose covering index failed to build is read through `series_name`, with a row lookup per Series and a partial sort. That is slower cold than a full scan, until a later start builds the index.
5. **Tags in the API.** The UI shows at most 50 tags, then "and N more keys". The REST API and the MCP server still return every tag.
6. **Not breaking.** Operators do nothing and there is no schema version. Older binaries ignore the indexes.

## Measurements

A scratch harness on the release build calls `metric_names(range, 1001)` over 31 day files. It uses two datasets:

- Memory-proof shape: 10,020 Series per day, built through the write path in 1440 per-minute Batches.
- Real data: 31 copies of one production day file in the rowid layout, 4,445 Series.

Cold means the files were evicted with `posix_fadvise` and `fincore` showed 0 bytes resident. Warm means the call ran right after. Each case ran 3 times in a fresh process, and the table shows the median. The lock hold equals the wall time. Machine: 8 cores, 15 GB, SATA SSD. "Before" scans the table, "after" reads the covering index.

| Dataset | Cold before | Cold after | Warm before | Warm after |
|---|---|---|---|---|
| Memory-proof shape | 1391 ms | 304 ms | 360 ms | 250 ms |
| Real data | 2610 ms | 208 ms | 210 ms | 140 ms |

The one-time backfill of the covering index over 31 cold files takes about 1.0 s for the memory-proof shape and about 5.0 s for the real data. Production cold reads were 8 to 10 times slower than this machine in the measurements of #572. The production figure after the change is not measured. At that factor the memory-proof shape projects to about 2.4 to 3 s cold and the real data to about 1.7 to 2.1 s, so the memory-proof shape may still take over 2 s on the VM.

Consequences:

- The first start after an upgrade that adds an index takes longer, once: one pass over the `series` table of each metrics day file. The listeners open after it, because startup waits for the backfill.
- Every later start opens each metrics day file once to check for the indexes.
- Each new Series also updates both indexes. Their bytes count towards the disk cap. The covering index adds about 0.3 MB to each day file.
- The tags read may use the covering index too, because the planner has no ANALYZE statistics to prefer `series_name`.

## Considered Options

- **Lazy only, adding the index when a day is written again**: rejected. Older days keep scanning until Retention deletes them.
- **A composite index on name, kind, monotonic and unit in place of `series_name`**: rejected. The aggregate query `WHERE name = ? ORDER BY id` would sort every Series of that name in a temp B-tree before the first row, outside the query limits and the cancellation check.
- **`INDEXED BY`**: rejected. The query would fail on a file without the index.
- **Build the index on read**: rejected. Readers are read-only.
- **A cap on tag keys in the API**: rejected. It would change REST and MCP replies for a display problem. The UI caps the list instead.
- **Sorting by Series on the server and changing the lock**: rejected here. It is outside #235.
