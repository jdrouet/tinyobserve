# Traces page

Note: ADR 0033 replaced the hand-written assets with a SvelteKit app. The file names below (`index.html`, `app.css`, `app.js` and the per-page scripts), the vendored `uplot.js` with VENDORED.md, the 60 KiB budget and `assets_stay_within_budget` describe the old UI. The budget is now 300 KiB for all JS and CSS and 150 KiB for the first load (`bundle_stays_within_budget`). References to `README.md` for tokens, components, severity and accessibility rules now mean `design-system.md`, which wins where its tokens conflict with this spec (see its table "Tokens from the old system").

Note: design-system.md round 3 (#461) replaced the shell: a 200 px slate sidebar on desktop, a top bar with a tab row on phones, a 44 px toolbar panel holding the page `<h1>` and its controls, and page content in white panels on a light ground. Where this spec describes the header, nav, Sign out or page layout, `sign-in-and-shell.md` and `design-system.md` win. `--content-max` is removed: data pages use the full width of the work area.

Note: #464 (2026-12-07) rebuilds this page in the SvelteKit UI at parity. The section "#464: the Traces page in the SvelteKit UI" is the current spec. It replaces the "Layout" sketches, the header and nav, the results row markup, the trace view layout, the selected-row look, the bar colour, the waterfall tokens and the focus order; its "Routes and history" replaces the hash routing of today's page everywhere below; the API, flow, filter URL rules, waterfall rules, span details content, fields, checks, states and copy still hold.

Design spec for story #18, "See a trace as a waterfall in the web page". It uses the tokens, components and rules in `README.md` and reuses the sign-in, header, nav, filter form, status line, notice, error panel, severity badge and detail groups of `logs-page.md` and `metrics-page.md`. Anything not said here works as on the logs page.

## Job

When a request in my homelab was slow or failed, I want to find its trace and see which span took the time or raised the error, so I can tell which service and which call to look at.

## #464: the Traces page in the SvelteKit UI

Parity with today's page (#18) in the look of `design-system.md`. No new behaviour. Everything after this section still holds unless this section changes it. Today's page has no duration chart, so this page has none.

### What carries over unchanged

"What the API gives us", "Flow", the filter rules of "Navigation, URL and the shared time range" (query string for filters, the shared range), "Waterfall rules" (tree, time axis, durations, 500-span collapse, lazy branch rows, selection), the content of "Span details panel", "Incomplete and truncated traces", "Fields" and "Client-side checks", all state and error copy, "Accessibility" (tree semantics, roving tabindex, keys, accessible names, focus moves), and stale-response handling (a replaced search or trace request is ignored, as `traces.spec.js` checks). Session ended: as Logs (#462), sign-in re-runs what the page was doing with the values the user had: the search, or opening the trace of the route.

Changes from the sections below: the shell, toolbar and panels of `design-system.md`; every `48rem` and `56rem` breakpoint becomes `60rem`; the filters move into the toolbar and an options panel; the span details panel is a fixed-width sticky column; selection, bar colour and token names follow `design-system.md` ("Tokens from older specs").

### Where the controls go

One `<form class="traces" novalidate>` wraps the toolbar and the options panel, so Enter in any field submits it.

| Control | Desktop (60rem and up) | Phone |
|---|---|---|
| Time range, From, To | Toolbar, Range fields (`design-system.md`), right-aligned after the `<h1>` | Toolbar, under the title |
| Search (primary) | Toolbar, last | Toolbar, after Time range |
| Service (text + `<datalist id="trace-services">`), hint | Options panel, first, `.field`, `12rem` wide | Options panel, full width |
| Operation (text + `<datalist id="trace-operations">`), hint | Options panel, second, `flex: 1 1 14rem` | Options panel, full width |
| Min. duration (ms) (text, `inputmode="decimal"`), hint, field error | Options panel, third, `10rem` wide | Options panel, full width |
| Only traces with errors (checkbox) | Options panel, fourth | Options panel, full width |
| More filters (`<details>`) holding Attributes (`<textarea rows="3">`), hint, field error | Options panel, its own row; the textarea is at most `--measure` wide | Options panel, closed by default |

- Traces has no query field, so the toolbar holds only the `<h1>`, Range fields and Search. The filters go in an options panel, as on Metrics, so their hints stay visible: they say "exact", which the operator needs to know.
- Options panel: `<div class="panel options">`, the Metrics options panel. Desktop: a wrapping flex row, `align-items: flex-start`, gap `--space-3`; More filters takes `flex-basis: 100%`. Phone: a column, gap `--space-3`, every control full width. No disclosure of its own: today's phone page shows these fields open.
- Fields are `.field` blocks (label above). Service and Operation inputs are `--font-mono` `--text-sm`: they hold exact data values, as the Metric field does. Hints are `.hint` and stay visible.
- Checkbox field: `<label class="check"><input type="checkbox" name="errors"> Only traces with errors</label>`, `display: flex; align-items: center; gap: var(--space-2)`, `min-height: var(--control-h)`, `--text-md`. The native checkbox takes `accent-color` from `:root`. On desktop the label row is offset by one field-label line (`margin-block-start: calc(var(--text-sm) * var(--leading) + var(--space-1))`), so it lines up with the inputs. On phones there is no offset.
- More filters opens by itself on load when the URL has `attr` or `qattr`, and when a failed check on Attributes moves focus there. Its summary reads "More filters" or "More filters (N active)", one per attribute line. It uses the shared summary rule of `metrics-page.md` (#463: `min-height: var(--control-h)`, `--weight-medium`, native marker, `cursor: pointer`). This spec sets no `display` value for `summary`.

### Routes and history

Decided by the PO on #464 (decision 2 of the plan): an open trace is its own route. This replaces the hash routing of today's page everywhere in this spec. Old `#trace=` links keep working through a redirect.

| Route | View | Query string |
|---|---|---|
| `/traces` | Results | The search filters: `range`, `from`, `to`, `service`, `operation`, `min_ms`, `attr`, `qattr`, `errors` (as "Navigation, URL and the shared time range") |
| `/traces/<trace id>` | Trace | The same filters, unchanged, plus an optional `span=<16 hex>` |

- Trace ID in the path: 32 hex characters, upper case accepted and shown in lower case; the URL is not rewritten. Any other non-empty segment the server serves shows the malformed-ID panel with no request; a segment that does not percent-decode to UTF-8 gets the server's 404 instead. `/traces/<id>/<more>` and a segment that does not percent-decode to UTF-8 are not served: the server answers 404. The server serves the app for `/traces/<one segment>`; `/traces/` stays rejected.
- Span carrier: `?span=<16 hex>`, not a hash. The query keeps the URL to one format, the shared URL guard (#474) ignores links that carry a hash, and a hash would collide with the old-link redirect.
- The filters ride along on the trace route so "Back to results" can rebuild the results URL, and the nav links keep the range, as today. The trace route renders no Range fields and no filters; it only passes the query on.
- Opening a result: each row is a link to `/traces/<id>?<the results query>`, a push navigation. Middle-click and "open in new tab" work.
- Selecting a span (click, tap, arrow keys) writes `span=` with a shallow replace through the #474 guard: no navigation, no history entry, no focus or scroll reset. The URL gets `span=` only when the operator selects a span, not for the default selection on load.
- A link in "Links (N)" goes to `/traces/<linked id>?<filters>&span=<span id>`, a push. For the current trace it only selects the span: no request.
- Back and Forward between two entries of the same trace (only `span` differs) select that span with no request.
- The results route and the trace route are two route ids. The #474 guard's request check, which compares pathnames, serves only static-route pages (Logs, Metrics, Traces results). The trace request belongs to its trace id: its reply is dropped once the URL, or a navigation under way, names another trace, so Back and Forward between span entries of the same trace keep it.

Old links. Whenever a Traces URL (results or trace route) holds a hash whose parameters include `trace`, the page replaces the entry (no push, so Back does not land on the redirect) with `/traces/<trace value, lower case>?<current query without span>[&span=<hash span>]`. It is a URL rewrite with no request, so it also runs before sign-in. A hash added to the URL of an open page reloads the page at the target with `location.replace`: a document load, with the session check of any load.

- `trace=` with a value that is not 32 hex: redirected to `/traces/invalid`; the trace route shows the malformed-ID panel.
- `trace=` empty: the hash is dropped with a replace and the results view shows; an empty value names no trace. Today's page showed the malformed panel for it; no link produces one.
- A hash without `trace` (for example `#span=…`) is ignored.

The results list survives a trip to a trace. Returning to `/traces` by Back, Forward or "Back to results" with the query string the list was loaded for shows that list, loaded pages and footer state included, with no request. A reload, a new search, or arriving by a nav link loads afresh.

"Back to results" (secondary button in the trace toolbar):

- When the history entry before this one is the results view (the trace was opened from a result link, or reached by Forward from the results), it calls `history.back()`. A span replace keeps that; a push to another trace (a link in "Links"), a reload, or a hash added to the URL of an open trace (it reloads the page) loses it.
- Otherwise it navigates (push) to `/traces?<current query without span>` and the search runs.

Focus and scroll after each navigation. SvelteKit resets focus and scroll on every navigation; the page then moves focus as follows. Selecting a span is not a navigation, so nothing is reset.

| Navigation | Focus | Document scroll |
|---|---|---|
| Results to a trace (result link), a trace to another trace (Links link, Back, Forward), direct load or reload of `/traces/<id>` | While loading: SvelteKit's default. After the reply: the trace `<h2>`, or the selected row when `span=` names a span of the trace; on an error, the error panel heading. After a sign-in, the same once the trace loads | Top; a selected row from `span=` is scrolled into view (`block: nearest`) |
| Old-link redirect | As a direct load of the target | As a direct load |
| Trace to results, list kept (Back, or "Back to results" with `history.back()`) | The result link that opened the trace when it is still in the list, otherwise the `<h1>` | SvelteKit restores the entry's position; focusing the link scrolls only if it is out of view |
| Trace to results, new search ("Back to results" fallback) | The `<h1>` | Top |
| Results to results, only the query differs (Back, Forward) | The `<h1>` (as Metrics) | SvelteKit restores |
| Span selected in place (click, tap, arrow keys) | Unchanged: the row, or the details heading on Enter, Space or a tap below 60rem | Unchanged; the selected row is scrolled into view (`block: nearest`); the span details panel's `scrollTop` resets to 0 |
| Span changed by a push or by Back or Forward within the same trace | The selected row | As SvelteKit leaves it; the selected row is scrolled into view (`block: nearest`); details `scrollTop` 0 |

Scroll owner: the document in both views at every width. The one exception is the span details panel from 60rem up, which scrolls its own content ("Layout and scroll").

Regions per route:

| Region | `/traces` | `/traces/<id>` |
|---|---|---|
| Toolbar (`.page-head`) | `<h1 tabindex="-1">Traces</h1>`, Range fields, Search | `<h1 tabindex="-1">Traces</h1>`, then "Back to results" (secondary button) |
| Options panel, results panel | shown | not rendered |
| Trace panel, waterfall panel, span details panel | not rendered | shown |

The nav marks "Traces" current (`aria-current="page"`) on both routes. Both routes publish the `range`, `from` and `to` of their query to the nav links; the trace ID and `span` never appear in a nav link.

### Layout and scroll

The page uses document scroll in both views, as Metrics does. It sets no fixed height, and `<main>` keeps the shell's `min-height` with no `overflow`.

| View, width | What scrolls | Horizontal overflow |
|---|---|---|
| Results, every width | The document only. No panel has its own scroll; the column head is not sticky | None. Desktop cells cut with an ellipsis; phone rows wrap onto two lines |
| Trace, below 60rem | The document only. The span details panel is in flow after the waterfall | None. Indent stops at `--indent-cap` 4, names cut with an ellipsis, bars are percentages of the track, IDs and values use `overflow-wrap: anywhere` |
| Trace, 60rem and up | The document scrolls the trace panel and the waterfall. The span details panel is `position: sticky; top: var(--space-3)`, `max-height: calc(100dvh - 2 * var(--space-3))`, `overflow-y: auto`: it stays in view while a long waterfall scrolls, and scrolls on its own when its content is taller than that | None |

- No element scrolls sideways at any width, at 200% zoom or with 200% text. There is no `.table-scroll` on this page.
- Selecting another span resets the details panel's `scrollTop` to 0.
- Scroll and focus on each navigation: the table in "Routes and history".

Desktop, 1280 px, results:

```
+---------+---------------------------------------------------------------------------+
|         | Traces                         Time range [Last 1 hour v] [Search]  toolbar |
| sidebar +---------------------------------------------------------------------------+
|         | Service        Operation                  Min. duration (ms)                |
|         | [timonier   ]  [GET /cart.............. ]  [500     ]  [x] Only traces with  |
|         | Exact service. Exact span name, for ...    Matches a span       errors       |
|         | > More filters                                                 options panel |
|         +---------------------------------------------------------------------------+
|         | Showing 50 traces, newest first. Times are in Europe/Paris.   status line   |
|         | TIME                    STATUS SERVICE   ROOT SPAN        DURATION   SPANS  |
|         | 2026-11-29 14:03:27.512 * ERROR timonier GET /cart          620 ms 12 spans |
|         | 2026-11-29 14:03:20.003         timonier GET /health          3 ms   1 span |
|         | 2026-11-29 14:02:58.411         (no service) (root span missing) 1.2 s 4 spans|
|         | [Load older traces]                                          results panel  |
+---------+---------------------------------------------------------------------------+
```

Desktop, 1280 px, a trace open:

```
+---------+---------------------------------------------------------------------------+
|         | Traces [Back to results]                                          toolbar  |
| sidebar +---------------------------------------------------------------------------+
|         | GET /cart                                                       h2         |
|         | * ERROR  timonier  2026-11-29 14:03:27.512  620 ms  12 spans                |
|         | Trace ID 0123456789abcdef0123456789abcdef                                   |
|         | [notice: Part of this trace is missing ...]                                 |
|         | 12 spans. Times are in Europe/Paris.                         trace panel    |
|         +------------------------------------------------+ +-----------------------+
|         |                                   [Expand all] | | GET /cart        h3   |
|         | 0 ms     155 ms    310 ms    465 ms     620 ms | | [Back to the waterfall]
|         | v GET /cart  timonier                   620 ms | | Span                  |
|         | [======================================]       | | Service   timonier    |
|         |   v * ERROR SELECT carts  postgres      410 ms | | ...                   |
|         |        [============================]          | | Span attributes       |
|         |      > cache.get  redis                  12 ms | | ...                   |
|         |            [=]                                 | | span details 320,     |
|         | waterfall panel, the rest of the width         | | sticky, own scroll    |
+---------+------------------------------------------------+ +-----------------------+
```

Phone, 320 px: the same panels in the same order, one column. Toolbar: `Traces`, then Time range and Search wrapping under it (Custom adds From and To rows). The options panel stacks. Results rows take two lines. In the trace view the span details panel follows the waterfall.

| Panel | Markup | Shown |
|---|---|---|
| Toolbar | `.page-head`, inside the form | always |
| Options | `.panel.options`, inside the form | results view |
| Results | `<section class="panel rows-panel" aria-label="Results">` | results view |
| Trace | `<section class="panel trace-head" aria-labelledby="trace-title">` | trace view |
| Waterfall | `<div class="panel waterfall">` holding the axis and `<ul role="tree" aria-labelledby="trace-title">` | trace view, after a trace loads |
| Span details | `<section class="panel span-detail" aria-labelledby="span-title">` | trace view, after a trace loads |

Trace view body: from 60rem up, a grid `minmax(0, 1fr) var(--detail-w)`, gap `--space-2`, `align-items: start` (so the sticky panel can stick). At 1280 the waterfall panel is 728 px wide; at 960, 408 px. Below 60rem, one column, gap `--space-2`.

The span details panel must stay a `<section>` named by its heading: `traces.spec.js` finds it as the region named after the span. It is not the Logs `<aside>`: a span is always selected, so the panel is never closed and never overlays the waterfall.

### Results rows

A row table (`design-system.md`), but each row is a link, because opening a result is a navigation to `/traces/<id>` (Back and Forward, middle-click and "open in new tab" work).

```html
<section class="panel rows-panel" aria-label="Results">
  <p class="status" role="status">Showing 50 traces, newest first. Times are in Europe/Paris.</p>
  <div class="rows-head" aria-hidden="true"><span class="label">Time</span><span class="label">Status</span><span class="label">Service</span><span class="label">Root span</span><span class="label">Duration</span><span class="label">Spans</span></div>
  <ol class="traces" aria-label="Traces, newest first">
    <li><a class="trace-row" href="/traces/…?range=…"><time datetime="…">2026-11-29 14:03:27.512</time><span class="sev sev-error">ERROR</span><span class="svc">timonier</span><span class="tname">GET /cart</span><span class="dur">620 ms</span><span class="spans">12 spans</span></a></li>
  </ol>
  [list footer: Load older traces / end note / error panel]
</section>
```

- `.rows-panel`: padding `0 var(--space-2)`; status line padding-block `--space-1`. No `.rows-scroll`: the document scrolls.
- `.rows-head`, desktop only (`display: none` below 60rem): the row's grid, height `--row-h`, 1 px `--color-divider` bottom border, not sticky. Visual only; the accessible name of each link stays its own text.
- `.trace-row`, desktop: `display: grid; grid-template-columns: var(--traces-columns); column-gap: var(--space-2); align-items: center`, padding `0 var(--space-2)`, min height `--row-h`, `--leading-tight`, 1 px `--color-divider` bottom border, `--color-text`, no underline. Its own font is `--font-mono` `--text-sm` (time, duration; the `ch` of `--traces-columns`); `.sev`, `.svc`, `.tname` and `.spans` use `--font-sans` `--text-md`. Every cell is one line with an ellipsis; duration and spans are right-aligned; the status cell never cuts.
- `.trace-row`, below 60rem: a two-line grid, `grid-template-columns: auto auto minmax(0, 1fr) auto`, areas `"time sev . dur" "svc name name spans"`, gap `--space-1` `--space-2`, padding `--space-1` `--space-2`. Time in the narrow format of Logs (`HH:MM:SS.mmm` today, `MM-DD HH:MM:SS.mmm` otherwise); the root span name wraps to at most 2 lines (`line-clamp: 2` and the `-webkit-` form); the service cuts with an ellipsis.
- Status cell: `.sev.sev-error` "ERROR" (dot plus word, bold) for an error trace, empty otherwise.
- Missing values: "(no service)", "(root span missing)" and " (incomplete)" in `--color-text-muted`, text cues as "Incomplete and truncated traces" says.
- Row links have no underline: the row shape, the hover fill and the list mark them as links. This is the row table's exception to the link rule, as Logs rows are buttons.
- Hover: `--color-surface`. Focus: the global ring drawn inside the row (`outline-offset: calc(-1 * var(--focus-width))`). No selected state: the open trace is shown in the other view.
- Searching again: the `<ol>` at `--opacity-stale` with `aria-busy="true"`; the column head stays.
- List footer: "Load older traces" (secondary button, left aligned; full width below 60rem), the end notes in `--color-text-muted` (`tabindex="-1"` for the focus move), or the load-older error panel in the button's place, as Logs.
- Empty: the `<ol>` and the column head are not rendered; a `.notice` with `<h2>` "No traces found" and the range sentence follows the status line.
- Search error: the list is cleared; the `.error-panel` with `<h2 tabindex="-1">` "The search did not work" and "Try again" follows the status line and takes focus.

### Trace panel

Content, in order: the `<h2 id="trace-title" tabindex="-1">`, the meta line, the Trace ID line, notices, the status line.

- Title: `--text-lg` `--weight-bold` `--color-text`, `overflow-wrap: anywhere`. "Loading trace" while loading; "Trace without a root span" for `root: null`.
- Meta line: a wrapping flex row, `align-items: center`, gap `--space-1` `--space-3`, `--text-sm`: `.sev.sev-error` "ERROR" (only when `error`), root service (or "(no service)" muted), start time in `<time>` (`--font-mono`, the Logs row format for the width), duration (`--font-mono`), span count.
- Trace ID line: "Trace ID" in `--text-sm` `--color-text-muted`, a space, the ID in `--font-mono` `--text-sm` `--color-text`, `overflow-wrap: anywhere`. Selectable text.
- Notices: `.notice` blocks with an `<h3>` heading (they sit under the trace `<h2>`), truncated first, stacked with gap `--space-2`, at most `--measure` wide.
- Status line: the trace view's only `role="status"`, `--text-sm` `--color-text-muted`.
- Error states: the title, meta and ID lines are not rendered; the `.error-panel` with `<h2 tabindex="-1">` "Can't open the trace", its sentence and, where "States" says so, "Try again" sits in the panel, then the status line. "Back to results" stays in the toolbar, so the `404` and malformed-ID panels need no button of their own.
- Panel layout: a flex column, gap `--space-2`.

### Waterfall panel

Content, in order: a row with "Expand all" (secondary button, right-aligned, only while a branch is collapsed), the time axis, the tree.

- Panel padding `--space-3` block and `0` inline, so the hover and selection fills of rows reach the panel edges; the axis and each row add inline padding `--space-2`.
- Time axis: height `--row-h`, `--font-mono` `--text-sm` `--color-text-muted`, `aria-hidden="true"`. Ticks at fixed positions set by class, not by script: 0, 25, 50, 75 and 100% from 60rem up; 0, 50 and 100% below (the 25% and 75% ticks are `display: none`). First tick left-aligned, last right-aligned, the others centred. 1 px `--color-divider` bottom border.
- Rows (`li[role="treeitem"]`): a grid of two lines, gap `--space-1`, padding `--space-1` `--space-2`, min height `--row-h`, no divider lines (the bars separate rows), `--leading-tight`.
  - Line 1, indented by `padding-inline-start: calc(min(var(--depth), var(--indent-cap)) * var(--indent))`: the chevron slot (`--row-h` wide, so 24 px, or 44 px with a coarse pointer; "▸" or "▾" in `--color-text-muted`, `aria-hidden="true"`; empty on a leaf), the depth label `L12` past the cap (`--font-mono` `--text-sm` `--color-text-muted`, `aria-hidden="true"`), "(parent missing)" in `--color-text-muted` for an orphan, `.sev.sev-error` "ERROR" for status code 2, the span name (`--font-mono` `--text-sm` `--color-text`), the service (`--text-sm` `--color-text-muted`, only where "Waterfall rows" shows it), and the duration (`--font-mono` `--text-sm`, right-aligned, `white-space: nowrap`). Name and service share the space left and cut with an ellipsis.
  - Line 2, the bar track: the full row width inside the padding, not indented, height `--bar-height`, `overflow: hidden`, transparent, with 1 px `--color-grid` lines at 25, 50 and 75% (the hard-stop gradient of `design-system.md`). The bar: height `--bar-height`, `--radius-sm`, `margin-inline-start: calc(var(--start) * 100%)`, `width: max(var(--bar-min), calc(var(--width) * 100%))`, `--color-series-1`; status code 2: `--color-sev-error`. `aria-hidden="true"`.
  - `--depth`, `--start` and `--width` are set on the row and the bar by one Svelte action with `node.style.setProperty` (the CSSOM exception in `design-system.md`, CSP and markup rules). No `style=`, no `style:`.
- Hover: `--color-surface`. Selected (`aria-selected="true"`): `--color-accent-subtle`, the Logs open-row fill. The old inset accent border is gone ("Tokens from older specs"). Selection still shows by more than colour: `aria-selected`, and the details panel heading names the span.
- Focus: the global ring drawn inside the row (`outline-offset: calc(-1 * var(--focus-width))`), around the whole row.
- Pointer: a press on the chevron slot toggles the branch; a press anywhere else on the row selects it. The slot is at least 24 by 24 px (44 with a coarse pointer).

Contrast, measured: bars in `--color-series-1` reach 6.62 on the panel, 6.02 on hover and 5.84 on the selected fill in light, and 7.24, 6.59 and 6.04 in dark. Error bars use `--color-sev-error` (the dot pairs of `design-system.md`, lowest 3.45 light and 3.58 dark, on the selected fill). Text pairs are the `--color-text` and `--color-text-muted` rows of `design-system.md` on panel, surface and selected.

### Span details panel

Content as "Span details panel". Look: the Logs detail panel (`design-system.md`, Detail panel), with these differences:

- Width `--detail-w` from 60rem up; full width in flow below. It never overlays: there is no 60rem to 80rem overlay, and no slide-in, because the panel is always present while a trace is shown.
- Head: `<h3 id="span-title" tabindex="-1">` with the span name (`--text-md` `--weight-bold`, `--font-mono`, `overflow-wrap: anywhere`), then "Back to the waterfall" (secondary button) on its own line. No Close button.
- Groups: `<h3>` per group ("Span", "Span attributes", "Resource attributes", "Events (N)", "Links (N)"), `<h4>` for the attributes of an event or link, in the detail group style (`--text-sm` `--weight-bold`, margin-block-start `--space-3`). Pairs are the Logs `<dl>` grid (keys and values `--font-mono` `--text-sm`, `overflow-wrap: anywhere`, `--color-divider` lines, "None" muted). Objects are a wrapping `<pre>`.
- Events and Links: `<ol>` with inline-start padding `--space-4`, items separated by `--space-2`. Link trace IDs are underlined links in `--color-text`, `--font-mono`.

### States

As in "States", placed in the panels above. Changes:

- Busy buttons: Search gets `aria-busy="true"` while a new search runs (label unchanged, as Logs); "Load older traces" says "Loading…" with `aria-busy="true"`. Nothing is disabled.
- Field errors: `.field-error` under From, To (toolbar, Range fields) or Min. duration (ms) and Attributes (options panel). A failed Attributes check opens More filters before focus moves there.
- Trace loading: the toolbar, then the trace panel with "Loading trace" and the status line; no waterfall and no details panel.
- Expand all: `hidden` while every branch is expanded.
- Focus and disabled: the global ring on every control, row link, tree row, summary and link; nothing is disabled.

### Keyboard and screen reader

Focus order, results view: the shell (Skip to content, nav, Sign out), Time range, (From, To), Search, Service, Operation, Min. duration (ms), Only traces with errors, More filters, (Attributes), each result link, the list footer button.

Focus order, trace view: the shell, Back to results, (Try again), (Expand all), the tree (one Tab stop), Back to the waterfall, the links in Links.

- The shell's "Skip to content" replaces "Skip to results".
- Headings: `<h1>` "Traces" in the toolbar (visible; replaces the visually hidden one); `<h2>` for the trace title, the empty notice and both error panels; `<h3>` for the trace notices, the span title and the detail groups; `<h4>` inside events and links.
- Titles: "Traces · tinyobserve"; with a trace open, "Trace GET /cart · tinyobserve" (or the first 8 hex characters).
- Focus after each navigation: the table in "Routes and history".

### Responsive

- 60rem and up: sidebar shell; toolbar one row (two with Custom); options panel one row plus More filters; one-line results rows with the column head; trace body in two columns, details sticky; `--indent-cap` 16; five axis ticks.
- Below 60rem (phones, and a 1280 px desktop at 200% zoom): toolbar wraps; options panel stacks; two-line results rows, no column head; trace body one column, details in flow after the waterfall; `--indent-cap` 4; three axis ticks.
- Coarse pointer: rows, controls and the chevron slot are 44 px through `--row-h` and `--control-h`.
- Light and dark: only `design-system.md` tokens; both themes follow `prefers-color-scheme`.

### Copy

As in "Copy", except: "Skip to results" is gone. New: the column labels "Time", "Status", "Service", "Root span", "Duration", "Spans", the results region name "Results", "More filters (N active)", and "The Traces page did not load. Reload the page, then try again." (the shared `+error.svelte`). The hints keep today's text: Service "Exact service.name of a span. Leave empty for all services.", Operation "Exact span name, for example GET /cart.", Min. duration "Matches a span at least this long, not the whole trace.", Attributes "One key=value per line, matched on one span. Put a value in quotes to match it as text. Quote a key that contains =, for example "flag=checkout.v2"=on."

### e2e

`e2e/tests/traces.spec.js` from main must pass with selector edits only, then join the `ported` list. The design keeps every name it uses: the button "Search", the headings "No traces found", "The search did not work" and "Can't open the trace", the trace title as a level 2 heading, and the span details as a region named after the span ("seeded span").

A possible edit that is not a selector edit, to name in the PR if it is needed: "a Traces search replaced by a newer one shows no stale error" fails call 1 (`calls++ === 1`). If today's page sends a search before sign-in, as today's Logs page did, the first search after sign-in is call 0 in the new shell, and the counter moves as in the #462 Logs fixtures. The implementer checks which call the fixture means.

The spec opens traces with old links (`/traces#trace=…&span=…`) and sets `location.hash` on an open trace; both go through the old-link redirect, so those lines need no edit.

`pages.spec.js` ("Traces page opens signed in without a script error") keeps passing: the `<h1>` "Traces" is level 1 and visible.

New tests (ADR 0020) cover the scroll contract, the sticky details panel, the 320 px layout, the bar geometry, the nav range rule, the route and redirect, and Back to results; see the criteria below.

### Affected surfaces

Hints for the architect: the Traces routes (`src/routes/traces/+page.svelte`, today an `EmptyPage`, and a new `src/routes/traces/[id]/`); the server's asset paths (`lookup` in `telemetry-ui` `lib.rs` serves the app for `/traces/<one segment>`); the #474 guard in `src/lib/url.js` (results view only; the trace request belongs to its trace id); the nav's current-page match (`/traces/…` marks Traces); new Traces components (results list, trace panel, waterfall tree, span details) and helpers next to `src/lib/logs.js` (reuse `rowTime`, `millis`, `utc`, `between`, `failure`, `parseAttrs`, `entries`, `realId` and the `request()` helper in `session.svelte.js`); a new shared `RangeFields` component in `src/lib/`, used by the Logs and Metrics routes too, with `.field-inline` and the toolbar hint and error rules moved from both routes into `app.css`; the shell nav range (`nav.range` cleared when a range page goes away); `app.css` for `--traces-columns`, `--bar-height`, `--bar-min`, `--indent` and `--indent-cap`; `e2e/tests/traces.spec.js`; `e2e/playwright.config.js`. The Logs "Open trace" link (`LogDetail.svelte`) moves to the new route form ("From a log to its trace"); the redirect still covers the old form.

### UI acceptance criteria

At 1280 x 800 unless stated; CSS px, 0.5 px tolerance.

1. Layout, results: toolbar at x 212, y 12, at least 44 tall, with the `<h1>` at its left and Time range and Search at its right edge; the options panel and the results panel follow, 8 apart, full work-area width.
2. Results rows at 1280: 24 tall with a fine pointer; time, status, service, root span, duration and spans on one line; each cell starts at the x of its column label. At 320 x 640: two lines per row, and a 200-character root span name takes at most 2 lines.
3. Scroll, every width and both views: no element inside `<main>` other than the span details panel has a non-`visible` overflow with `scrollHeight > clientHeight`; the document scrolls; `document.documentElement.scrollWidth <= innerWidth` at 320 x 640, at 390 x 844 and at 200% zoom on 1280, with a 30-level trace, a 200-character span name, a 200-character attribute value and the 32-character trace ID.
4. Sticky details at 1280 with a 200-span trace: after the document scrolls to the end of the waterfall, the span details panel's top is at y 12 and its bottom at or above `innerHeight - 12`; it computes `overflow-y: auto`. Below 60rem it computes `position: static` and follows the waterfall.
5. Trace body at 1280: waterfall panel 728 wide, span details panel 320 wide, 8 apart, tops aligned.
6. Bars: a span starting at half the trace duration has its bar's left edge at the middle of its track at depths 0, 4 and 16; a 0 ns span's bar is at least 2 px wide; no file under `src/` uses `style=` or `style:`, and the browser console shows no CSP violation while a trace renders.
7. Colours, light and dark: a normal bar computes `--color-series-1`, an error bar `--color-sev-error`, the selected row `--color-accent-subtle`; no state relies on colour alone (the ERROR word on error rows; `aria-selected` and the details heading for selection).
8. Indent at 320 px: a 30-level trace indents no further than level 4 and rows past it show `L<level>`; at 1280 the cap is 16.
9. Axis: five tick labels at 1280, three at 320.
10. Range fields: Logs and Metrics pass their existing layout criteria unchanged; the three pages render the same Time range markup (ids, labels, option text and order); the built CSS has one `.field-inline` rule set.
11. Nav range: after choosing Last 6 hours on Traces, the Logs and Metrics links carry `range=6h` and the Traces link is bare; after following Dashboards, every nav link is bare; on `/traces/<id>?range=6h&span=…` the Logs and Metrics links carry `range=6h` only.
12. Trace view toolbar: "Back to results" follows the `<h1>`; Time range and Search are not rendered. After opening a result, both browser Back and "Back to results" return to the same list with no search request, focus on the opening link, and one history entry fewer; Forward reopens the trace. On a reloaded `/traces/<id>?range=6h`, "Back to results" goes to `/traces?range=6h` and searches.
13. Span details: a region named after the selected span; selecting another span resets its scroll to the top.
14. `traces.spec.js` passes with only selector edits (and the fixture counter, if needed), in Chromium and Firefox.
15. Keyboard only: the focus orders above, a visible ring on every stop, the tree is one Tab stop.
16. Targets: result rows and tree rows at least 24 tall (44 with a coarse pointer); the chevron slot at least 24 by 24.
17. `cargo test -p tinyobserve-telemetry-ui` passes: no `style=`, no `style:`, no `{@html}`, 300 KiB in total and 150 KiB on first load.
18. Routes: a result link's `href` is `/traces/<id>?<results query>`; selecting a span changes `span=` with no new history entry; `/traces#trace=<ID in upper case>&span=<id>` ends at `/traces/<id lower case>?span=<id>` with `history.length` unchanged, and Back leaves the page instead of reaching the hash URL; `/traces/xyz` shows the malformed-ID panel with no request; `#trace=` empty shows the results.
19. Focus: each row of the focus table in "Routes and history" holds.

### Open questions

None blocking.

1. The waterfall sets three custom properties through the CSSOM (`design-system.md`, CSP and markup rules). Today's page and uPlot do the same, and the CSP allows it, but the design system had only said "no `style=` and no `style:`". If the PO wants no script-set style at all, bars move to per-row inline SVG with `x` and `width` attributes, and the look does not change.

## What the API gives us

- `POST /api/traces/search`: `start_unix_nano`, `end_unix_nano` (at most 31 days), optional `service` (exact `service.name`), `operation` (exact span name), `min_duration_nanos` (duration of one matching span, not of the trace), `errors_only`, `limit` (default 20, at most 100) and `cursor`. A trace matches when one span in the range meets every set condition. `errors_only` needs any span with status code 2, anywhere in the trace.
- The answer is `traces` (newest first, by newest matching span) and `next_cursor`. A page can hold fewer traces than `limit`, or none, and still have a cursor, as on logs.
- Each summary: `trace_id`, `start_unix_nano`, `duration_nanos` (strings), `span_count`, `error`, `root` (`{service, name}`, `service` can be `null`; `root` itself is `null` when no root span is stored) and `incomplete`.
- `POST /api/traces/get` with `trace_id` (32 hex characters): the same summary plus `truncated` and `spans`, earliest first. The storage read returns at most 10,000 spans or about 2 MiB of stored span data, and the JSON response is at most 4 MiB. The response can hold zero spans, with `truncated` set. When fewer spans come back than `span_count`, `truncated` is `true`; `span_count` still holds the full count. `incomplete` is also `true` when `truncated` is.
- Each span: `span_id`, `parent_span_id` (empty for a root), `trace_state`, `flags`, `name`, `kind` (OTLP integer 0 to 5), `start_time_unix_nano`, `end_time_unix_nano`, `status_code` (0 unset, 1 ok, 2 error), `status_message`, `attributes`, `events` (`time_unix_nano`, `name`, `attributes`), `links` (`trace_id`, `span_id`, `trace_state`, `attributes`, `flags`), `resource_attributes`, `scope_name`, `scope_version`.
- Errors: `401`; `400` with `{"error"}` (range, limit, `trace_id must be 32 hex characters`); `404` `trace not found`; `503` with `Retry-After: 1` and `too many requests in flight`, `storage is not available`, `storage read timed out`, `search timed out` (search) or `query timed out` (get); `500` `search failed`.
- The search takes an `attributes` object that a single span must match exactly, typed as in the logs filter. There is no endpoint that lists services or operations.

## Flow

1. The operator follows "Traces" in the header nav, opens `/traces` directly, or follows "Open trace" from a log (see "From a log to its trace").
2. Decision: the route is `/traces/<trace id>` (an old `#trace=` link is redirected there first).
   - Yes: the page opens that trace at once (step 5). The search does not run yet.
   - No (`/traces`): the page reads the filters from the query string and runs the search (step 3).
3. Results view. The operator changes the time range or filters and selects Search. The list is replaced and the URL query string updated. "Load older traces" fetches the next page.
4. The operator selects a result. It is a link to `/traces/<id>?<filters>`, so the browser adds a history entry and the page shows the trace view.
5. Trace view. The page fetches the trace and draws the header, any notices and the waterfall. The root span (or the span named by `span=`) is selected and its details show.
6. The operator moves through the spans, collapses or expands branches, and selects a span to read its attributes, events and links. The query's `span=` records the selected span.
7. "Back to results" or the browser Back button returns to the results view with the list as it was. When the trace was opened from a link, the search runs then.
8. Exits:
   - Success: traces listed; a trace drawn whole.
   - Partial: a trace that is `incomplete` or `truncated`, spans whose parent is missing, a page with no traces but a cursor, the 1,000-trace cap.
   - Empty: no trace matches.
   - Blocked: a field error, an error panel (`404`, `503` after one retry, `500`, network, a malformed trace ID in the route), or the sign-in view (`401`).

## Navigation, URL and the shared time range

- The results live at `/traces` and an open trace at `/traces/<trace id>` ("Routes and history" in the #464 section).
- The header nav gets a third link: "Logs", "Metrics", "Traces". Each page keeps the other two links' `href` set to `<path>?range=…[&from=…&to=…]`, as `metrics-page.md` describes. Only the time range is shared; the trace ID and `span` are never carried to another page.
- Search filters live in the query string, written with `history.replaceState` after each successful search: `range`, `from`, `to` (shared), `service`, `operation`, `min_ms`, repeated `attr` (one `key=value` each, or `qattr` when the line starts with a double quote, as on logs), `errors=1`. Unknown or invalid values fall back to the defaults without an error.
- The open trace, the selected span (`span=`), the old-link redirect and "Back to results" are in "Routes and history".

## Layout

### Header

```
wide:   | tinyobserve   Logs   Metrics   Traces                 [Sign out] |
narrow: | tinyobserve                [Sign out] |
        | Logs   Metrics   Traces               |
```

Same rules as `metrics-page.md`. The three links fit on the narrow nav row at 320 px. The `<h1>` "Traces" is visually hidden at the top of `<main>`, with `tabindex="-1"`.

### Results view, wide (48rem and up)

```
+---------------------------------------------------------------------------+
| tinyobserve   Logs   Metrics   Traces                        [Sign out]   |
+---------------------------------------------------------------------------+
| Time range      Service       Operation             Min. duration (ms)    |
| [Last 1 hour v] [timonier   ] [GET /cart         ]  [500      ]          |
| [x] Only traces with errors                                     [Search]  |
|                                                                           |
| Showing 50 traces, newest first. Times are in Europe/Paris.  status line  |
|                                                                           |
| 2026-11-29 14:03:27.512 ERROR timonier  GET /cart          620 ms 12 spans|
| 2026-11-29 14:03:20.003       timonier  GET /health          3 ms  1 span |
| 2026-11-29 14:02:58.411       (no service) (root span missing) 1.2 s 4 sp.|
| ...                                                                       |
|                          [Load older traces]                              |
+---------------------------------------------------------------------------+
```

- Form: the logs filter row. Widths: Time range `12rem`, Service `12rem`, Operation `flex: 1 1 14rem`, Min. duration `10rem`. The checkbox field sits on the last row next to Search. Custom From and To get their own row, as on logs. The logs "More filters" group (the attributes textarea) sits before Search, with the hint "One key=value per line, matched on one span. Put a value in quotes to match it as text. Quote a key that contains =, for example "flag=checkout.v2"=on."
- The list is an `<ol class="traces" aria-label="Traces, newest first">`. Each `<li>` holds one `<a href="/traces/<id>?<filters>">`, a CSS grid with columns `[time] 23ch [status] 5ch [service] minmax(6rem, 12rem) [name] 1fr [duration] 8ch [spans] 9ch`, gap `--space-3`, padding `--space-2` `--space-3`, `min-height: var(--target)`, a 1 px `--color-border` line between rows. Service and name are cut with an ellipsis; duration and spans are right-aligned.
- Row links use `--color-text`, no underline. Hover: `--color-surface` background, as logs rows.

### Results view, narrow (below 48rem)

```
+------------------------------+
| tinyobserve       [Sign out] |
| Logs   Metrics   Traces      |
+------------------------------+
| Time range                   |
| [Last 1 hour             v]  |
| Service                      |
| [timonier                 ]  |
| Operation                    |
| [GET /cart                ]  |
| Min. duration (ms)           |
| [500                      ]  |
| [x] Only traces with errors  |
| [          Search          ] |
|                              |
| Showing 50 traces, newest... |
| 14:03:27.512 ERROR    620 ms |  row line 1
| timonier GET /cart  12 spans |  row line 2
|------------------------------|
| [    Load older traces     ] |
+------------------------------+
```

- Fields stack full width, gap `--space-3`. Search is full width.
- Row line 1: time (narrow format from logs), status badge, duration pushed right. Line 2: service, name (wraps, up to 2 lines with `line-clamp`), span count pushed right. Load older traces is full width.

### Trace view, wide (48rem and up)

```
+---------------------------------------------------------------------------+
| [Back to results]                                                         |
| GET /cart                                                     h2          |
| ERROR  timonier  2026-11-29 14:03:27.512  620 ms  12 spans                |
| Trace ID 0123456789abcdef0123456789abcdef                                 |
| [notice: Part of this trace is missing ...]       only when incomplete    |
| 12 spans. Times are in Europe/Paris.              status line             |
|                                                           [Expand all]    |
| +-------------------------------------------+ +-------------------------+ |
| |0 ms     155 ms    310 ms    465 ms  620 ms| | GET /cart        h2     | |
| |v GET /cart  timonier            620 ms    | | [Back to the waterfall] | |
| |[====================================]     | | Span                    | |
| |  v ERROR SELECT carts  postgres  410 ms   | |  Service   timonier     | |
| |       [==========================]        | |  Status    Error: ...   | |
| |    > cache.get  redis             12 ms   | |  ...                    | |
| |          [=]                              | | Span attributes         | |
| |  (parent missing) render          80 ms   | | Resource attributes     | |
| |                          [=====]          | | Events (1)              | |
| +-------------------------------------------+ | Links                   | |
|   waterfall, 3fr                              +-------------------------+ |
|                                                 span details, 2fr, sticky |
+---------------------------------------------------------------------------+
```

- The search form and results list are hidden while a trace is open. Nav and Sign out stay.
- Trace header: "Back to results" (secondary button), then the `<h2 id="trace-title" tabindex="-1">`, then a meta line in `--text-small` with gap `--space-3` that wraps: status badge (only when `error`), root service, start time (logs row format), duration, span count. Then "Trace ID" in `--color-text-muted` and the ID in `--font-mono` with `overflow-wrap: anywhere`.
- Notices (see "Incomplete and truncated traces") sit under the header, then the status line, then the toolbar: "Expand all" (secondary button), right-aligned, shown only while a branch is collapsed.
- Body: a grid `minmax(0, 3fr) minmax(0, 2fr)`, gap `--space-5`. The span details panel is `position: sticky; top: 0; max-height: 100vh; overflow-y: auto`, so it stays in view while a long waterfall scrolls.

### Trace view, narrow (below 48rem)

```
+------------------------------+
| tinyobserve       [Sign out] |
| Logs   Metrics   Traces      |
+------------------------------+
| [Back to results]            |
| GET /cart                    |
| ERROR timonier 14:03:27.512  |
| 620 ms 12 spans              |
| Trace ID 0123456789abcdef01  |
| 23456789abcdef               |
| 12 spans. Times are in ...   |
| 0 ms      310 ms      620 ms |  axis, 3 ticks
| v GET /cart          620 ms  |
| [==========================] |
|  v ERROR SELECT car… 410 ms  |
|      [=================]     |
|    > cache.get        12 ms  |
|          [=]                 |
|------------------------------|
| GET /cart                h2  |  span details, after the waterfall
| [Back to the waterfall]      |
| Span                         |
| Service                      |
| timonier                     |
| ...                          |
+------------------------------+
```

- One column. The details panel follows the waterfall. Its `<dl>` groups use the narrow logs layout (key above value).
- Selecting a span with a tap or Enter scrolls the details panel into view and moves focus to its heading. "Back to the waterfall" returns focus to the selected row and scrolls it into view.

### Waterfall rows

Every row has two lines at every width. One layout keeps the CSS small, and the bar line is never indented, so all bars share one time axis.

- Line 1, indented by depth: chevron slot (`1.5rem` wide), depth label (only past the cap), status badge (only for status code 2), span name, service, duration pushed right.
  - Indent: `padding-left: calc(min(var(--depth), var(--indent-cap)) * var(--indent))`, with `--depth` set per row (top level is 0).
  - Name: `--font-mono`, `--text-small`, `--color-text`. Service: `--text-small`, `--color-text-muted`, shown only on top-level rows and where it differs from the parent's service. Name and service share one line and are cut with an ellipsis; the full text is in the details panel.
  - Duration: `--font-mono`, `--text-small`, right-aligned, does not wrap.
  - A span whose parent is missing shows "(parent missing)" in `--color-text-muted` before its name.
  - Depth label: when `--depth` is past `--indent-cap`, line 1 starts with `L<level>` (for example `L12`) in `--color-text-muted`, `--font-mono`, `--text-small`, so rows past the cap still show their depth. `aria-hidden="true"`; `aria-level` carries it for assistive technology.
- Line 2, the bar track: full row width, height `--bar-height`, faint vertical grid lines at every 25% (`linear-gradient` in `--color-grid`, decorative). The bar inside is `--bar-height` tall, `--radius` corners, `margin-left: calc(var(--start) * 100%)`, `width: max(var(--bar-min), calc(var(--width) * 100%))`, and the track has `overflow: hidden`.
  - `--start` and `--width` are fractions of the trace duration, set with `element.style.setProperty`. The asset CSP (`default-src 'self'`) blocks `style` attributes in markup and `setAttribute("style", …)`, but allows the CSSOM.
  - Bar colour: `--color-accent`; status code 2: `--color-danger`. Both pass 3:1 on `--color-bg` and `--color-surface` (README table).
- Row: padding `--space-2` `--space-3`, gap `--space-1` between the lines, `min-height: var(--target)`, no divider lines (the bars separate rows). Hover: `--color-surface`.
- Selected row (`aria-selected="true"`): `--color-surface` background and a `--focus-width` inset left border in `--color-accent` (`box-shadow: inset var(--focus-width) 0 0 var(--color-accent)`), so selection shows by shape as well as colour and the layout does not move.
- Chevron: the logs `.chev` glyphs, "▸" collapsed and "▾" expanded, `aria-hidden="true"`. Leaf rows keep the empty slot so names align. A pointer press on the chevron slot (1.5rem by the full row height, above 24 by 24 px) toggles; a press anywhere else on the row selects.

The time axis sits above the first row with the same horizontal padding as the bar track: tick labels at 0, 25, 50, 75 and 100% of the trace duration in the wide layout, and at 0, 50 and 100% in the narrow layout. `--font-mono`, `--text-small`, `--color-text-muted`. The first label is left-aligned, the last right-aligned, the others centred on their tick. The axis is `aria-hidden="true"`; each row states its own offset in text.

## Waterfall rules

### Building the tree

1. Index the returned spans by `span_id`. When an ID appears twice, the first span keeps the index entry and children attach to it; the later one still renders as its own row.
2. A span is a true root when `parent_span_id` is empty or only zeros.
3. A span whose parent ID is not in the index is an orphan. It renders at the top level with "(parent missing)". This covers spans cut off by retention, by `truncated`, and broken instrumentation.
4. After walking down from the top-level spans, any span not reached (a parent cycle) also renders at the top level as an orphan. Every returned span appears exactly once.
5. Top-level rows and siblings are ordered by start time, then by API order.

### Time axis

- `t0` is the earliest `start_time_unix_nano` among the returned spans; the end is the latest `end_time_unix_nano`. The axis uses the returned spans, not the summary, so a truncated trace still fills the width.
- A span with an end before its start has duration 0. When the whole trace lasts 0 ns, every bar sits at the left at `--bar-min` and the axis shows only "0 ms".
- Use `BigInt` for nanosecond arithmetic before converting to fractions, as `millis()` does on logs.

### Durations

Format with 3 significant digits and the largest unit that keeps the number at 1 or more: `850 ns`, `12.3 µs`, `410 ms`, `1.24 s`; from 60 s, `2 min 5 s`; from 1 hour, `1 h 12 min`. The same function formats row durations, offsets, axis ticks and the results list.

### Large and deep traces

- Up to 500 returned spans, every branch starts expanded.
- Above 500, rows at level 3 and deeper start collapsed (levels 1 and 2 show), and the "Expand all" button shows. The status line says so (see "States").
- Build the DOM of a branch's rows the first time that branch is shown, not upfront, so a 10,000-span trace does not create 10,000 hidden rows on load.
- Indent cap: `--indent-cap` is 4 in the narrow layout and 16 in the wide layout, with `--indent` at `0.75rem`. At 320 px that leaves about 100 px for the name and service at the cap. Deeper rows keep the capped indent and show the `L<level>` label.
- Collapse state is not stored. A new trace starts from the defaults above.

### Selection and the URL

- On load, the selected span is the one named by `span=` in the query if it is in the trace, otherwise the first true root, otherwise the first row. Its ancestors are expanded and its row is scrolled into view.
- When `span=` names a span that is not in the returned spans, the page selects the default span and the status line adds "The linked span is not in this trace."

## Span details panel

A `<section class="detail" aria-labelledby="span-title">` with `--color-surface` background, padding `--space-3`, `--radius`. It reuses the logs `group()` rendering: `<h2>` per group, sorted keys, "None" for an empty group, pretty JSON for objects.

1. `<h3 id="span-title" tabindex="-1">` with the span name, `overflow-wrap: anywhere`. (The panel heading is `<h3>` because the trace title is the `<h2>`; group headings inside the panel are `<h3>` too, styled like the logs `.detail h2`.)
2. "Back to the waterfall", a secondary button.
3. "Span": Service; Status ("Unset", "OK", or "Error", then `status_message` after ": " when present); Kind (0 "Unspecified", 1 "Internal", 2 "Server", 3 "Client", 4 "Producer", 5 "Consumer", other numbers as the number); Start (local full time, then the UTC ISO time with nanoseconds, as logs "Time"); Offset ("120 ms after the trace start"); Duration; Span ID; Parent span ID (the ID, then " (not stored)" for an orphan; "None" for a root); Trace state (omitted when empty); Flags (omitted when 0); Scope (omitted when both parts are empty).
4. "Span attributes", "Resource attributes".
5. "Events (N)": an `<ol>` in time order. Each item: a line with the offset from the span start (`+12.3 ms`) and the event name in `--font-mono`, then the event attributes as a `<dl>`. "None" when there are no events.
6. "Links (N)": an `<ol>`. Each item: "Trace ID" as a link to `/traces/<id>?<filters>&span=<span id>` (for the current trace too, which then only selects the span), "Span ID", trace state when set, and the attributes. "None" when there are no links.

All values are selectable text.

## Incomplete and truncated traces

Shown as notices (`.notice`) under the trace header. Both can show at once, truncated first.

| Condition | Heading | Text |
|---|---|---|
| `truncated` | This trace is too large to show whole | Showing the first {returned} of {span_count} spans, earliest first. Spans after that are left out. |
| `incomplete` and not only because of `truncated` (`root` is `null`, or an orphan exists that truncation does not explain) | Part of this trace is missing | Some spans of this trace are not stored, often because retention deleted an older day. Spans whose parent is missing are shown at the top level and marked "(parent missing)". |

With `root: null`, the trace title is "Trace without a root span" and the meta line shows "(no service)". In the results list, a `root: null` row shows "(no service)" and "(root span missing)" in `--color-text-muted` in place of the service and name, and an `incomplete` row with a root adds " (incomplete)" in `--color-text-muted` after the name. These are text cues, not colour.

## From a log to its trace

On the logs page, in an expanded row's "Details" group, the "Trace ID" value is followed by a space and a link "Open trace" to `/traces/<trace_id>?<logs range params>&span=<span_id>` (`&span=` only when the log has a span ID). Links in the old form `/traces?…#trace=…` still work through the redirect. It is a plain link: middle-click and "open in new tab" work. The ID text stays plain so it can still be selected and copied. The link is only added when `trace_id` is 32 hex characters and not all zeros.

## Fields

| Field | Control | Maps to | Notes |
|---|---|---|---|
| Time range | The shared `<select>` and Custom From and To, moved into this form by script as on metrics | `start_unix_nano`, `end_unix_nano` | Same presets, default Last 1 hour, same checks. |
| Service | `<input type="text" list="trace-services" autocomplete="off" spellcheck="false">` with a `<datalist>` | `service` | Suggestions: distinct `root.service` values seen in loaded results this visit. Trimmed. Empty sends nothing. |
| Operation | `<input type="text" list="trace-operations" autocomplete="off" spellcheck="false">` with a `<datalist>` | `operation` | Suggestions: distinct `root.name` values seen in loaded results. Trimmed. |
| Min. duration (ms) | `<input type="text" inputmode="decimal" autocomplete="off">` | `min_duration_nanos` | Milliseconds, decimals allowed (`0.5`). Sent as a decimal string of `round(ms * 1,000,000)`. Empty or 0 sends nothing. |
| Only traces with errors | `<input type="checkbox">` inside its `<label>`, label row at least `--target` high, `accent-color: var(--color-accent)` | `errors_only` | Unchecked sends nothing. |

The search sends `limit: 50`. The page keeps at most 1,000 traces loaded, as logs keeps 5,000 rows.

### Client-side checks

| Check | Field | Message |
|---|---|---|
| Range checks | From, To | Same messages as logs |
| Min. duration not a number, or negative | Min. duration (ms) | "Error: Enter a duration in milliseconds, 0 or more." |
| Trace ID in the route not 32 hex characters | none (error panel) | See "Error copy" |

## States

### Results view

| State | What the operator sees | Status line | Focus |
|---|---|---|---|
| Initial search | Form with URL values or defaults, empty list | "Searching…" | unchanged |
| Searching again | Previous list at `opacity: 0.6`, `aria-busy="true"`; Search aborts and restarts, as logs | "Searching…" | unchanged |
| Results | List | "Showing 50 traces, newest first. Times are in Europe/Paris." ("1 trace" for one) | unchanged |
| Empty | Notice "No traces found" / "Nothing matches these filters between 13:03 and 14:03 today. Try a wider time range or remove a filter." | "No traces found." | unchanged |
| Page with no traces but a cursor | Button stays | "No more matches in this stretch. Older traces may still match." | unchanged |
| Loading older | Button text "Loading…", ignores presses | unchanged | on the button |
| Exhausted | "No older traces in this range." in `--color-text-muted` | | end note if the button had focus |
| Cap | "1,000 traces loaded. Narrow the time range or filters to see older ones." | | end note if the button had focus |
| Field error | Field error, `aria-invalid`, no request | unchanged | first invalid field |
| `503` | Retried once after `Retry-After` (the `post` helper). Then the error panel. | "Searching…" during the retry | panel heading |
| `400`, `500`, network | Error panel "The search did not work", sentence, "Try again". List cleared (new search) or kept (load older), as logs. | "The search did not work." | panel heading, or the retry button for load older |
| `401` | Sign-in view, "Your session has ended. Enter the token again." After sign-in, the page reruns what it was doing: the search, or opening the trace of the route. | | token input |

### Trace view

| State | What the operator sees | Status line | Focus |
|---|---|---|---|
| Loading | "Back to results" and the title "Loading trace" (the previous trace's header and waterfall are removed) | "Loading trace…" | SvelteKit's default after the navigation; unchanged when only Try again reloads |
| Loaded | Header, notices, axis, waterfall, details of the selected span | "12 spans. Times are in Europe/Paris." | the trace `<h2>`, or the selected row when `span=` named a span |
| Loaded, more than 500 spans | As loaded, deeper levels collapsed, "Expand all" shown | "2,400 spans. Levels 3 and deeper are collapsed. Times are in Europe/Paris." | as loaded |
| Partial: incomplete, truncated, orphans | Notices, "(parent missing)" rows | as loaded; when truncated: "Showing 10,000 of 12,345 spans. …" | as loaded |
| Linked span missing | Default span selected | adds "The linked span is not in this trace." | as loaded |
| `404` | Error panel "Can't open the trace" / not-found sentence, and "Back to results" (no Try again) | "The trace did not load." | panel heading |
| Malformed trace ID in the route | Same panel with the invalid-link sentence; no request | "The trace did not load." | panel heading |
| `503` | Retried once, then the panel with the busy sentence and "Try again" | "Loading trace…" during the retry | panel heading |
| `400`, `500`, network | Panel with the sentence and "Try again" | "The trace did not load." | panel heading |
| `401` | Sign-in view, then the trace reopens | | token input |

Focus and disabled: every control and the tree have the README focus outline; on a tree row the outline wraps the whole row. Nothing is disabled.

## Error copy

Panel heading: "The search did not work" (results), "Can't open the trace" (trace view).

| Cause | Sentence |
|---|---|
| `404` | "No spans are stored for this trace ID. It may be older than the retention period, or the ID may be wrong." |
| Malformed trace ID | "This link does not hold a valid trace ID. A trace ID is 32 hexadecimal characters." |
| `503` `search timed out` | Logs sentence: "The search took too long. Try a shorter time range or add a filter." |
| `503` `query timed out`, `storage read timed out` (trace view) | "Opening the trace took too long. Try again in a moment." |
| `503` `storage read timed out` (search) | The logs timeout sentence. |
| `503` `too many requests in flight` | Logs sentence. |
| `503` `storage is not available` | "The storage is not available. Check that tinyobserve is running correctly, then try again." (Make the existing logs sentence say "storage" instead of "log storage" so one sentence serves every page.) |
| `400` | "The server refused the search: {error}." / "The server refused the request: {error}." |
| `500`, unknown | "The server could not run the search. Check the tinyobserve logs, then try again." (search) / "The server could not open the trace. Check the tinyobserve logs, then try again." |
| Network | Logs `NETWORK_ERROR` sentence. |

`storage read timed out` is not in `BUSY_SENTENCES` today, so logs and metrics also fall back to the generic sentence for it. Add it while doing this story.

## Accessibility

### Results view

- Focus order: Skip to results, Logs, Metrics, Traces, Sign out, Time range, (From, To), Service, Operation, Min. duration (ms), Only traces with errors, Search, each result link, Load older traces.
- Result links are ordinary links: Tab moves between them, Enter opens. The accessible name is the visible text, for example "2026-11-29 14:03:27.512 ERROR timonier GET /cart 620 ms 12 spans".

### Trace view: tree semantics

A single-select ARIA tree, not a treegrid: each row is one item with no separate cells to navigate, so `tree` gives the right announcements with less script.

- `<ul role="tree" aria-labelledby="trace-title">`, flat. Each row is `<li role="treeitem">` with `aria-level` (1 for top level), `aria-setsize`, `aria-posinset`, `aria-selected`, and `aria-expanded` only when it has children. Rows of a collapsed branch are `hidden` (or not built yet). A flat list keeps every bar track the same width.
- Roving tabindex: the tree is one Tab stop. The selected row has `tabindex="0"`, all others `-1`. Tab from outside lands on the selected row; the next Tab leaves the tree for "Back to the waterfall".
- Keys (WAI-ARIA tree pattern):
  - Down / Up: next / previous visible row.
  - Right: on a collapsed row, expand; on an expanded row, move to its first child; on a leaf, nothing.
  - Left: on an expanded row, collapse; otherwise move to the parent row.
  - Home / End: first / last visible row.
  - Selection follows focus: moving to a row selects it, updates the details panel and the `span=` of the URL. The panel is not a live region, so arrowing does not flood a screen reader.
  - Enter or Space: move focus to the details heading (`#span-title`). "Back to the waterfall" returns focus to the selected row.
- Accessible name of a row: its line 1 text in visual order, plus visually hidden text for the offset. For example: "ERROR SELECT carts postgres 410 ms, starts at 120 ms". An orphan: "(parent missing) render 80 ms, starts at 500 ms". The bar line, the chevron and the depth label are `aria-hidden="true"`.
- Collapsing a branch that holds the focused row is impossible from the keyboard (Left on an expanded row keeps focus on it). With a pointer, collapsing a branch that holds the selected row selects the collapsed row.

### Both views

- `<h1>` "Traces" (visually hidden). Document title "Traces · tinyobserve"; with a trace open, "Trace GET /cart · tinyobserve" ("Trace 0123abcd · tinyobserve", the first 8 hex characters, when `root` is `null`).
- Each view has one `role="status"` line. Error panels use `role="alert"`. Notices are not live regions; their text is reached in reading order after the title, before the tree.
- After a trace loads, focus moves to the trace `<h2>` (or the selected row when the query has `span=`). After "Back to results", focus returns to the result link that opened the trace when it is still in the list, otherwise to the `<h1>`.
- Error status uses the text badge "ERROR" (`.sev sev-error`) in rows, the header and the results list. Colour of the bar is a second cue only.
- Targets: rows at least `--target` high; chevron slot at least 24 by 24 px; buttons and the checkbox label at least `--target` high.
- At 320 px and at 200% zoom nothing scrolls sideways: names are cut or wrapped, IDs use `overflow-wrap: anywhere`, bars are percentages of the track.

## Responsive summary

| Width | Results view | Trace view |
|---|---|---|
| 320 px | Stacked fields; two-line rows; nav on its own header row | One column; indent cap 4; axis ticks 0/50/100%; details after the waterfall, focus moves there on tap or Enter |
| 375 px | As 320 | As 320, about 55 px more for names |
| 768 px | Wide form row (wraps to two rows); one-line grid rows | Two columns 3fr / 2fr (waterfall about 440 px, details about 290 px with stacked key and value); indent cap 16; five ticks |
| 1280 px | As 768, one form row | As 768, waterfall about 690 px |
| 200% zoom on 1280 | Narrow layout | Narrow layout |

Light and dark: only existing colour tokens are used, so both themes follow `prefers-color-scheme` with no new pairs to measure. Bars and selection are on `--color-bg` and `--color-surface`, already measured.

## Tokens

New tokens, added to `README.md`:

| Token | Value | Use |
|---|---|---|
| `--bar-height` | `0.5rem` | Waterfall bar and track height |
| `--bar-min` | `2px` | Minimum bar width, so a 0 ns span still shows |
| `--indent` | `0.75rem` | Indent per tree level |
| `--indent-cap` | `4`, `16` from `48rem` up | Deepest level that still indents (unitless) |

Existing tokens used: `--color-bg`, `--color-surface` (hover, selected row, details panel), `--color-text`, `--color-text-muted` (service, axis, depth label, muted states), `--color-border` (results dividers), `--color-accent` (bars, selection border, focus), `--color-danger` (error bars, panel border), `--color-sev-error` (ERROR badge), `--color-grid` (track grid lines), `--font-mono`, `--font-sans`, `--text-small`, `--text-title`, `--weight-bold`, `--space-1` to `--space-5`, `--radius`, `--target`, `--focus-width`, `--content-max`.

## Copy

| Element | Text |
|---|---|
| Nav | Logs, Metrics, Traces |
| Heading (hidden) | Traces |
| Field labels | Time range, From, To, Service, Operation, Min. duration (ms), Only traces with errors |
| Service hint | Exact service.name of a span. Leave empty for all services. |
| Operation hint | Exact span name, for example GET /cart. |
| Min. duration hint | Matches a span at least this long, not the whole trace. |
| Search button | Search |
| Load button | Load older traces / Loading… |
| Back buttons | Back to results, Back to the waterfall |
| Expand button | Expand all |
| Trace title without root | Trace without a root span |
| Missing values | (no service), (root span missing), (incomplete), (parent missing), None |
| Detail group headings | Span, Span attributes, Resource attributes, Events (N), Links (N) |
| Offset | 120 ms after the trace start / starts at 120 ms (screen readers) |
| Status values | Unset, OK, Error |
| Log link | Open trace |
| Retry | Try again |

All other copy is in the state, notice and error tables above.

## Size

The always-loaded assets (`index.html`, `app.css`, `app.js`, `favicon.svg`) were 60,335 bytes at the time, against the `assets_stay_within_budget` limit of 61,440. The trace page code did not fit in the remaining space, so it ships as `traces.js` and `traces.css`, loaded only on `/traces` (like `uplot.js`). They were 35,633 bytes at the time, against their own limit of 40 KiB (40,960 bytes). `index.html` holds only the three-page nav and a skeleton traces view; the script builds the form, list and trace view.

Choices made to keep the page small:

- No library, canvas or SVG. Bars are `<div>`s placed by two CSS custom properties.
- A flat ARIA tree instead of a treegrid or nested groups: no cell navigation, one row layout.
- One two-line row layout at every width; the wide layout only changes the page grid and two tokens.
- Reuse instead of new code: the moved time range and Custom fields, `post`, `failure`, `fieldError`, `showSignin`, `setStatus`, `between`, `rowTime`, `utc`, `group()`, `entries()`, the `.detail`, `.sev`, `.chev`, `.notice`, `.error-panel`, `.status` and `.more` styles, and the logs load-older logic.
- Most of the trace view DOM (rows, details panel) is built by script from `el()`, so `index.html` grows only by the form, the list and empty containers.
- Left out: colour per service, a minimap, span search, event markers on bars, span typeahead, Collapse all, and a sticky time axis.

## Affected surfaces

Hints for the architect to verify:

- `telemetry-ui` `asset()`: `/traces` serves `INDEX`; update `allowed_paths_return_content` and add `/traces/` to the rejected paths. Budget test per open decision 1.
- `index.html`: the Traces nav link in all three headers, the traces view section (form, status, notices, panels, list, trace view containers).
- `app.css`: results rows, trace header, waterfall rows and bars, axis, tree selection, the two-column trace layout, new tokens.
- `app.js`: `PAGE` and `TITLES` learn `traces`; `showView` a fourth view; `updateNav` must handle three pages (today it assumes the other page is the one that is not current); `BUSY_SENTENCES` gains `storage read timed out` and the neutral storage sentence; the logs `details()` adds the "Open trace" link; new search, trace routing, tree building, keyboard handling and details panel.
- `docs/install.md` only if the page is mentioned there.
- `README.md` (design): new tokens (done with this spec).

## UI acceptance criteria

Navigation and URL:

1. All three pages show Logs, Metrics and Traces in the header, the current one with `aria-current="page"`; the range carries between all three in both directions.
2. Selecting a result changes the URL to `/traces/<id>?<filters>` and shows the trace. Browser Back returns to the same results list without a new search request; Forward reopens the trace.
3. Reloading `/traces/<id>?range=6h&span=<id>` opens that trace with that span selected and in view, and sends no search request until Back to results.
4. Selecting another span updates `span=` in the query without adding a history entry.
5. On the logs page, an expanded log with a trace ID shows "Open trace", which opens `/traces/<id>` with the logs range in the query and the log's span selected.

Results view:

6. Each filter changes the request as the field table says; `min_ms=0.5` sends `"min_duration_nanos": "500000"`; the URL updates after the search and a reload restores the form and results.
7. Each row shows start time, an ERROR label for error traces, service, root name, duration and span count. A `root: null` row shows "(no service)" and "(root span missing)"; an incomplete row with a root shows "(incomplete)".
8. Empty, load older, exhausted, empty-page-with-cursor and 1,000-trace cap states show the copy above.

Trace view:

9. Spans nest by `parent_span_id`, ordered by start time, and every returned span appears exactly once, including a span whose parent is not stored (top level, "(parent missing)") and spans in a parent cycle.
10. Bars share one time axis: a span starting at half the trace duration has its bar's left edge at the middle of the track at every indent depth; a 0 ns span shows a bar at least `--bar-min` wide.
11. Error spans show the ERROR text label in the row and in the details status; the bar uses `--color-danger`.
12. Selecting a span by click, tap or keyboard shows its span group, attributes, resource attributes, events and links. Link trace IDs open the linked trace.
13. An incomplete trace and a truncated trace show their notices with real counts; a `root: null` trace has the title "Trace without a root span".
14. A trace with more than 500 spans opens with levels 3 and deeper collapsed, says so in the status line, and "Expand all" expands every branch.
15. At 320 px, a 30-level deep trace indents no further than level 4, rows past it show `L<level>`, and no horizontal scrollbar appears. At 768 px and up the cap is 16 and the details panel stays in view while the waterfall scrolls.
16. `404`, a malformed trace ID, `503` (after one retry), `500` and network failure each show the trace panel with the copy above; `404` and the malformed trace ID offer only "Back to results".

Accessibility:

17. The tree is one Tab stop; Up, Down, Left, Right, Home, End, Enter and Space behave as listed; a screen reader announces each row's name, level, position, expanded state and selection.
18. Focus moves to the trace heading after a trace loads and back to the opening result link after Back to results.
19. The whole flow (search, open, navigate spans, read details, open a linked trace, go back) works with the keyboard alone with a visible focus outline at every stop.
20. Both themes use only README tokens; every pair passes the README contrast table.
21. Rows, buttons and the checkbox label are at least 44 px high; the chevron target is at least 24 by 24 px.
22. The network panel shows requests to the page's own origin only; no new third-party file is added.

## Dependencies

- Existing: README tokens and components, the logs and metrics page helpers, the session cookie, `POST /api/traces/search` and `POST /api/traces/get` (#17).
- Must land first or with this story: the `/traces` asset route, the new tokens, the three-page `updateNav`, and the budget decision.
- No new third-party dependency.

## Open decisions

Defaults are chosen; change them if the lead disagrees.

1. Asset budget. Decided: the traces code is `traces.js` and `traces.css`, loaded only on `/traces`, with their own 40 KiB cap. The always-loaded 60 KB budget is unchanged.
2. Opening a trace from a link does not run the search until Back to results. Saves a heavy query on every "Open trace" from logs. Default: yes.
3. Logs to trace link carries the logs time range. Default: yes, so Back to results lists traces of the same period.
4. Span selection follows keyboard focus. Default: yes (single-select tree, panel not live).
5. No colour per service in bars. Default: one bar colour plus service text, because eight series colours would not cover many services and colour alone cannot carry the service.
6. Results page size 50 and a 1,000-trace cap. Default: as stated.

## Out of scope

A link from a trace or span to its logs (the logs API has no trace ID filter), span search inside a trace, a service map, comparing traces, event markers on bars, a minimap, typeahead in the tree, and saved searches. Add them when an operator asks.
