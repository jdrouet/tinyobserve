# Parquet metrics prototype

Throwaway. Answers one question: is a closed metrics day file smaller and faster to query as
Parquet, read with the `parquet` crate and no query engine? Not part of the workspace or the gate.

```
cargo run --release -- convert <day.sqlite> <day.parquet>
cargo run --release -- query <day.sqlite> <day.parquet> <metric name> [step secs]
```

`query` aggregates one metric over the whole day per step from both files, fails if the results
differ, and prints time and peak RSS for each.

## Layout

One row per point, sorted by metric name, then series, then time. Row groups of 131,072 rows,
zstd 3, page statistics. `series`, `time`, `start_time` and `int_value` use delta encoding,
`real_value` byte-stream-split. Histograms are split into count, sum, min, max and list columns for
bucket counts and bounds. Summaries keep the adapter's blob. A dictionary-encoded `name` column lets
a query skip row groups by name: series ids are hashes, so their statistics prune nothing.

## Results, 2026-12-09 from oracle1 (19,298,130 points)

| | SQLite | Parquet |
|---|---|---|
| File | 2,020.6 MB | 71.4 MB (3.9 bytes per point) |
| Convert | | 38 s, peak RSS 36 MiB |

24-hour query, 60 s steps, results equal on both sides. Measured on a workstation with the whole
SQLite file in page cache, so the SQLite times are a best case.

| Metric | Series | Points | SQLite | Parquet | Row groups read |
|---|---|---|---|---|---|
| http.server.request.duration | 614 | 1,338,020 | 2.598 s | 0.394 s | 11/148 |
| system.network.io | 254 | 995,328 | 1.440 s | 0.061 s | 9/148 |
| system.cpu.utilization | 48 | 272,800 | 0.407 s | 0.021 s | 3/148 |
| traefik_service_requests_total | 167 | 446,856 | 0.639 s | 0.034 s | 5/148 |
| tinyobserve.storage.size | 3 | 4,320 | 0.010 s | 0.013 s | 1/148 |

Peak RSS stayed at 15 MiB or less on both sides.
