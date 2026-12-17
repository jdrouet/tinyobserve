# The Logs page counts severity levels within the search budget

Amended by ADR 0041: the response also counts services; `min_severity` is no longer ignored, since the service counts apply it (points 1, 3, 7).

Amended by ADR 0042: the response also has a `histogram` key with the counts per Step (points 1, 7).

Amended by ADR 0051: the MCP tool `count_logs` serves these counts (point 6 and the option "An MCP count tool").

Issue #549. The Logs page shows how many matching logs each minimum severity would return, so a user sees the effect of a choice before making it. `POST /api/logs/counts` serves these counts.

## Decision

1. **Route and shape.** `POST /api/logs/counts` takes the log search body, parsed as the search parses it, and has the same auth, method check, body limit, concurrency permit and `search_timeout_secs`. A well-formed `min_severity`, `limit` or `cursor` is accepted and ignored, so the page sends its search body unchanged. A malformed one is a 400. The response is `{"total":N,"severity":{"trace":N,"debug":N,"info":N,"warn":N,"error":N,"fatal":N},"partial":bool}`. A handler timeout answers 503 `count timed out`.
2. **One pass under the search budget.** The store reads newest first under the log search's `DEFAULT_BUDGET` (50,000 rows or 32 MiB examined) with the search's accounting, then looks ahead one row without decoding it. `partial` is true when that row, or a row in an older day file of the range, exists.
3. **Counting in the domain.** `total` and the cumulative level counts live in the domain type `SeverityCounts`. It uses the severity test of `Query::matches`, so a record without a severity counts in `total` only. The use case ignores `min_severity`.
4. **The invariant.** For a fixed absolute range over unchanged data, a non-partial `severity.<level>` equals the number of records `/api/logs/search` returns for that `min_severity`, from no cursor through `next_cursor` to the end. `total` equals the same with no `min_severity`. It does not promise that the first page, the UI row cap or a relative range recomputed on click shows that many rows.
5. **Log Monitors are unchanged.** They keep the exact, unbudgeted `LogStore::count` (ADR 0017).
6. **Single select.** The page keeps one minimum severity, with the levels as radio choices. It asks for counts after its search settles. There is no MCP tool.
7. **Later groupings.** Grouping by service (#550) or by time bucket (#471) would be added as sibling keys of the response. Nothing is built for them.

## Consequences

- A partial count covers only the newest part of the range, and every value is a minimum.
- As in the search, the last decoded row can take examined bytes past 32 MiB. It is counted.
- A count shares the reader thread (ADR 0007) with other clients' reads and with the next search, which can wait up to one budget of decoding.
- A non-partial count can need several pages of search to show.

## Considered Options

- **Multi-select Service and Severity (checkboxes, OR)**: rejected by the product owner on 2026-12-09. It needs a change to the search API and to the URL state. A single selection with the rows as radio choices needs neither.
- **Exact counts over the whole range under the 10 s deadline ("exact or nothing")**: rejected. It costs too much on a Raspberry Pi. Counts stop at the search row budget and show `partial` instead.
- **Counts for any attribute key**: deferred to #552. Attributes are not indexed, so the cost is high, and the user needs a UI to pick the key.
- **A budget on `LogStore::count`**: rejected. It changes the Monitor path, which must stay exact.
- **SQL `GROUP BY severity_number`**: rejected. Service, attributes and text need decoding, so it would serve only unfiltered requests as a second path.
- **Summing per-level counts in the page**: rejected. It adds UI bytes and puts the severity test in two places.
- **Paging through `/api/logs/search`**: rejected in ADR 0017.
- **Requesting counts in parallel with the search**: rejected. The server does not order concurrent requests on the reader, so rows could wait for counts.
- **An MCP count tool**: rejected. Agents have `search_logs`, and a tool needs a schema and `mcp.spec.js` coverage for little value.
