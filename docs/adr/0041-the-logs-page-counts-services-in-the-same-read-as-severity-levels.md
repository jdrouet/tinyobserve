# The Logs page counts services in the same read as severity levels

Amended by ADR 0042: the response also has a `histogram` key with the counts per Step, from the same read (points 1, 3).

Note: `top` also stops before the service that would make the response pass `MAX_RESPONSE_BYTES` (4 MiB), and `more` is then true (#558).

Issue #550. The Logs page lists the services that sent matching logs, each with its count, largest first, so a user can pick one with one click. `POST /api/logs/counts` returns them next to the severity counts of ADR 0039.

## Decision

1. **Shape.** The response gains a `services` key: `{"total":N,"severity":{...},"services":{"total":N,"top":[{"name":"api","count":N}],"more":bool},"partial":bool}`. The request is unchanged.
2. **Each grouping ignores only its own filter.** `total` and `severity` apply every filter except `min_severity`, as before. `services` applies every filter except `service`, so `min_severity` applies to it. The store receives the whole query, and the domain type `FilterCounter` applies the filters of each grouping with the tests of `Query::matches`.
3. **One read.** The store reads once, newest first, under the search's `DEFAULT_BUDGET` as in ADR 0039 point 2, and gives every examined row to both groupings. Both see the same rows, so one `partial` flag covers both.
4. **The rows.** `services.total` counts the records that pass the service grouping's filters, including records without a `service.name`. `top` holds at most `MAX_LOG_GROUPS` (100) services, the largest count first and ties by name in ascending order. A record whose `service.name` is absent, empty, not a string, or with leading or trailing whitespace gets no entry, because the page cannot select it: it trims the Service field, and the exact `service` filter cannot select an absent or non-string value. A record with several `service.name` entries takes the first one that can be selected. `more` is true when more services matched than `top` holds.
5. **The invariant.** ADR 0039 point 4 extends to services: for a fixed absolute range over unchanged data, a non-partial `top` count equals the number of records `/api/logs/search` returns with that `service` and the other filters, `min_severity` included, from no cursor through `next_cursor` to the end. `services.total` equals the same with no `service`.
6. **Single select.** The page shows the services as radio choices under the Service text field. A typed service that is not in `top` has no count.

## Consequences

- A partial read lists only the services of the newest part of the range, and `more` reflects only those rows.
- The read keeps one counter per distinct service it examines, at most 50,000, and sorts them once at the end. It decodes no more rows than the read of ADR 0039.
- A service outside the 100 largest has no count. The page says the list is not complete.
- Log Monitors are unchanged: they keep the exact `LogStore::count` (ADR 0017).

## Considered Options

- **Two budgeted reads in one request, or a second request**: rejected. Each doubles the decoding on the shared reader thread (ADR 0007), about 1 microsecond per row on an M4 and several times that on a Raspberry Pi. A second request also waits behind the first and delays the next search. One read gives both groupings the same rows and one `partial` flag.
- **The first 100 services read, newest first**: rejected. A service that logs a lot but not recently would be missing, and the list would not be largest first.
- **A row for logs without `service.name`**: rejected. The search cannot filter on an absent service, so the row could not be chosen.
- **Always counting the chosen service**: deferred. It needs an API rule. Add it if operators ask.
- **SQL `GROUP BY` on the service**: rejected for the reason in ADR 0039. `service.name` is in the encoded resource attributes, so the rows are decoded anyway.
- **Multi-select, exact counts over the whole range, counts for any attribute key**: rejected or deferred by the product owner on 2026-12-09, as recorded in ADR 0039.
