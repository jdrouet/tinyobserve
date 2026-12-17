# An MCP tool counts logs

Issue #621. An agent that investigates logs had to estimate the share of each severity and service from search samples (#611). `POST /api/logs/counts` already gives these counts, but no MCP tool served them.

## Decision

1. **A ninth tool, `count_logs`.** It wraps `POST /api/logs/counts` under ADR 0019 point 6. Its input is the counts body, and its result is one text item holding the REST body byte for byte. A non-200 answer becomes a result with `isError` true and the REST error JSON as text. The tool calls the handler of the route, so there is no second counting path.
2. **The schema lists the search filters without `limit` and `cursor`.** The route ignores both, so the schema does not offer them. The server still accepts a well-formed `limit` or `cursor`, as the route does.
3. **The reply is bounded as ADR 0019 point 7 says.** `encode_counts` caps the reply at `MAX_RESPONSE_BYTES`, so the HTTP reply is at most twice that cap plus the envelope.

This reverses the option "An MCP count tool" of ADR 0039, point 6.

## Consequences

- `count_logs` has the semantics of the route: `partial` is true when the read stopped, and every value is then a minimum for the newest part of the range.

## Considered Options

- **Counts per attribute key**: deferred to #552, as in ADR 0039.
- **Letting agents estimate from `search_logs` samples**: rejected. A sample gives no exact share and costs a page of lines per estimate.
