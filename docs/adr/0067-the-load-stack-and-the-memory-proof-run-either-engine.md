# The load stack and the memory proof run either storage engine

The Compose load stack (ADR 0054, ADR 0055) and the memory proof only ran the SQLite engine, because they looked for `.sqlite` files. A memory or speed regression of the Parquet engine (ADR 0060, ADR 0062, ADR 0064) could only be seen on oracle2.

## Decision

1. **One setting.** `ENGINE` is `sqlite`, the default, or `parquet`, and applies to all three signals. Any other value exits 2.
2. **A snapshot is a set of days, not of files.** The Parquet engine merges and renames its files while tinyobserve runs, so the marker and the check after a run compare `signal/date`. A snapshot is reused only for the same engine.
3. **A Parquet snapshot is compacted when it is built.** tinyobserve compacts past days on its first tick, which would otherwise fall inside the measured run.
4. **The Parquet proof counts through the query API.** The SQLite proof keeps reading the day files, because that also finds duplicates.

## Consequences

- A snapshot day that lost some of its Parquet files, but not all, is not detected.
- Snapshots built before this change are rebuilt once.
- An index of the suite records its engine, and `compare` warns when the two differ. An index without the field counts as SQLite.
- The API counts of the Parquet proof cannot tell a duplicate from a distinct record.

## Considered options

- **Read the Parquet files with an external tool**: rejected. The newest records are in WAL files that only tinyobserve reads.
- **Count through the API for both engines**: rejected. It would drop the duplicate check of the SQLite proof.
