# The log detail panel loads after the first load

Issue #553. The Logs page shows severity counts (ADR 0039), which took the first load to 153,197 B against the limit at the time, 153,600 B (ADR 0033). The detail panel of a log is used only after a click on a row, so it does not belong in the first load. These build and page changes shrink the first load by 3,508 B with no visible change.

## Decision

1. **A lazy chunk.** The Logs page imports `LogDetail.svelte` with a dynamic `import()` and starts it once the first rows render. A click on a row before the chunk arrives marks the row open at once, and the panel shows when the chunk lands. The focus moves to the panel title only if that row is still open by then. Escape or a second click while the chunk loads leaves the panel closed.
2. **A failed fetch.** The row closes and takes the focus back, and the page forgets the failed load. The next click retries.
3. **One chunk.** `LogDetail.svelte`, `Pairs.svelte` and the new `detail.js` form one rolldown group, `detail`, with priority 0, below `shared`. `Pairs.svelte` is not in the `shared` group (ADR 0038). `detail.js` holds the helpers that only the detail panels use (`logGroups`, `traceHref`, `entries`, `utc`, `pretty`), moved out of `logs.js` with their bodies unchanged. `realId`, which only `traceHref` uses, is no longer exported. The Dashboards page and the trace view import this chunk statically.
4. **First-load CSS.** SvelteKit's server manifest lists the CSS of a dynamically imported module among the stylesheets of the node, for server rendering. The browser fetches it only with that import. `first-load.js` therefore counts the CSS of the first-load JS chunks and the CSS of the shell, not `node.stylesheets`. It fails the build when a first-load JS file has no client chunk, when it finds no first-load CSS, or when a node stylesheet belongs to no chunk. The OWNED check has a `Log detail` group, so a return of the panel code or its CSS to the first load fails the build.
5. **Tests.** Four e2e tests in `logs-page.spec.js`, each red on the base: a click before the chunk arrives opens the panel when it does; Escape during loading keeps it closed (it covers the close during loading, not the focus guard); the first view fetches no lazy CSS, which proves the detail panel's CSS stays out of the first load; a failed chunk closes the row and the next click retries.

## Consequences

- First load is 149,689 B (3,508 B less) and the total JS and CSS is 302,880 B (1,052 B more) against 301,828 B. The limit for this story is 302,928 B.
- A click before the prefetch ends waits for the chunk. A failed chunk closes the row.
- Dashboards and Traces download about 1.2 KB of detail code they do not run. Its CSS is scoped, so nothing changes on screen.
- The CSS of any later lazy module is outside the first load, as the counter now reads it.
- The `shared` chunk keeps the same modules as before.

## Considered Options

Bytes are first load and total against 153,197 B and 301,828 B.

- **The detail panel as built**: first load -3,508 B, total +1,052 B. Taken.
- **Lazy `LogDetail` and the `detail.js` split, with `LogDetail` and `Pairs` in separate chunks and the CSS counted as before**: first load -2,335 B, total +1,172 B (measured). The CSS of both stays on the first-load list, so only the counter fix in point 4 and the single chunk in point 3 give the final figures. Rejected.
- **The same without moving the helpers to `detail.js`**: first load -1,296 B, total +1,201 B (measured, with the CSS counted as before). Rejected.
- **Moving `ready` from `url.js` to the Dashboards page**: about -200 B first load. Not taken: the total was above the 302,850 B threshold set for it.
- **Lazy-only tokens out of `app.css`**: about -757 B. Rejected by the product owner: it changes the design-system rule that `app.css` holds the tokens.
- **Old trace link handling moved to the traces pages**: about -560 B. Rejected by the product owner: an old `/traces#trace=` link would redirect only after sign-in, which a user sees.
- **`css: "injected"`**: blocked by the CSP, which allows no inline style.
- **Raising the budget**: rejected by the product owner for this story.
- **Lazy severity counts**: 0 to 300 B, since most of the code is page state and template.
- **Trimming Svelte members from the `shared` group**: about 500 B. Rejected: it breaks the rule in ADR 0038 that `svelte` goes in whole.
