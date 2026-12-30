# The storage engine of each Signal is a config key, and a command converts the stored SQLite days

The Parquet engine of ADR 0060, 0062 and 0064 has to be tried and measured on real traffic, and left again, without losing the data already stored. It has to run on real traffic before it can become the default, and that needs a normal release, not a build made for one host.

## Decision

1. **A build feature and config keys.** The cargo feature `parquet`, a default one, adds the engine to the binary, so the release binaries, packages and images have it. `storage.logs`, `storage.metrics` and `storage.traces` are each `"sqlite"`, the default, or `"parquet"`, independent of one another. Any other value, or `"parquet"` in a build without the feature, is refused at startup and by `--check`. A reload does not change the engine.
2. **One store in the binary.** It sends each Signal to its selected engine, and disk usage to SQLite. For metrics that covers metric points, self-metrics, Monitor queries and MCP.
3. **Each engine reads only its own days.** The service converts nothing. A startup line counts the days of the engine that is not selected. It leaves out SQLite days converted to Parquet, which the store of the Signal has open. The other way round it counts every Parquet day: one can hold rows that SQLite lacks, and no Parquet store is open then.
4. **A command converts the stored SQLite days while the service is stopped.** `tinyobserve convert --config <path>` copies every SQLite day of each Signal whose key is `"parquet"` into the Parquet engine, and takes the lock of the data directory (ADR 0011). The binary connects the SQLite reader to the Parquet writer (ADR 0003). The day file records the conversion (ADR 0060), so a second run adds nothing. A SQLite day whose number of rows, oldest or newest row time, or Batch keys differ from that record is refused: it gained rows, or it was deleted and written again. A day that the engine already holds, such as the day of the switch, gets both parts. The command keeps the SQLite files and prints how to delete them.
5. **Retention, the disk cap and the stored size cover both engines.** A day of a Signal is the union of the days of both, and deleting it deletes it from both (ADR 0011). When one engine cannot list its days, the pass fails and the next one tries again. When Parquet files cannot be measured, the failure is logged and the stored size leaves them out.
6. **Without the feature, only SQLite.** `--no-default-features` is that build. It neither reads nor deletes Parquet files, and it refuses `convert`. The Gate runs the default tests, which cover the engine, and the run without default features, which covers its absence.

## Consequences

- Switching engines hides the history of the other one until switching back, except for SQLite days converted to Parquet. Dashboards and Monitors see only the selected engine.
- While both copies of a converted day exist, both count for the disk cap, which deletes the day from both.
- Rows that SQLite adds to a day after its conversion stay hidden in Parquet. A Batch that SQLite stored and a sender retries after the switch can be stored twice.
- Log records with no time write no Batch key when their Batch has no timed record in that day (ADR 0016). So a logs day written again with other such records is taken for the converted one if the number of rows, the oldest and newest time and the Batch keys are the same.
- A version with the Parquet engine but without `convert` that merges a converted day drops the record, and a later `convert` then stores the day twice.
- A build without the feature leaves Parquet files on the disk. The disk cap counts their space in the disk usage but can only free the space of other days, so an operator removes them by hand.
- A version without one of the keys refuses a config that has it.
- With the feature, the static x86_64 binary is 11.9 MB against 8.3 MB, or 5.2 MB against 3.8 MB compressed, for everyone. With every key at `"sqlite"`, idle memory in use is about 0.7 MB higher, mostly file pages of the binary.
- With every key at `"sqlite"`, tinyobserve opens no Parquet store. It lists and deletes the days that an earlier use of the engine left.
- Going back to SQLite takes a config change and a restart, not another binary.

## Considered Options

- **Convert nothing**: rejected. An operator who switches engine would lose sight of the data already stored.
- **Convert past days while the service runs**: rejected. It must detect the days that change between two runs.
- **Convert in the background inside tinyobserve**: rejected. It takes memory and CPU on a small server while it ingests.
- **Delete each SQLite file after its check**: rejected. There would be no way back to SQLite.
- **Skip the days that both engines hold**: rejected. It leaves a gap on the day of the switch.
- **A `--convert` flag**: rejected. `--check` only reads, and this is a long job that writes.
- **Query both engines and merge the answers**: rejected. The aggregation of the domain would have to merge partial results of two stores.
- **Refuse to start while the other engine holds days**: rejected. Switching would mean deleting history.
- **A custom build for the trial**: rejected. Each update would have to be built and deployed apart, and the trial would not test what is released.
- **Two variants of each release artifact**: rejected. It doubles the release matrix for an engine that is still being evaluated.
