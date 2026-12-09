# The Logs page counts steps in the same read

Issue #471. The Logs page shows a strip above the rows: one bar per Step of the range, with the error part on top, so a user sees when matching logs and errors rose. `POST /api/logs/counts` returns the counts next to those of ADR 0039 and ADR 0041.

## Decision

1. **Shape.** The response gains a `histogram` key before `partial`: `"histogram":{"total":N,"errors":N,"steps":[[total,errors]|null,...]}`. Steps are oldest first, one entry per Step, empty ones included, at most 60. The request is unchanged.
2. **Every filter applies.** Unlike `severity` and `services`, the steps ignore no filter, `min_severity` and `service` included. `errors` counts severity number 17 or more (ERROR and FATAL).
3. **Steps in the domain.** The Step is the smallest of 1 s, 5 s, 10 s, 30 s, 1 min, 5 min, 15 min, 30 min, 1 h, 3 h, 6 h, 12 h and 1 day that gives at most 60 Steps over the range. Steps start at the range start, so Last 1 hour gives 60 Steps of 1 minute and 31 days gives 31 Steps of 1 day. The last Step can be shorter. The reply carries no times: every bar has the same width.
4. **One read.** The store reads once under the search's `DEFAULT_BUDGET` (ADR 0041 point 3) and gives every examined row to the counter. The oldest examined time sets where a partial read stopped: older Steps are `null`, and the Step holding that time counts what was read.
5. **Sums from the server.** `total` and `errors` are the sums over the counted Steps, as ADR 0039 does for its counts, so the page does not add them.
6. **The invariant.** For a fixed absolute range over unchanged data, a non-partial `total` equals the number of records `/api/logs/search` returns with every filter from no cursor to the end, and `errors` equals the same with `min_severity` raised to at least `error`.

## Consequences

- The reply grows by up to about 2.6 KB.
- A relative range moves the Step edges between searches, because Steps start at the range start.
- A partial strip covers only the newest part of the range. The page marks the Steps the read did not reach.
- Log Monitors are unchanged: they keep the exact `LogStore::count` (ADR 0017).

## Considered Options

- **A second request or read**: rejected for the reason in ADR 0041.
- **SQL `GROUP BY` on time**: rejected. The filters need the decoded rows, as in ADR 0039.
- **Sums in the page**: rejected for the reason in ADR 0039.
- **Step start times in the reply**: rejected. The page needs none.
- **Steps aligned to the wall clock**: rejected. Last 1 hour would give 61 Steps.
- **uPlot or canvas, exact counts and dragging to narrow the range**: rejected or deferred by the product owner (#551).
