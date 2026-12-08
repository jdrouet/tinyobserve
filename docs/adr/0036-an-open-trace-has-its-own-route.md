# An open trace has its own route

Issue #464. The Traces page showed an open trace through the URL hash, as `/traces#trace=<id>&span=<id>`. The new Traces page on the SvelteKit app gives an open trace its own route, so Back, Forward, middle-click and "open in new tab" work on it as on any link.

## Decision

1. **Route.** An open trace is at `/traces/<trace id>`. The ID is 32 hex characters, upper case is accepted and read as lower case, and the URL is not rewritten. Any other non-empty segment the server serves (see point 2) shows the malformed-ID panel and sends no request. The results stay at `/traces`.
2. **Served paths.** The server serves the app for `/traces/<one segment>`. `/traces/`, `/traces/<a>/<b>` and a segment that does not percent-decode to UTF-8 (such as `/traces/%FF`) are not served: the server answers 404. Every other rule of ADR 0033 point 4 holds.
3. **Query string.** The route carries the results filters and an optional `span=<16 hex>`. Selecting a span writes `span=` with a shallow replace through the URL guard, so it adds no history entry. The span is never in a hash.
4. **Old links.** A Traces URL with a hash that holds `trace` is replaced, with no history entry, by `/traces/<id>` and the query of that URL. A `trace` value that is not 32 hex becomes `/traces/invalid`. An empty value drops the hash. A hash added to an open page reloads it at the target with `location.replace`, because SvelteKit ignores Back from an entry it never stamped. The redirect is a URL rewrite and runs before sign-in.
5. **Request ownership.** The URL guard compares pathnames, which serves the static routes. The trace request belongs to its trace ID: its reply is dropped once the URL, or the navigation under way, names another trace, and it is aborted when the trace changes or the page is left. Back and Forward between span entries of one trace keep it.

## Consequences

- A Logs "Open trace" link and a result link are plain links: middle-click and "open in new tab" work.
- A hash added to an open page loses the in-memory state of the page, because it reloads the document.
- The route and the redirect are new surface for the e2e suite: `traces-page.spec.js` covers them.

## Considered Options

- **Keeping the hash**: rejected. The shared URL guard ignores links that carry a hash, and a hash would collide with the old-link redirect.
- **A `goto` replace for a hash added to an open page**: rejected. SvelteKit ignores Back from the replaced entry, so Back would change the address bar and leave the old trace on screen.
