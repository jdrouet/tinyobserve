# One merge at a time, and smaller buffers for logs and traces

Amends ADR 0060, ADR 0062 and ADR 0064: the buffer size depends on the signal, and the merges of the stores take turns.

With all three signals in Parquet, tinyobserve peaked at 101 MiB in the ingest load on oracle2, against 27 MiB with SQLite. Most of it is the write buffers: each store fills up to 16 MiB as it counts them, and they take about 1.3 times that. Each merge adds 11 to 18 MiB, and the merges of different stores overlap.

1. **Buffers.** Logs and traces are flushed at 4 MiB. Metrics stay at 16 MiB, because their buffer also holds every Series of its points, about 3 MiB in the synthetic day. At 4 MiB, a segment held only 3 Batches, and 3.6 times as much was written to the disk.
2. **One merge at a time.** One lock for the process is held while a merged file is written. Appends, flushes and reads do not take it.

Consequences:

- Logs and traces are flushed and merged more often, so their day files are rewritten more often.
- A store that waits for its turn to merge collects more than 4 segments, and a read opens each of them.
- A deletion waits for the merge of its own store, and so also for the one that this merge waits for.

## Considered Options

- **One buffer budget shared by the stores**: rejected. It needs a store to flush another one, and metrics, which fill the fastest, would still set the peak.
- **Smaller row groups**: not done. They saved about 3 MiB more over a full day, and their effect on queries was not measured.
