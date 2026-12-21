# A full-store ingest or mixed run starts only when the snapshot ends before its day

Amended by ADR 0057: the snapshot always ends at least a day before the build, so no run is refused because of the UTC placement window and the length is at most 54000 s for every scenario.

Issue #672. ADR 0055 runs the query scenario on a cached week snapshot. The ingest and mixed scenarios also need a full store to be measured against, but they post the Batches of the scenario's own day, so logs already stored on that day would be deduplicated (ADR 0016) and hide what is measured.

## Decision

1. **All three scenarios.** `FULL_STORE=1 scripts/load-stack.sh ingest|query|mixed OUT` runs on a copy of the snapshot of ADR 0055. The volume, marker, placement, reuse rule and backstop are shared. A `SIZE` other than `small` or `day` still exits 2.
2. **The run length.** It replaces `DURATION_SECONDS` in decisions 3, 6 and 8 of ADR 0055. It is `MAX_STEPS * STEP_SECONDS` for ingest (defaults 10 and 30, so 300 s) and `DURATION_SECONDS` for query and mixed (defaults 60 and 300). Each value is 1 to 9 digits, and an ingest value is at least 1. For ingest and mixed, `REUSE + RUN` must be less than one day, so the length is at most 53999 s, and query keeps 54000. A longer one exits 2.
3. **The scenario's day.** For ingest and mixed, setup refuses any log from `START` to the last nanosecond of `START` + 1 day. Logs on earlier days are accepted. Query still skips the check.
4. **The snapshot ends before the day.** For ingest and mixed the snapshot's 6 days must end at or before `START`, that is `S0 + 6 days <= START`. A cached snapshot that fails this is treated as stale and rebuilt when the placement planned for this run passes it. When the planned placement fails too, the run exits 1 and names the UTC midnight after which to rerun. Nothing is built or copied, and the cached snapshot is kept. Query keeps the overlap of ADR 0055.

## Consequences

- `S0 + 6 days <= START` gives `S0 <= now - 7 days`, so Retention deletes the oldest partition by the first UTC midnight after the run starts. No full-store ingest or mixed run crosses a UTC midnight.
- A failing placement is always clamped to a midnight, so `S0 + 7 days` is that midnight, and the refusal names it.
- With the defaults `REUSE + RUN` is 32700 s, so from 14:55:00 UTC until midnight no ingest or mixed snapshot can be placed. A run in that window exits 1 unless a reusable snapshot already ends by the run's `START`.
- The rule is conservative on nominal days for both sizes. A `small` day holds 15 minutes of data but is placed like 24 h.
- A snapshot built for a long query run can fail the rule for a later ingest or mixed run and be rebuilt. That rebuild removes a snapshot a query run could have reused.
- The setup check covers logs only. A run interrupted before its first log Batch, which predates this decision, is not detected.
- Logs on earlier days pass the setup check, so `scripts/load.sh` can run ingest or mixed on a store that holds older days.

## Considered Options

- **Accept the overlap of ADR 0055 for ingest and mixed**: rejected. Duplicates answer 200, so logs on the scenario's day would hide what the run measures.
- **Move `START` earlier than now - 1 day**: rejected. The dataset must start between now - 7 days and now - 23 hours, and moving `START` also changes Retention for the scenario's own day.
- **Place the snapshot without the `REUSE` margin**: rejected. A build would be wasted whenever the snapshot could not be reused.
