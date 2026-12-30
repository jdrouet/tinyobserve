# The Logs page counts matching logs within the search budget

The Logs page shows how many matching logs each minimum severity would return (issue #549), the services that sent matching logs, largest first (issue #550), and a strip above the rows with one bar per Step of the range and the error part on top (issue #471). So a user sees the effect of a choice before making it, and when logs and errors rose. `POST /api/logs/counts` serves all these counts, and the MCP tool `count_logs` serves the same reply (ADR 0019).

## Decision

1. **Route and shape.** `POST /api/logs/counts` takes the log search body, parsed as the search parses it, and has the same auth, method check, body limit, concurrency permit and `search_timeout_secs`. A well-formed `limit` or `cursor` is accepted and ignored, so the page sends its search body unchanged. A malformed one is a 400. A handler timeout answers 503 `count timed out`. The response is `{"total":N,"severity":{"trace":N,"debug":N,"info":N,"warn":N,"error":N,"fatal":N},"services":{"total":N,"top":[{"name":"api","count":N}],"more":bool},"histogram":{"total":N,"errors":N,"steps":[[total,errors]|null,...]},"partial":bool}`.
2. **One read under the search budget.** The store reads once, newest first, under the log search's `DEFAULT_BUDGET` (50,000 rows or 32 MiB examined) with the search's accounting, then looks ahead one row without decoding it. `partial` is true when that row, or a row in an older day file of the range, exists. Every examined row goes to all the groupings, so one `partial` flag covers them.
3. **Counting in the domain.** The store receives the whole query, and the domain type `FilterCounter` applies the filters of each grouping with the tests of `Query::matches`. Each grouping ignores only its own filter: `total` and `severity` apply every filter except `min_severity`, `services` applies every filter except `service`, and `histogram` applies every filter. The cumulative level counts live in the domain type `SeverityCounts`, so a record without a severity counts in `total` only.
4. **The invariant.** For a fixed absolute range over unchanged data, a non-partial `severity.<level>` equals the number of records `/api/logs/search` returns for that `min_severity`, from no cursor through `next_cursor` to the end. `total` equals the same with no `min_severity`. A `top` count equals the same with that `service` and the other filters, `min_severity` included, and `services.total` the same with no `service`. `histogram.total` equals the same with every filter, and `histogram.errors` with `min_severity` raised to at least `error`. It does not promise that the first page, the UI row cap or a relative range recomputed on click shows that many rows.
5. **Log Monitors are unchanged.** They keep the exact, unbudgeted `LogStore::count` (ADR 0017).
6. **Single select.** The page keeps one minimum severity and one service, each with radio choices: the levels, and the services under the Service text field. A typed service that is not in `top` has no count. The page asks for counts after its search settles.
7. **The services.** `services.total` counts the records that pass the service grouping's filters, including records without a `service.name`. `top` holds at most `MAX_LOG_GROUPS` (100) services, the largest count first and ties by name in ascending order. It also stops before the service that would make the response pass `MAX_RESPONSE_BYTES` (4 MiB). `more` is true when more services matched than `top` holds. A record whose `service.name` is absent, empty, not a string, or with leading or trailing whitespace gets no entry, because the page cannot select it: it trims the Service field, and the exact `service` filter cannot select an absent or non-string value. A record with several `service.name` entries takes the first one that can be selected.
8. **The Steps.** `steps` are oldest first, one entry per Step, empty ones included, at most 60. `errors` counts severity number 17 or more (ERROR and FATAL). The Step is the smallest of 1 s, 5 s, 10 s, 30 s, 1 min, 5 min, 15 min, 30 min, 1 h, 3 h, 6 h, 12 h and 1 day that gives at most 60 Steps over the range. Steps start at the range start, so Last 1 hour gives 60 Steps of 1 minute and 31 days gives 31 Steps of 1 day. The last Step can be shorter. The reply carries no times, and every bar has the same width. The page works out the span of each bar from the range it sent and its own copy of this Step list. An e2e test against the server fails when the two lists differ. The oldest examined time sets where a partial read stopped: older Steps are `null`, and the Step holding that time counts what was read. `total` and `errors` are the sums over the counted Steps, so the page does not add them for the whole range.
9. **Zoom.** Selecting bars on the strip, by dragging or with the keyboard, searches their Steps as a Custom range (issue #551). The page adds the Steps' counts and works out the times itself, so the API has no part in it. It widens the range to whole seconds, because the Custom fields hold no less, and adds a history entry, so the browser's Back button undoes the zoom.

## Consequences

- A partial count covers only the newest part of the range, and every value is a minimum. The services list only those of that part, `more` reflects only those rows, and the page marks the Steps the read did not reach.
- As in the search, the last decoded row can take examined bytes past 32 MiB. It is counted.
- A count shares the reader thread (ADR 0007) with other clients' reads and with the next search, which can wait up to one budget of decoding.
- A non-partial count can need several pages of search to show.
- The read keeps one counter per distinct service it examines, at most 50,000, and sorts them once at the end.
- A service outside the 100 largest has no count. The page says the list is not complete.
- The reply grows by up to about 2.6 KB for the histogram.
- A relative range moves the Step edges between searches, because Steps start at the range start.

## Considered Options

- **Multi-select Service and Severity (checkboxes, OR)**: rejected by the product owner on 2026-12-09. It needs a change to the search API and to the URL state. A single selection with radio choices needs neither.
- **Exact counts over the whole range under the 10 s deadline ("exact or nothing")**: rejected. It costs too much on a Raspberry Pi. Counts stop at the search row budget and show `partial` instead.
- **Counts for any attribute key**: deferred to #552. Attributes are not indexed, so the cost is high, and the user needs a UI to pick the key.
- **A budget on `LogStore::count`**: rejected. It changes the Monitor path, which must stay exact.
- **SQL `GROUP BY` on severity, service or time**: rejected. The filters need the decoded rows, and `service.name` is in the encoded resource attributes, so it would serve only unfiltered requests as a second path.
- **Summing the severity, service and whole-range counts in the page**: rejected. It adds UI bytes and puts the severity test in two places.
- **Paging through `/api/logs/search`**: rejected in ADR 0017.
- **Requesting counts in parallel with the search**: rejected. The server does not order concurrent requests on the reader, so rows could wait for counts.
- **A second request or read per grouping**: rejected. Each doubles the decoding on the shared reader thread, about 1 microsecond per row on an M4 and several times that on a Raspberry Pi. A second request also waits behind the first and delays the next search.
- **The first 100 services read, newest first**: rejected. A service that logs a lot but not recently would be missing, and the list would not be largest first.
- **A row for logs without `service.name`**: rejected. The search cannot filter on an absent service, so the row could not be chosen.
- **Always counting the chosen service**: deferred. It needs an API rule. Add it if operators ask.
- **Step start times in the reply**: rejected. The page works them out (point 8).
- **Steps aligned to the wall clock**: rejected. Last 1 hour would give 61 Steps.
- **uPlot or canvas, and exact counts**: rejected or deferred by the product owner.
