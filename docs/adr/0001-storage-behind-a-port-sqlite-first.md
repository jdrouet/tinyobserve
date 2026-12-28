# Storage behind a port, SQLite first, Parquet for the long term

Storage sits behind a port (hexagonal architecture) that speaks in append-only terms: append a batch, scan a time range with filters, list the stored days, and drop one day of one Signal. The telemetry domain chooses the days to drop (ADR 0011). The port never exposes SQL. The first adapter is SQLite through `rusqlite` (bundled), with one database file per signal per day, so retention deletes files instead of rows. The long-term adapter stores records in Parquet files, with a write-ahead log and compaction (ADR 0060, 0062, 0064). It is tighter on disk than SQLite. It is written in Rust, except for the bundled C library of its zstd compression. SQLite stays the default engine until Parquet has proved itself on real traffic (ADR 0061).

## Considered Options

- **sqlx**: rejected. Its SQLite driver adds a worker thread and channel hop per connection, and its proc macros make builds slower. It brings no runtime gain because SQLite is synchronous.
- **libsql**: rejected. It is a C fork of SQLite, not a Rust rewrite, so it gives no footprint gain.
- **Turso's Rust rewrite (formerly Limbo)**: rejected for now. It is beta, and reliability comes before purity.
- **Our own append-only segment format**: rejected. The Parquet adapter gives what it was planned for, append-only files, compaction and less disk, in a format that other tools can read.
- **Parquet + DataFusion**: rejected. Query memory spikes do not fit in a 1 GB host. The Parquet adapter reads the files itself, without a query engine.
