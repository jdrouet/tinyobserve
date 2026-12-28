# The load stack keeps logs and traces for 8 days

Amended by ADR 0067: `load/config.toml` is now one file per engine, `load/config.sqlite.toml` and `load/config.parquet.toml`, with the same Retention.

Issue #685. ADR 0055 places the snapshot so that Retention (7 days) keeps its oldest day until the next UTC midnight, and ADR 0056 refuses an ingest or mixed build in the last hours of the UTC day. With 7 days, a full-store run cannot start at any time of day.

## Decision

1. **8 days in the load stack.** `load/config.toml` sets `logs_retention_days` and `traces_retention_days` to 8 in `[telemetry]`. Metrics keep the default, and the production defaults do not change. `scripts/load-stack.sh check` fails when the file and `RETENTION_DAYS` in the script differ, or when the file sets a metrics Retention.
2. **Placement.** `S0` is `BUILT - 7 days` floored to a whole minute, so the first metrics Point, 1 s after `S0`, stays on `S0`'s UTC day. It replaces decision 3 of ADR 0055. The 6 days end at or before `BUILT - 1 day`, so at or before `START` for a fresh build and for any reuse within `REUSE`. A snapshot whose `START` differs is stale and rebuilt.
3. **No refusal.** Retention can delete the partition of `S0`'s day at the UTC midnight that ends day `S0 + 8 days`, later than `BUILT + 1 day`. A run that starts within `REUSE` of the build and takes `RUN` ends before that when `REUSE + RUN` fits in one day. This replaces decisions 2 and 4 of ADR 0056 as far as the limit and the refusal go: the length is at most 54000 s for all three scenarios, and no run is refused because of the time of day. The run-length definitions of ADR 0056 stay.

## Consequences

- Full-store ingest, mixed and query runs start at any time of day.
- A snapshot never overlaps the scenario's day. The query scenario's four week-long variants still read the snapshot.
- A run longer than the one a snapshot was built for no longer forces a rebuild, up to 54000 s.
- A load stack with 8 days of Retention does not model a deployment with the default Retention. This ADR makes no claim that measurements equal those of runs with 7 days.
- The `RETENTION_DAYS` constant and `load/config.toml` can drift apart; `check` catches it.

## Considered Options

- **Keep 7 days and refuse the late window, or only shorten the window**: rejected by the maintainer, because a run must start at any time of day.
- **Change the production Retention default**: out of scope. Only the load stack differs.
