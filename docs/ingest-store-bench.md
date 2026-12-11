# Ingest throughput: SQLite against Parquet (experiment)

Measured 2026-12-11 on oracle2 (E2.1.Micro: 2 vCPU, 1/8 OCPU baseline, 951 MB RAM), cap 4 in flight,
default k6 request sizes, no queries, 3 minutes per run, first 30 s skipped. k6 ran on a workstation
through an SSH tunnel. Raw runs: `scripts/stress-stores.sh`, store picked by `STRESS_STORE`.

Stores, set by `TINYOBSERVE_EXPERIMENT_STORE`:

- `sqlite`: today's store, `synchronous=FULL`, one transaction per request.
- `sqlite-normal`: the same with `synchronous=NORMAL`.
- `parquet-wal`: points and log records are appended to a write-ahead log, fdatasync'ed, then 200.
  A writer thread encodes them into zstd column chunks and closes a Parquet file every 60 s or
  1,048,576 rows, then truncates the log.
- `parquet-memory`: the same without the log; a crash loses up to 60 s.

## Results

40 requests per second per signal, 3 rounds each in rotated order (mean, the rounds were within 3%):

| Store | Points/s | Log records/s | Refused metrics | p50 / p95 metrics | CPU used | Steal | Memory peak |
|---|---|---|---|---|---|---|---|
| sqlite | 2,261 | 5,390 | 62% | 108 / 310 ms | 0.23 | 0.87 | 104–124 MiB |
| sqlite-normal | 2,328 | 5,064 | 61% | 57 / 359 ms | 0.20 | 0.80 | 149–200 MiB |
| parquet-wal | 5,420 | 10,899 | 10% | 13 / 77 ms | 0.14 | 0.57 | 136–171 MiB |
| parquet-memory | 5,777 | 11,573 | 4% | 11 / 69 ms | 0.10 | 0.42 | 40–41 MiB |

80 requests per second per signal, one run each:

| Store | Points/s | Log records/s | Refused metrics | p50 / p95 metrics | CPU used | Steal |
|---|---|---|---|---|---|---|
| parquet-wal | 4,997 | 12,444 | 58% | 45 / 104 ms | 0.30 | 1.23 |
| parquet-memory | 8,427 | 18,095 | 30% | 19 / 83 ms | 0.24 | 1.01 |

At 160 requests per second k6 dropped 13,000 to 15,000 iterations and the tunnel carried at most
4.8 MB/s, so those runs measure the harness and are left out. The Parquet figures at 80 are lower
bounds.

## Reading

- Parquet with the same durability as today (`parquet-wal`) takes 2.4 times the points and 2 times
  the log records of SQLite, at about a quarter of the CPU per row.
- `synchronous=NORMAL` does not raise SQLite's throughput: fsync is not its limit, CPU is. The
  host steals most of the CPU in every run, so the store that spends less CPU per row wins.
- `parquet-wal` is limited by the in-flight cap times its per-request fsync (p50 45 ms at 80 req/s),
  not by CPU. Committing several queued requests with one fsync would close most of the gap to
  `parquet-memory`.
- Memory peaks include page cache: the write-ahead log and SQLite's WAL file count, so
  `parquet-memory`'s 40 MiB is the process itself.

## Not measured

- Reads. Queries still go to SQLite, which holds no Parquet data. The Parquet files are unsorted,
  so a query path would need a compaction that sorts them like the converted day files.
- Retried Batches are stored twice (no ADR 0016 dedup), and the write-ahead log is not replayed at
  startup.
- Traces and self-metrics stay on SQLite in every variant.
