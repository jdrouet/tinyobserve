# Parquet metrics prototype

Throwaway. Answers one question: is a closed metrics day file smaller and faster to query as
Parquet, read with the `parquet` crate's column readers and writers, with no query engine and no
arrow? Not part of the workspace or the gate.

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

## Dependencies

`parquet` 60.2 with `default-features = false` and only `zstd`: 32 crates including itself, among
them chrono, half, num-bigint, twox-hash and zstd-sys. The release binary, with rusqlite and prost,
is 5.9 MB. The same prototype on arrow's reader and writer was 14.4 MB.

## Results, 2026-12-09 from oracle1 (19,298,130 points)

| | SQLite | Parquet |
|---|---|---|
| File | 2,020.6 MB | 71.5 MB (3.9 bytes per point) |
| Convert | | 38 s, peak RSS 77 MiB |

24-hour query, 60 s steps, results equal on both sides. Measured on a workstation with the whole
SQLite file in page cache, so the SQLite times are a best case.

| Metric | Series | Points | SQLite | Parquet | Row groups read | Parquet peak RSS |
|---|---|---|---|---|---|---|
| http.server.request.duration | 614 | 1,338,020 | 2.441 s | 0.313 s | 11/148 | 56 MiB |
| system.network.io | 254 | 995,328 | 1.444 s | 0.082 s | 9/148 | 17 MiB |
| system.cpu.utilization | 48 | 272,800 | 0.403 s | 0.029 s | 3/148 | 17 MiB |
| traefik_service_requests_total | 167 | 446,856 | 0.957 s | 0.071 s | 5/148 | 17 MiB |
| tinyobserve.storage.size | 3 | 4,320 | 0.009 s | 0.017 s | 1/148 | 30 MiB |

SQLite peaked at 6 MiB. The prototype buffers a whole row group when writing and reads whole column
chunks, so its memory grows with the row group size; reading and writing in batches would bound it.
