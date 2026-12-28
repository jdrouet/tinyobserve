# The storage engine of each Signal is a config key, and each engine reads only its own days

The Parquet engine of ADR 0060, 0062 and 0064 has to be tried and measured on real traffic, and left again, without converting data. It has to run on real traffic before it can become the default, and that needs a normal release, not a build made for one host.

## Decision

1. **A build feature and config keys.** The cargo feature `parquet`, a default one, adds the engine to the binary, so the release binaries, packages and images have it. `storage.logs`, `storage.metrics` and `storage.traces` are each `"sqlite"`, the default, or `"parquet"`, independent of one another. Any other value, or `"parquet"` in a build without the feature, is refused at startup and by `--check`. A reload does not change the engine.
2. **One store in the binary.** It sends each Signal to its selected engine, and disk usage to SQLite. For metrics that covers metric points, self-metrics, Monitor queries and MCP.
3. **Each engine reads only its own days.** Nothing is converted. A startup line counts the days of the engine that is not selected.
4. **Retention, the disk cap and the stored size cover both engines.** A day of a Signal is the union of the days of both, and deleting it deletes it from both (ADR 0011). When one engine cannot list its days, the pass fails and the next one tries again. When Parquet files cannot be measured, the failure is logged and the stored size leaves them out.
5. **Without the feature, only SQLite.** `--no-default-features` is that build. It neither reads nor deletes Parquet files. The Gate runs the default tests, which cover the engine, and the run without default features, which covers its absence.

## Consequences

- Switching engines hides the history of the other one until switching back. Dashboards and Monitors see only the selected engine.
- A build without the feature leaves Parquet files on the disk. The disk cap counts their space in the disk usage but can only free the space of other days, so an operator removes them by hand.
- A version without one of the keys refuses a config that has it.
- With the feature, the static x86_64 binary is 11.9 MB against 8.3 MB, or 5.2 MB against 3.8 MB compressed, for everyone. With every key at `"sqlite"`, idle memory in use is about 0.7 MB higher, mostly file pages of the binary.
- With every key at `"sqlite"`, tinyobserve opens no Parquet store. It lists and deletes the days that an earlier use of the engine left.
- Going back to SQLite takes a config change and a restart, not another binary.

## Considered Options

- **Convert the SQLite days when switching**: rejected. It is a migration to write, test and undo, for an engine that is still being evaluated.
- **Query both engines and merge the answers**: rejected. The aggregation of the domain would have to merge partial results of two stores.
- **Refuse to start while the other engine holds days**: rejected. Switching would mean deleting history.
- **A custom build for the trial**: rejected. Each update would have to be built and deployed apart, and the trial would not test what is released.
- **Two variants of each release artifact**: rejected. It doubles the release matrix for an engine that is still being evaluated.
