# The metrics engine is a config key, and each engine reads only its own days

Amended by ADR 0062: logs have their own key, `storage.logs`, and decisions 2 to 5 apply to them as to metric points.
Amended by ADR 0063: `parquet` is a default feature, so the release builds have the engine.
Amended by ADR 0064: traces have their own key, `storage.traces`, and decisions 2 to 5 apply to them as to metric points.

The Parquet engine of ADR 0060 has to be tried and measured on real traffic, and left again, without converting data.

## Decision

1. **A build feature and a config key.** The cargo feature `parquet`, not a default one, adds the engine to the binary. `storage.metrics` is `"sqlite"`, the default, or `"parquet"`. Any other value, or `"parquet"` in a build without the feature, is refused at startup and by `--check`. A reload does not change the engine.
2. **One store in the binary.** It sends logs, traces and disk usage to SQLite, and metric points, self-metrics, Monitor queries and MCP to the selected engine.
3. **Each engine reads only its own days.** Nothing is converted. A startup line counts the days of the engine that is not selected.
4. **Retention, the disk cap and the stored size cover both engines.** A metrics day is the union of the days of both, and deleting it deletes it from both. When one engine cannot list its days, the pass fails and the next one tries again: the rules of ADR 0059 are wrong on a part of the days. When Parquet files cannot be measured, the failure is logged and the stored size leaves them out.
5. **Without the feature, only SQLite.** Such a build neither reads nor deletes Parquet files.

## Consequences

- Switching engines hides the history of the other one until switching back. Dashboards and Monitors see only the selected engine.
- A build without the feature leaves Parquet files on the disk. The disk cap counts their space in the disk usage but can only free the space of other days, so an operator removes them by hand.
- A version without the `storage.metrics` key refuses a config that has it.

## Considered Options

- **Convert the SQLite days when switching**: rejected. It is a migration to write, test and undo, for an engine that is still being evaluated.
- **Query both engines and merge the answers**: rejected. The aggregation of the domain would have to merge partial results of two stores.
- **Refuse to start while the other engine holds days**: rejected. Switching would mean deleting history.
