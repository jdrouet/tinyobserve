# Logs page

Note: ADR 0033 replaced the hand-written assets with a SvelteKit app. The file names below (`index.html`, `app.css`, `app.js` and the per-page scripts), the vendored `uplot.js` with VENDORED.md, the 60 KiB budget and `assets_stay_within_budget` describe the old UI. The budget is now 305 KiB for all JS and CSS and 155 KiB for the first load (`bundle_stays_within_budget`). References to `README.md` for tokens, components, severity and accessibility rules now mean `design-system.md`, which wins where its tokens conflict with this spec (see its table "Tokens from the old system"). The "Sign-in" section and the search-first start in "Flow" are replaced by `sign-in-and-shell.md`: the app checks `GET /api/session` before it requests any data.

Note: design-system.md round 3 (#461) replaced the shell: a 200 px slate sidebar on desktop, a top bar with a tab row on phones, a 44 px toolbar panel holding the page `<h1>` and its controls, and page content in white panels on a light ground. Where this spec describes the header, nav, Sign out or page layout, `sign-in-and-shell.md` and `design-system.md` win. `--content-max` is removed: data pages use the full width of the work area. The facets, histogram strip, row table and detail panel are in `design-system.md`, Page panels.

Note: #462 (2026-12-06) rebuilds this page in the SvelteKit UI at parity (PO decision on #462). The section "#462: the Logs page in the SvelteKit UI" is the current spec. It replaces the "Logs view" layouts, the "Result rows" markup, "Expanded details" and the focus order; the filters, checks, URL state, paging, states and error copy still hold. Facet counts (#470) and the histogram (#471) are not part of it.

Note: #464 (2026-12-07) moves the Time range, From and To fields into the shared Range fields component (`design-system.md`, App shell, Range fields) with no visible change, and the nav links no longer keep this page's range once another page is shown (No stale range).

Note: #549 (2026-12-09) replaces the Min. severity `<select>` with radio rows that show counts. The section "#549: severity counts in the filters" is the current spec for that field; the Filters table row for Min. severity and the #462 statement "nothing becomes a checkbox" no longer hold for it.

Note: #550 (2026-12-09) adds service radio rows with counts under the Service field and drops the service `<datalist>`. The section "#550: service counts in the filters" is the current spec for that field; the Filters table row for Service, the datalist in the #462 list of what carries over, and "There is no endpoint that lists services" in "What the API gives us" no longer hold.

Design spec for story #7, "Browse and search logs in a web page". It uses the tokens, components and rules in `README.md`.

## Job

When something in my homelab misbehaves, I want to find the matching logs from my phone or laptop, so I can understand what went wrong without writing API calls by hand.

## #462: the Logs page in the SvelteKit UI

The PO decided on #462: parity now, panels later. This section rebuilds today's behaviour in the look of `design-system.md`, with filters in a left panel, the row table and a detail panel. Facet counts (#470) and the time histogram (#471) are out of scope, as is any behaviour today's page does not have. Everything below "What the API gives us" still holds unless this section changes it.

### What carries over unchanged

Filter controls and their mapping (see "Filters"), attribute line parsing, "Client-side checks", "URL state", "Loading older logs" (cursor paging, 5,000-row cap, end note), the "States" rows for searching, results, empty, partial, exhausted, row cap, session ended, the `503` retry and both error panels, "Error copy", stale-response handling (a replaced request is ignored), the service `<datalist>`, and "after a new search, focus stays where it was".

### Where the controls go

One `<form class="logs" novalidate>` wraps the toolbar and the panels, so Enter in any text field submits it, as today. Control types and semantics do not change; nothing becomes a checkbox.

| Control | Desktop | Phone |
|---|---|---|
| Message contains (`type="search"`) | Toolbar, the query field (`flex: 1`, `min-width: 12rem`, `--font-mono` `--text-sm`) | Toolbar, full row |
| Time range (`<select>`) | Toolbar, after the query field | Toolbar, next row |
| From, To (`datetime-local`, Custom only) | Toolbar, after Time range; the toolbar wraps to a second row. The time zone hint and each field error take a full toolbar row | Toolbar, one row each |
| Search (primary) | Toolbar, last | Toolbar, after Time range |
| Service (text + `<datalist>`), with its hint | Filter panel, first | Filter panel |
| Min. severity (`<select>`) | Filter panel, second | Filter panel |
| Attributes (`<textarea rows="3">`), with hint and field error | Filter panel, third, always visible: the "More filters" disclosure is dropped | Filter panel |

- Toolbar fields put the label beside the control (`.field-inline`: `display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-1)`, label `--text-sm` `--weight-medium`), so the toolbar keeps its 44 px height. A hint or field error inside it takes `flex-basis: 100%`. The "Message contains" hint stays its accessible description but is `.visually-hidden`: a 44 px toolbar has no room for it.
- Filter panel fields are `.field` blocks (label above), full panel width.
- Phone filter panel: `<summary>` "Filters", closed by default. It opens by itself on load when the URL sets service, severity or an attribute, so an active filter is never hidden (today's "More filters" rule, widened to the panel). With active filters the summary reads "Filters (N active)": 1 for service, 1 for severity, 1 per attribute line. A failed check on Attributes opens it before focus moves there.
- `design-system.md` "Facets": #462 builds the panel (container, width, scroll, phone disclosure) around today's three fields. Checkbox value rows with counts belong to #470, which also decides whether service and severity become multi-select.

### Layout

Desktop, 60rem and up (1280 px, a row open):

```
+---------+--------------------------------------------------------------------+
|         | Logs  Message contains [order.......] Time range [Last 1 hour v] [Search] |  toolbar 44
| sidebar +-------------+--------------------------------+---------------------+
|         | Service     | Showing 100 logs, newest first | 14:03:27.512 ERROR api [Close]
|         | [api      ] | TIME     LEVEL SERVICE MESSAGE | connection refused… |
|         | hint        | 2026-... ERROR api     conn... | LOG ATTRIBUTES      |
|         | Min. sever. | 2026-... WARN  api     retr... | job.id   42         |
|         | [Any     v] | ...                            | ...                 |
|         | Attributes  | [Load older logs]              |                     |
|         | filters 200 | row table, flex 1              | detail 320          |
+---------+-------------+--------------------------------+---------------------+
```

Below 80rem the detail panel overlays the right edge of the row table instead of taking a column (`design-system.md`, Detail panel).

Phone, below 60rem (320 px):

```
| top bar, tabs                      |
| Logs                               |  toolbar
| Message contains [...............] |
| Time range [Last 1 hour v] [Search]|
| > Filters (1 active)               |  filter panel
| Showing 100 logs, newest first...  |  row table panel
| 14:03:27.512 ERROR api             |  row, line 1
| connection refused to db:5432      |  message, up to 3 lines
| [Load older logs]                  |
| detail panel, when a row is open   |
```

### Scroll

| Width | What scrolls | How it gets its height |
|---|---|---|
| 60rem and up | `.rows-scroll` (column head, rows, list footer), the filter panel and the detail panel, each on its own. The document does not scroll. | `form.logs` is `height: calc(100dvh - 2 * var(--space-3))` with `min-height: var(--panes-min-h)`. The toolbar is `flex: none`. `.panes` is `flex: 1 1 0; min-height: 0`; its panels stretch to its height and set `min-height: 0`. The status line sits above `.rows-scroll`, outside it. |
| Below 60rem | The document only. No panel has its own scroll. | Normal flow, no fixed height. |
| 60rem and up, window shorter than `--panes-min-h` plus 24 px | The document as well as the three panels | `min-height` wins |

- `<main>`, `body` and the shell do not change: `<main>` keeps `min-height: 100dvh` and never gets `overflow` or a fixed height. Only the Logs form gets a height. Navigating away still starts the next page at the top.
- "Load older logs", the end note and the load-older error panel are the list footer, after the last row: inside `.rows-scroll` on desktop, in the document on phones. The operator reaches them by scrolling to the end of the list, as today. Appending a page keeps the scroll position and focus; it is not infinite scroll.
- The browser scrolls a focused row into `.rows-scroll`; `scroll-padding-block-start: var(--row-h)` keeps it clear of the sticky head.

### Rows

- Markup, look and columns: `design-system.md`, Row table. Columns Time, Level, Service, Message. Cell content and formats as in "Result rows" (service "(no service)" muted, "(no message)" muted for a `null` body, compact JSON for other bodies, line breaks shown as spaces), without the chevron.
- The time format follows the layout breakpoint, now 60rem (was 48rem): `YYYY-MM-DD HH:MM:SS.mmm` at 60rem and up; below it `HH:MM:SS.mmm` for today and `MM-DD HH:MM:SS.mmm` otherwise. It updates when the breakpoint is crossed.
- Below 60rem the row is the narrow row of "Narrow row and large text" (#301, #197), applied to `.log-row`: `display: flex; flex-wrap: wrap; row-gap: var(--space-1); column-gap: var(--space-2)`; time `max-width: 100%`, `white-space: normal`; the severity never wraps; the service shrinks with an ellipsis and drops to its own line when it does not fit; the message is `flex-basis: 100%`, clamped to 3 lines (`line-clamp: 3` and the `-webkit-` form). That section's results at 320 px and 200% text still apply.

### Detail panel

Replaces "Expanded details". Content, in order: heading (full local time, severity, service), Close, the full message, then "Log attributes", "Resource attributes" and "Details" with the pairs, sort order, nanosecond UTC times and omissions of "Expanded details". Integers above 2^53 show exactly, as today. Look and behaviour: `design-system.md`, Detail panel.

Two changes from today follow from the PO's choice of a detail panel: one record is open at a time (today several rows can be open at once), and opening moves focus to the panel heading.

### States

As in "States", placed in the panels:

- Status line: first line of the row table panel, the page's only `role="status"`, with no `tabindex`.
- Initial load and searching: status "Searching…"; a previous list stays at `--opacity-stale` with `aria-busy="true"` on the `<ol>`. The column head stays.
- Empty: the `<ol>` and the column head are not rendered; a `.notice` with `<h2>` "No logs found" and the range sentence sits in `.rows-scroll`.
- Error on a new search: the list is cleared; the `.error-panel` (heading "The search did not work", focused, with "Try again") sits in `.rows-scroll`.
- Error on Load older: rows stay; the error panel replaces the button in the list footer; focus moves to its "Try again".
- Exhausted or capped while the button had focus: focus moves to the end note (`tabindex="-1"`), as today.
- Field errors: `.field-error` under From, To (toolbar) or Attributes (filter panel).
- Disabled: no control is disabled. A busy button says "Loading…".
- Session ended: after sign-in the page re-runs a search with the form values the user had when the session ended, not the URL's last Query. An explicit Sign out discards them.

### Keyboard and screen reader

Replaces the focus order of "Keyboard and screen reader": the shell (Skip to content, nav, Sign out), Message contains, Time range, (From, To), Search, the chart when it has bars (#720), (on phones the Filters summary), Service, Min. severity, Attributes, each row, the list footer button, then Close when the detail panel is open.

- The shell's "Skip to content" replaces today's "Skip to results".
- Rows: Tab and Shift+Tab move between rows; Enter or Space opens or closes the detail panel. No arrow-key bindings (today's page has none).
- Escape on a row or inside the detail panel closes the panel and focuses its row. Escape in a field keeps its native behaviour.
- A row's accessible name is its visible text in order; its state is `aria-expanded`.
- Headings: `<h1>` "Logs" in the toolbar; `<h2>` for "No logs found", the error panel and the detail heading; `<h3>` for the detail groups.

### Copy

As in "Copy", except: "Skip to results" and "More filters" are gone. New: "Filters", "Filters (2 active)", "Close", the column labels "Time", "Level", "Service", "Message", and the row table region name "Results".

### e2e

`e2e/tests/logs.spec.js` from main must pass with selector edits only. The design keeps every name it uses: the list "Logs, newest first" with one `listitem` per log, the `time` elements, the labels "Message contains" and "Attributes" (with its description), the buttons "Search" and "Load older logs", the status texts, the headings "Resource attributes", "The search did not work" and "Sign in". The expected edits all follow from the details moving out of the row:

- "search, expand and page logs": `expect(newest).toContainText("deployment.environment")` reads the detail panel (`#log-detail`).
- The two "above 2^53" tests: the `getByText` counts span the row and the detail panel, not the list item alone.
- "readable at 320 px": the two `body` matches are the row and the detail `<pre>`, so `bodies` is read from `main`. `measureRows` in `rows.js` is unchanged: the row button is the nearest element holding time, service and message.
- Two fixtures target the first Logs request: "a Logs search replaced by a newer one shows no stale error" and "a late Logs result after a newer search is ignored". They change `calls++ === 1` and `calls++ !== 1` to `0`, because the shell never searches before sign-in, so the first post-sign-in search is call 0 where on main it was call 1. No assertion changes.

New tests (ADR 0020) cover the scroll contract and the detail panel; see the criteria below.

### Affected surfaces

Hints for the architect: the Logs route (`src/routes/+page.svelte`, today an `EmptyPage`), new Logs components (form, row list, detail panel), `app.css` for the panel classes and the tokens the page adds (`--color-divider`, the severity colors, `--color-on-danger`, `--text-xs`, `--tracking-label`, `--dot-size`, `--radius-sm`, `--z-sticky`, `--opacity-stale`, `--duration-panel`, `--facets-w`, `--detail-w`, `--rows-columns`, `--panes-min-h`), `e2e/tests/logs.spec.js`, `e2e/tests/rows.js`, `e2e/playwright.config.js`. The Dashboards logs Panel reuses the row in its own story.

### UI acceptance criteria

At 1280 x 800 unless stated; CSS px, 0.5 px tolerance.

1. Desktop scroll: with 100 rows, `document.documentElement.scrollHeight <= innerHeight`; `.rows-scroll` computes `overflow-y: auto` and has `scrollHeight > clientHeight`; scrolling it to the end shows "Load older logs" while `.page-head` stays at y 12. The filter panel and the open detail panel compute `overflow-y: auto`. `<main>` computes `overflow-y: visible`.
2. Pressing "Load older logs" at the end of `.rows-scroll` gives 150 rows, does not reset `.rows-scroll.scrollTop` to 0, and leaves focus on the end note.
3. Phone scroll at 390 x 844 and 320 x 640: no element inside `<main>` has both a non-`visible` overflow and `scrollHeight > clientHeight`; the document scrolls; no horizontal page scroll.
4. At 1280 x 300 the form is 320 px tall and the document scrolls. The shell test "Navigating from a scrolled page opens the next page at the top" still passes.
5. Layout: toolbar at x 212, y 12, 44 tall; filter panel 200 wide; with a row open, the detail panel is 320 wide to the right of the row table; gaps 8. At 1100 px wide the open detail panel overlaps the row table's right edge and the row table keeps its width.
6. Rows at 1280: 24 px tall; time, level, service and message on one line; every message cell starts at the x of the "Message" column label; a FATAL badge fits its column.
7. Phone rows at 320 px with 100% and 200% text: the #301 criteria (16a in the old list) hold for `.log-row`.
8. A click, Enter or Space on a row sets `aria-expanded="true"` and the `--color-accent-subtle` background, opens the detail panel and focuses its heading. Close or Escape closes it and focuses the row. Pressing the open row again closes it. A new search closes it.
9. Detail: a 10 KB single-line body wraps in the `<pre>` with `scrollWidth <= clientWidth`; the three group headings show; an empty group shows "None".
10. Phone filter panel: closed by default; open on load with `?service=api`, summary "Filters (1 active)"; a bad attribute line opens it and focuses Attributes.
11. `logs.spec.js` passes with only the selector edits and the two fixture counters listed above, in Chromium and Firefox.
12. Keyboard only: the focus order above, a visible ring on every stop, and a focused row is never hidden under the sticky head.
13. Reduced motion: the detail panel appears with no animation.
14. `cargo test -p tinyobserve-telemetry-ui` passes: no `style=`, no `style:`, no `{@html}`, 305 KiB in total and 155 KiB on first load.

### Open questions

None blocking. Two choices follow the parity rule; the PO may revisit them later: rows keep one Tab stop each instead of the roving Up/Down focus that `design-system.md` first described, and the phone filter panel starts closed, where today's phone page shows Service, Min. severity and Message contains open.

## #549: severity counts in the filters

The Min. severity `<select>` becomes a group of native radio rows, one per choice, each showing how many logs it would match. The PO decided single-select (#470): a row is a radio choice and choosing it sets the minimum severity. Service counts (#550) and the histogram (#471) are not part of this section.

Job: when I narrow a search, I want to see how many logs each severity level holds before I choose it, so I can go straight to the warnings and errors instead of guessing.

### Budget

The Logs page is the first load, and the sprint has about 2.5 KiB of first-load room left, shared with #550 and #471. Target for this story: well under 1 KiB of added first-load JS and CSS, measured by `bundle_stays_within_budget`. The design spends it this way:

- No new component, no new token, no new live region, no icon.
- The seven `<option>` elements and their "… and above" texts go away, which pays for most of the new markup.
- The radio rows reuse the `.check` row from the Traces page ("Only traces with errors"). Move its two rules from `routes/traces/+page.svelte` to `app.css` unchanged, so the total stays the same and both pages share it.
- New CSS is four small rules on the Logs page: the fieldset reset, the row words' case, the legend and the count (see Tokens).
- Each row is built in one `{#each}` over the existing `SEVERITY_VALUES` list (export it from `logs.js`), with "Any" written once before the loop. The capital letter comes from CSS (`text-transform: capitalize`), not from a second list of words.

If the measured cost does not fit, stop and bring it back to the PO, as the issue says. Drop nothing from Accessibility to make it fit.

### Markup

```html
<fieldset class="severity" aria-describedby="severity-hint">  <!-- aria-describedby only while the hint shows -->
  <legend>Min. severity</legend>
  <label class="check"><input type="radio" name="severity" value="" /> Any <span class="count">2,199</span></label>
  <label class="check"><input type="radio" name="severity" value="trace" /> trace <span class="count">2,180</span></label>
  <label class="check"><input type="radio" name="severity" value="debug" /> debug <span class="count">2,180</span></label>
  <label class="check"><input type="radio" name="severity" value="info" /> info <span class="count">1,940</span></label>
  <label class="check"><input type="radio" name="severity" value="warn" /> warn <span class="count">212</span></label>
  <label class="check"><input type="radio" name="severity" value="error" /> error <span class="count">37</span></label>
  <label class="check"><input type="radio" name="severity" value="fatal" /> fatal <span class="count">0</span></label>
  <p class="hint" id="severity-hint">Counts stop after 50,000 logs or 32 MiB read, so they are minimums.</p>  <!-- only when partial or failed -->
</fieldset>
```

- `name="severity"`, values `""`, `trace`, `debug`, `info`, `warn`, `error`, `fatal`. These are the current `form.severity` values and URL values, so `bind:group={form.severity}` replaces `bind:value`. `readUrl`, `snapshot`, `encode` and `activeCount` do not change.
- "Any" stays its own row and stays first and checked by default. It is not the same as trace: "Any" sends no `min_severity` and also matches logs with severity number 0 (UNSET), which trace excludes. An absent or invalid `severity` in the URL checks "Any", as the select did.
- No `id` on the radios: the wrapping `<label>` names each one. The fieldset replaces `<div class="field">` in the same place, second in the filter panel.
- Keep one literal space between the value word and the count `<span>` so the accessible name reads "warn 212", not "warn212". In the flex row the space takes no room.
- Visible words are lowercase in the DOM and capitalised by CSS, so they show as Any, Trace, Debug, Info, Warn, Error, Fatal. The legend "Min. severity" says the rows mean "this level and above"; each count already includes the levels below the row, so the numbers shrink down the list.
- No severity dots and no FATAL badge in these rows. They are filter choices, not log levels on a row, and "Any" has no colour.

### Counts

- Each count is the number of logs matching every other filter (range, Message contains, Service, Attributes) at that level and above. "Any" is the total, UNSET included. The counts ignore the page's own Min. severity, so every row keeps its number after one is chosen.
- The counts request goes with each new search (Search, Enter, a radio change, Try again, a page load or Back/Forward), with the same start and end as that search, so a non-partial count equals what the row table finds. "Load older logs" does not request counts. A newer search replaces an older counts request like it replaces an older search, and a late counts response is ignored.
- The API must supply the "Any" total along with the six levels. How the server returns them (per level and summed in the page, or already summed) is the architect's choice. The display needs only the seven numbers and one partial flag.
- Format: `n.toLocaleString("en-US")`, the format every other page uses ("1,234"). Zero shows "0".
- Partial: when the server stopped at its read budget (50,000 rows or 32 MiB), every count shows as `≥ 1,234` (U+2265, a normal space, the number), and the hint under the rows reads "Counts stop after 50,000 logs or 32 MiB read, so they are minimums." The flag covers all rows at once, because the budget is shared.

### States

| State | Rows | Counts | Hint |
|---|---|---|---|
| Page load, counts not back yet | All seven, current choice checked, usable | Empty `<span>` | None |
| New search started | Usable; the choice stays | Cleared to empty at once, so a number that no longer matches the filters never shows | Cleared |
| Counts arrived | Usable | One number per row | None |
| Partial | Usable | `≥ n` on every row | "Counts stop after 50,000 logs or 32 MiB read, so they are minimums." |
| Counts failed or timed out (any non-2xx, network error) | Usable; choosing one still searches | Empty | "Counts are not available. The filter still works." |
| Search itself failed | Usable | Whatever the counts request returned, handled as above | As above |
| Disabled | Nothing is disabled, as on the rest of the page | | |

- No layout jump: the empty count `<span>` stays in the row, the row height is set by `.check` (`min-height: var(--control-h)`), and the value word is left aligned, so nothing moves when numbers appear. The hint appears below the last row and only pushes down the Attributes field, which is the cost of telling the reader why.
- Clearing on each new search means a radio click blanks and refills the counts with the same numbers. That is accepted: it needs no comparison code, and keeping old numbers while a different range or text is being counted would show wrong counts next to new rows.
- No spinner and no "…" placeholder: the status line already says "Searching…".
- A failed counts request never shows an error panel, never moves focus, and never changes the status line. Only the hint reports it. The one exception is a 401: the counts request uses the same request path as the search, so a 401 on it ends the Session like any request and shows sign-in.

### Interaction and keyboard

- Choosing a row runs a new search at once (`onchange`, the same path as Search: client-side checks, then the search with the whole form). This follows acceptance criterion 3, "a click on a severity row… the rows reload". It is a change from the `<select>`, which waited for Search. Text typed into other fields and not yet submitted goes with that search, as it would with Search.
- Keyboard: the group is one Tab stop, on the checked radio. Up/Down and Left/Right move the choice and each move starts a search; a newer search aborts the one before, as today. Space checks the focused radio. Focus stays on the radio during and after the search ("after a new search, focus stays where it was").
- If the search fails a client-side check (for example a bad Attributes line), focus moves to that field as it does after Search. The choice stays checked.
- Focus order in the panel: Service, the severity group, Attributes. The rest of "Keyboard and screen reader" in #462 is unchanged.
- Focus ring: the global `:focus-visible` outline on the radio itself. No row-level ring is added.
- The whole row is the target: the `<label>` is the panel's width and `--control-h` tall (28 px, 44 px with `pointer: coarse`).

### Screen reader

- The group is announced by its legend: "Min. severity, group". Each radio's name is its word and count, for example "warn 212, radio button, checked, 5 of 7". A partial count reads as "greater than or equal to 1,234" in common screen readers.
- The hint is the fieldset's description (`aria-describedby="severity-hint"` while the hint shows), so it is read when focus enters the group.
- No new live region. The status line stays the page's only `role="status"` and says nothing about counts. Counts change without being announced; a reader hears the new number when moving to a row. The rows reloading is already announced by the status line.

### Tokens

Reused unchanged: `.check` (moved to `app.css`: `display: flex; align-items: center; gap: var(--space-2); min-height: var(--control-h); font-size: var(--text-md)`, and `.check input`: `flex: none; width: 1.25rem; height: 1.25rem; margin: 0; padding: 0`), `.hint` (`--color-text-muted`, `--text-sm`), the global `accent-color: var(--color-accent)` for the checked radio, and `:focus-visible`.

New, scoped to the Logs page:

- `fieldset`: `display: grid; min-width: 0; margin: 0; padding: 0; border: 0`. The grid stacks rows with no gap.
- `fieldset label`: `text-transform: capitalize`. Only the row words change; the legend and hint keep their case, and the shared `.check` stays as it is for the Traces page.
- `legend`: `padding: 0; margin-block-end: var(--space-1); font-size: var(--text-sm); font-weight: var(--weight-medium)`. This matches the Service and Attributes labels (`.field label`), which are the other labels in this panel, so the panel has one label style. It is not the uppercase `.label`.
- `.count`: `margin-inline-start: auto; color: var(--color-text-muted); font: var(--text-sm) var(--font-mono)`. The count sits at the right edge of the row.

Contrast: the words use `--color-text` on `--color-panel`, and the counts and hint use `--color-text-muted` on `--color-panel`, the pair already used for every hint and the status line (at least 4.5:1 in both schemes, see design-system.md). The checked radio uses `--color-accent`, a UI component at least 3:1.

### Layout

Desktop, filter panel 200 px (176 px content):

```
Service
[api                 ]
Exact service.name. …
Min. severity
(•) Any          2,199
( ) Trace        2,180
( ) Debug        2,180
( ) Info         1,940
( ) Warn           212
( ) Error           37
( ) Fatal            0
Attributes
[                    ]
```

The widest row, `( ) Debug   ≥ 50,000`, is 20 + 8 + about 40 + 8 + about 62 px, well inside 176 px. No count can exceed the 50,000-row budget, so "50,000" is the widest number.

Phone, below 60rem: the same rows inside the existing Filters `<details>`, full width, 44 px tall each with `pointer: coarse`. The details opens on load when the URL sets `severity`, and "Filters (N active)" counts a chosen severity as 1, both as today. Nothing else changes.

At 200% text the rows grow taller; the word and count stay on one line up to 200% at 320 px (word plus count is under 140 px at 100%). If a row ever wraps, the count drops after the word; nothing is clipped.

### Copy

- Legend: "Min. severity".
- Rows: "Any", "Trace", "Debug", "Info", "Warn", "Error", "Fatal" (lowercase values in the DOM, capitalised by CSS).
- Count: "2,199"; partial "≥ 2,199".
- Partial hint: "Counts stop after 50,000 logs or 32 MiB read, so they are minimums."
- Failed hint: "Counts are not available. The filter still works."
- Gone: "Trace and above", "Debug and above", "Info and above", "Warn and above", "Error and above", "Fatal only".

### e2e

Edit `e2e/tests/logs-page.spec.js`: the check `field(page, "Min. severity")).toHaveValue("")` for `?severity=loud` becomes `page.getByRole("radio", { name: /^Any\b/ })` `toBeChecked()`. The test "a URL filter opens the phone panel…" keeps passing unchanged.

New tests, against seeded logs with a known mix of levels (each fails without this change):

1. Counts: with the seed's range, the group `getByRole("group", { name: "Min. severity" })` holds seven radios; each count equals the number of seeded logs at that level and above, and "Any" equals the total.
2. Counts ignore the choice: load `?severity=error`; every row still shows the same counts as with no severity, and "Error" is checked.
3. Click applies: click the "Warn" row; one search request carries `min_severity: "warn"`, the URL gains `severity=warn`, and the number of rows in "Logs, newest first" equals the count the Warn row showed. Focus is on the Warn radio.
4. Keyboard: Tab to the group lands on the checked radio; ArrowDown checks the next level and starts a search.
5. Other filters apply: with Message contains or Service set, the counts drop to the matching subset.
6. Partial: a route fixture answers the counts request with the partial flag; every count starts with "≥ " and the partial hint shows and is the group's description.
7. Failed: a route fixture fails the counts request with 500, and another aborts it; the rows show with empty counts, the failed hint shows, no error panel appears, the status line reads "Showing …", and clicking "Error" still searches with `min_severity: "error"`.
8. Phone at 390 x 844: with `?severity=warn`, the Filters panel is open and the Warn radio is checked and visible.

### Affected surfaces

Hints for the architect: `routes/+page.svelte` (the severity field and the counts request next to the search), `lib/logs.js` (export `SEVERITY_VALUES`, count formatting if shared), `app.css` (receives `.check` from the Traces page), `routes/traces/+page.svelte` (loses its `.check` rules), the query API counts endpoint and ADR 0039, `e2e/tests/logs-page.spec.js`, and the seed if it lacks a level mix.

### UI acceptance criteria

At 1280 x 800 unless stated.

1. The filter panel's second item is a `<fieldset>` with legend "Min. severity" and seven `type="radio"` inputs named `severity`, in the order Any, Trace, Debug, Info, Warn, Error, Fatal. No `<select id="severity">` remains.
2. With no `severity` in the URL, or an invalid one, "Any" is checked. With `?severity=warn`, "Warn" is checked.
3. Each row is a `<label class="check">`, at least `--control-h` tall (28 px; 44 px with `pointer: coarse`), the full panel width, with the radio on the left and the count right aligned in mono `--text-sm` `--color-text-muted`.
4. Counts use en-US grouping ("1,234"). Each equals the seeded logs at that level and above with the other filters applied; "Any" equals the total, UNSET included; counts do not change when only the severity choice changes.
5. Partial counts show "≥ " before every number and the partial hint shows; failed counts leave the counts empty and show the failed hint; neither shows an error panel or moves focus.
6. Before counts arrive and after a new search starts, the count spans are empty and no row changes height or x position when the numbers arrive (measure each row's bounding box before and after).
7. Choosing a row by click, arrow key or Space starts one search with that `min_severity`, writes `severity` to the URL, and leaves focus on the radio. A non-partial count equals the rows found for that level.
8. Each radio's accessible name is its word and count ("warn 212"); the group's name is "Min. severity"; the hint, when shown, is the group's description. The page still has exactly one `role="status"`.
9. Keyboard only: the group is one Tab stop between Service and Attributes, the focused radio shows the global focus ring, and arrow keys move the choice.
10. Phone at 390 x 844 and 320 x 640, 100% and 200% text: rows sit inside the Filters disclosure, no horizontal scroll, word and count never overlap or clip.
11. Light and dark schemes: words, counts and hint meet 4.5:1 on the panel; the checked radio meets 3:1.
12. `cargo test -p tinyobserve-telemetry-ui` passes: no `style=`, no `style:`, no `{@html}`, total at most 305 KiB and first load at most 155 KiB. The PR states the first-load bytes this story added; target under 1 KiB.

### Open questions

None blocking. For the PO to confirm: a click on a row searches at once (acceptance criterion 3 reads that way), which is a change from the `<select>`, which waited for Search. If the PO prefers Search to apply it, remove the `onchange` and criterion 7's "starts one search" becomes "after Search".

## #550: service counts in the filters

Under the Service text field, a group of radio rows lists the services that sent matching logs, each with its count, largest first. It reuses the #549 severity rows: the same `.check` row, `.count`, counts request, and partial and failed hints. Choosing a row sets the Service filter and searches; typing a name in the text field still works. The PO decided single-select (ADR 0039): rows are radio choices. Multi-select, attribute counts (#552) and the histogram (#471) are not part of this section.

Job: when I narrow a search, I want to see which services sent matching logs and how many, so I can pick the noisy one with one click instead of remembering and typing its exact name.

### Budget

The story may add at most 2,000 B (gzip, as `bundle_stays_within_budget` counts) to first load and 2,000 B to total JS and CSS. Estimates have run about 1.7 KB optimistic, so the design aims at about 700 B and spends it this way:

- No new component, no new token, no new live region, no icon and no new request: the services come in the same `POST /api/logs/counts` response as the severity counts.
- Reused from #549 unchanged: `.check` (in `app.css`), the `fieldset` and `legend` rules, `.count`, the `show()` formatter with its `≥ ` prefix, the `hint` text with its two sentences, the "clear on a new search, fill after the search settles" logic, and the fieldset `onchange` that submits the form (the same handler on the new fieldset).
- Removed: the `<datalist id="services">`, the `list="services"` attribute, the `names` set, the `services` state built from loaded rows, and the `names.add` in `toRow`. The rows replace the suggestions with better data (every matching service in the range, not only those in loaded rows). This pays for part of the new markup.
- New CSS: one rule for the scroll box, `flex: none` added to `.count`, one `overflow-wrap` rule, and the #549 `text-transform` rule narrowed to the severity fieldset (see Tokens).
- New copy: the legend, "Any service" and one note sentence.

If the measured cost does not fit, stop and bring it back to the PO. Drop nothing from Accessibility to make it fit.

### Markup

```html
<div class="field">
  <label for="service">Service</label>
  <input type="text" id="service" name="service" autocomplete="off" autocapitalize="off"
         spellcheck="false" aria-describedby="service-hint" />            <!-- no list=, no <datalist> -->
  <p class="hint" id="service-hint">Exact service.name. Leave empty for all services.</p>
</div>
<fieldset class="services" aria-describedby="services-more services-hint">  <!-- only the ids that show -->
  <legend>Services found</legend>
  <label class="check"><input type="radio" name="services" value="" /> Any service <span class="count">2,199</span></label>
  <div class="service-list">
    <label class="check"><input type="radio" name="services" value="api" /> api <span class="count">1,940</span></label>
    <label class="check"><input type="radio" name="services" value="worker" /> worker <span class="count">212</span></label>
    <!-- up to 100 rows, in the order the server sends -->
  </div>
  <p class="hint" id="services-more">More services sent logs than this list holds. Type a name above to filter by one.</p>  <!-- only with the "more" flag -->
  <p class="hint" id="services-hint">Counts stop after 50,000 logs or 32 MiB read, so they are minimums.</p>  <!-- only when partial or failed -->
</fieldset>
<fieldset class="severity" …>  <!-- #549, gains class="severity" -->
```

- One state, two controls: the text input (`bind:value`) and the radios (`bind:group`) both bind `form.service`. Choosing a row writes its name into the text field; typing a listed name checks its row; an empty field checks "Any service"; a name that is not listed checks no row. No code keeps them in step.
- The radios are named `services` so they do not share a name with the text input. The page builds the request body from `form`, so the name is never sent.
- "Any service" stays outside `.service-list`, so the reset is always visible. Its value is `""`, so it sends no `service`, like an empty text field.
- Rows come from the counts response in its order, keyed by name (`{#each … (name)}`), so a row that stays in the list keeps its DOM node and its focus when the counts refill.
- The service name shows as sent, with no `text-transform`: names are case sensitive and the filter is an exact match.
- Keep one literal space between the name and the count `<span>`, as in #549, so the accessible name reads "api 1,940".
- Logs with no `service.name` get no row. The search's `service` filter is an exact match and cannot select "absent", so a "(no service)" row could not filter. Those logs count in "Any service" only, so the rows can sum to less than "Any service". The row table still shows "(no service)".

### Counts

What the UI needs from `POST /api/logs/counts`, next to `severity` (the shape is the architect's choice):

| Need | Why |
|---|---|
| A total for "Any service": logs matching every filter except `service` (range, Message contains, Min. severity, Attributes), logs without `service.name` included | The "Any service" count |
| Up to 100 (`MAX_LOG_GROUPS`) `name` and `count` pairs, largest count first, ties by name ascending, no empty name | The rows, rendered in the order received; the page does not sort |
| A flag: more services matched than the pairs hold | The "not listed" note |
| The partial flag | The `≥ ` prefix and the partial hint |

- The service counts ignore the page's own Service filter and apply Min. severity. The severity counts (#549) ignore Min. severity and apply Service. Both come from the same request body, which the page sends unchanged.
- A non-partial row count equals the number of logs `/api/logs/search` returns with that `service` and the other filters, through every page (ADR 0039 invariant 4, extended to services).
- One partial flag covers both groups, because they share one read budget. If the architect returns one flag per group, each group reads its own flag; nothing else in this design changes.
- Format and partial display exactly as #549: `n.toLocaleString("en-US")`, partial `≥ 1,234`.
- A typed service that is not among the listed rows has no row and no count. The page does not request it separately.

### States

| State | "Any service" | Service rows | Hints |
|---|---|---|---|
| Page load, counts not back yet | Shown, empty count | None yet | None |
| New search started | Empty count | The last list stays: names kept, counts emptied | Cleared |
| Counts arrived | Total | Replaced by the new list, with counts | "More services…" when the flag is set |
| Partial | `≥ n` | `≥ n` on every row | Partial hint, and "More services…" when set |
| Counts failed or timed out | Empty count | The last list stays with empty counts (none on first load) | "Counts are not available. The filter still works." |
| No logs match | "Any service 0" | None | None |
| Typed service not listed | Checked only when the field is empty | No row checked | As above |
| Disabled | Nothing is disabled | | |

- Why the names stay during a search, when #549 blanks only counts: a click on a service row starts a search. If the list were removed, the focused radio would go with it and focus would fall to `<body>`. Keeping the keyed list keeps focus on the radio. The counts still blank, so no stale number shows next to new rows.
- When the new list arrives, rows can move, appear or go away. If the focused row goes away (its service sent no matching logs this time), the page does not move focus.
- As in #549: no spinner, no placeholder, no error panel, no focus move and no status-line change for counts. A 401 on the counts request ends the Session.

### Interaction and keyboard

- Choosing a row runs a new search at once through the fieldset `onchange` (`requestSubmit`), as for severity. The search sends `service` with the row's name, and the existing URL state writes `service=…`. Do not move the handler up to the panel: the text field's `change` event would then search on blur.
- Typing in the text field does not search; Enter or Search does, as today.
- Keyboard: the group is one Tab stop. With a row checked, Tab lands on it. With none checked (a typed name that is not listed), Tab lands on "Any service" and Shift+Tab on the last row (native radio behaviour). Up/Down and Left/Right move the choice and each move searches; a newer search aborts the older one, as for severity. Focus stays on the radio.
- The browser scrolls the focused radio into view inside `.service-list`, so arrow keys reach every row of a long list.
- Focus order in the filter panel: Service text field, the "Services found" group, the "Min. severity" group, Attributes.
- Focus ring: the global `:focus-visible` outline on the radio. `.service-list` has `padding-inline-start: var(--space-1)` so its overflow does not clip the ring's left side (`--focus-width` plus `--focus-offset`), and a matching negative margin so its rows line up with "Any service".
- The whole row is the target: `--control-h` tall (28 px, 44 px with `pointer: coarse`), the full list width.

### Long lists

- `.service-list` has `max-height: calc(10.5 * var(--control-h))` and `overflow-y: auto`: 294 px on desktop, 462 px with `pointer: coarse`. The half row at the bottom shows that the list scrolls. A homelab with ten services or fewer sees no scroll box.
- With 100 services, Min. severity and Attributes stay within reach: on desktop the filter panel scrolls as #462 says, and the service list takes only 294 px of it.
- On phones (below 60rem) this is the one exception to #462's "no panel has its own scroll". Without it, 100 rows of 44 px (4,400 px) inside the Filters disclosure would push Min. severity and Attributes far down the page. Touch scrolling passes to the page at the list's ends (browser default); no `overscroll-behavior` is set.
- The list holds at most 100 rows, so it needs no virtualisation.

### Screen reader

- The group is announced by its legend: "Services found, group". Each radio's name is its service name and count, for example "api 1,940, radio button, checked, 2 of 6". Partial counts read as "greater than or equal to".
- The fieldset's `aria-describedby` lists the ids of the note and hint that show, so both are read when focus enters the group. With neither, there is no `aria-describedby`.
- The text field keeps its label "Service" and its hint. No new live region; the status line stays the only `role="status"`.

### Tokens

Reused unchanged: `.check`, `.check input`, `.hint` (`--color-text-muted`, `--text-sm`), the #549 `fieldset` and `legend` rules, `accent-color`, `:focus-visible`.

Changed or new, scoped to the Logs page:

- `fieldset label { text-transform: capitalize }` becomes `.severity label { text-transform: capitalize }`, with `class="severity"` on the severity fieldset. Service names must keep their case.
- `.count` gains `flex: none`, so a long service name wraps and the count keeps its full width. The severity rows look the same.
- `.services label { overflow-wrap: anywhere }`: a 60-character name with no spaces wraps inside the 176 px panel instead of overflowing. The row grows taller.
- `.service-list { max-height: calc(10.5 * var(--control-h)); overflow-y: auto; padding-inline-start: var(--space-1); margin-inline-start: calc(-1 * var(--space-1)) }`.

Contrast as #549: names `--color-text` on `--color-panel`, counts and hints `--color-text-muted` on `--color-panel` (at least 4.5:1 in both schemes), checked radio `--color-accent` (at least 3:1).

### Layout

Desktop, filter panel 200 px (176 px content):

```
Service
[api                 ]
Exact service.name. …
Services found
( ) Any service  2,199
(•) api          1,940   ┐
( ) worker         212   │ .service-list, scrolls past 10.5 rows
( ) cron            37   ┘
More services sent…      only with the "more" flag
Min. severity
(•) Any          1,940
…
Attributes
```

The widest fixed row, `( ) Any service   ≥ 50,000`, is 20 + 8 + about 75 + 8 + about 62 px, inside 176 px. A long service name wraps under itself; the count stays right aligned.

Phone, below 60rem: the same group inside the Filters `<details>`, full width, 44 px rows, list capped at 462 px. The disclosure opens on load when the URL sets `service`, and "Filters (N active)" counts it as 1, both as today.

At 200% text the cap is in rem, so it grows with the text, and names wrap rather than clip.

### Copy

- Legend: "Services found".
- First row: "Any service".
- Rows: the `service.name` as sent.
- Count: "1,940"; partial "≥ 1,940".
- Not listed: "More services sent logs than this list holds. Type a name above to filter by one." It stays true whether the server keeps the 100 largest or the first 100 it meets.
- Partial and failed hints: as #549.
- Service field label and hint: unchanged ("Exact service.name. Leave empty for all services.").

### e2e

Edits to `e2e/tests/logs-page.spec.js`: the #549 helper `level` matches `/^any\b/i` across the page, which would also match "Any service". Scope it to the group: `levels(page).getByRole("radio", { name: … })`. The seed (`e2e/tests/seed.js`) gains a second service with fewer than 100 logs at several levels, so a click can be checked against one page of rows.

New tests, selecting by role, label or visible text only (ADR 0020):

1. Rows match the search (fails without the change, because the group does not exist): with an absolute range, `getByRole("group", { name: "Services found" })` holds "Any service" and one radio per seeded service. Each row's count equals the #549 oracle run with `service` set to its name. "Any service" equals the oracle without `service`. Counts never increase down the list.
2. Counts ignore the chosen service: load `?service=checkout`. The second service is still listed, every count equals the counts with no service, and "checkout" is checked.
3. A click applies: click the second service's row. Exactly one search carries `service` with its name, the URL gains `service=`, `getByLabel("Service", { exact: true })` has that name, the number of `listitem`s in "Logs, newest first" equals the row's count, and focus is on the radio.
4. "Any service" clears: from `?service=checkout`, click "Any service". The search body has no `service` key and the Service field is empty.
5. Keyboard: Tab from the Service field lands on the checked radio of "Services found". ArrowDown checks the next row and starts a search with that name.
6. Typing still works: type `e2e-no-such-service` and press Enter. The search carries it and no radio in "Services found" is checked. Typing `checkout` without Enter checks the "checkout" radio.
7. More than the list holds: a route fixture answers the counts request with 100 services and the "more" flag. "Services found" holds 101 radios but is less than 500 px tall; the note shows and is part of the group's description; typing a name that is not listed and pressing Enter searches with it.
8. Partial: a fixture sets the partial flag. Every service count starts with "≥ " and the partial hint is the group's description.
9. Failed: the counts request answers 500. Only "Any service" shows, with an empty count; the failed hint shows; no error panel appears; typing a service and pressing Enter still searches with it.
10. Phone at 390 x 844: with `?service=checkout`, the Filters panel is open and the "checkout" radio is checked and visible.

### Affected surfaces

Hints for the architect: `routes/+page.svelte` (the Service field loses the datalist and the `names` and `services` state built from rows; a new fieldset; the severity fieldset gains `class="severity"`; the CSS above), the counts endpoint and its domain type (a `services` key next to `severity`), ADR 0039 (amend it for the service grouping, or a new ADR if the shape needs a decision), `e2e/tests/logs-page.spec.js`, `e2e/tests/seed.js`.

### UI acceptance criteria

At 1280 x 800 unless stated.

1. In the filter panel, after the Service field and its hint, a `<fieldset>` with legend "Services found" holds a radio "Any service" and one radio per service from the counts response, in the response's order. The Service field has no `list` attribute and the page has no `<datalist>`.
2. Each row is a `<label class="check">`, at least `--control-h` tall, with the radio on the left, the name as sent (no case change), and the count right aligned in mono `--text-sm` `--color-text-muted`. The severity rows still show capitalised words.
3. Counts use en-US grouping. Each non-partial row count equals the logs the search finds for that service with the other filters; "Any service" equals the total without a service filter; counts do not change when only the service choice changes.
4. Choosing a row by click, arrow key or Space starts one search with that `service`, writes `service` to the URL, fills the Service field with the name and leaves focus on the radio. "Any service" sends no `service`.
5. Typing a listed name checks its row; typing a name that is not listed checks no row; Enter searches with the typed name in both cases.
6. During a new search the rows keep their names and their DOM nodes, and every count is empty. When counts arrive, the list is replaced.
7. With 100 rows, `.service-list` is at most 10.5 × `--control-h` tall, computes `overflow-y: auto` and has `scrollHeight > clientHeight`. The focus ring of a focused radio in the list is not clipped.
8. With the "more" flag, the note shows and is in the group's description. Partial and failed counts behave as #549 criterion 5, with the hint in this group's description.
9. Accessible names: the group is "Services found"; each radio is its name and count ("api 1,940"). The page has one `role="status"`.
10. Keyboard only: the group is one Tab stop between the Service field and the "Min. severity" group; arrow keys move the choice; every stop shows the focus ring.
11. Phone at 390 x 844 and 320 x 640, 100% and 200% text: the group sits in the Filters disclosure; a 60-character service name wraps, never overlaps its count and causes no horizontal scroll; the list caps at 10.5 rows.
12. Light and dark schemes: names, counts and hints meet 4.5:1; the checked radio meets 3:1.
13. `cargo test -p tinyobserve-telemetry-ui` passes. The PR states the first-load and total gzip bytes this story added; each is at most 2,000 B.

### Open questions

None blocking. Choices recorded for the PO to revisit:

- Logs without `service.name` get no row, because the search cannot filter on an absent service. They count only in "Any service".
- A typed service that is not among the listed rows shows no count. Making the server always include the chosen service would need an API rule; add it if operators ask.
- On phones the service list scrolls inside the Filters disclosure, the one exception to #462's phone scroll rule.

## #471: the histogram strip

A panel between the toolbar and the filters and rows shows one bar per Step with the count of matching logs, the error and fatal part stacked on top in the error colour. Its first line is a summary such as "2,199 logs · 37 errors". Pointing at a bar, or moving to it with the keyboard, shows its time span and counts in a tooltip: see Cursor and tooltip (#720). Dragging over bars selects a time range: see Drag to zoom (#551). It reuses the #549 counts request and its lifecycle; this section adds only what the strip needs.

Job: when something breaks, I want to see when matching logs and errors rose before I read a line, so I can find when the incident started.

### Budget

The story may add at most 2,604 B gzip to first load and 3,013 B to total JS and CSS. Past estimates ran 0.6 to 1.7 KB optimistic, so the design aims at about 700 B of first load:

- No new token, no new component, no lazy import (lazy loading costs about 1 KB of total to save a few hundred bytes of first load), no icon, no new live region, no axis. The tooltip has its own budget (#720).
- One `<section>`, one `<p>`, one `<div>` of bars, each bar at most two `<i>` elements in its column.
- CSS: five rules plus 16 one-line height classes (see Tokens).
- Copy: "Counting…", the summary words, and two sentences the page already has (see Copy).

If the measured cost does not fit, stop and bring it back to the PO. Drop nothing from Accessibility to make it fit.

### Markup

```html
<!-- in form.logs, between .page-head and .panes -->
<section class="panel strip" aria-labelledby="strip-summary">
  <p id="strip-summary">2,199 logs · 37 errors</p>
  <div class="bars">                                      <!-- role, name and value: see #720 -->
    <span><i class="uncounted"></i></span>                <!-- partial only: a bucket the read did not reach -->
    <span><i class="h3"><i class="h1"></i></i></span>     <!-- one per bucket, oldest first: the total, then its error part -->
    <span><i class="h16"><i class="h9"></i></i></span>
    <span><i class="h0"><i class="h0"></i></i></span>     <!-- a bucket with no logs -->
  </div>
</section>
```

- The region's accessible name is the summary, so the summary is the strip's accessible text (criterion 3). The bar area is a slider whose value is the text of one bar (#720). The bars themselves hold no text and are not in the accessibility tree.
- Each `<span>` is a bucket's column, the full height of the bar area. Its `<i>` is the bucket's whole bar. The inner `<i>` is the error and fatal part, at the top of the bar because it is the only child in block flow. Both take a class `h0` to `h16` from the same set.
- No `style=`, no `style:` and no `title` on the bars (ADR 0033 point 7, CSP). The class names are built in the template, so Svelte cannot see them: keep the height and `uncounted` rules from being dropped as unused (for example `.bars :global(.h3)`).

### Heights

The bar area is `--histogram-h` (64 px) tall, split into N = 16 steps of `--histogram-h / 16` (4 px, on the 4 px grid).

- `max` is the largest counted bucket total in the strip, and at least 1, so zero logs never divides by 0.
- Bar class: `h` + `Math.ceil(16 * total / max)`. Error class: `h` + `Math.ceil(16 * errors / max)`. Both use the same scale, so the error part is as tall as it would be as a bar of its own.
- `ceil` gives both guarantees with no extra code: a count of 0 is `h0` (nothing drawn), and any non-zero count is at least `h1` (4 px). The largest bucket is `h16`, the full area. Errors never exceed the total, so the error class never exceeds the bar class.
- Rounding up can make the error part the whole bar (2 logs with 1 error are both `h1`). That is accepted: a bucket with an error always shows red, and the summary carries the exact totals.

### Counts

What the UI needs from the counts response, next to `severity` and `services` (the shape is the architect's choice):

| Need | Why |
|---|---|
| The buckets of the request's range, oldest first, one entry per bucket, empty ones included, at most 60 | One bar each, in order |
| Per bucket: `total` (logs matching every filter of the page) and `errors` (the part with severity number 17 or more: ERROR and FATAL) | Bar and error heights |
| Per bucket: whether the read reached it (for example `null` for a bucket older than where the read stopped) | The uncounted mark |
| The sums of `total` and `errors` over the buckets, from the server or summed in the page, whichever costs fewer UI bytes | The summary |
| The existing `partial` flag | `≥ ` and the partial sentence |

- The strip applies every filter of the page, Min. severity and Service included, unlike the #549 and #550 groups, which each ignore their own filter. With Min. severity Error, the summary reads "37 logs · 37 errors".
- Bucket size: the smallest of 1 s, 5 s, 10 s, 30 s, 1 min, 5 min, 15 min, 30 min, 1 h, 3 h, 6 h, 12 h and 1 day that gives at most 60 buckets over the range. Buckets start at the range start, so Last 1 hour gives 60 one-minute buckets and 31 days gives 31 one-day buckets; the last bucket may be shorter. Every bucket is drawn the same width. The reply has no times: the page works out each bucket's span from the range it sent (#720).
- A non-partial summary agrees with #549 for the same filters: "logs" equals what the search returns through every page, and "errors" the same with `min_severity` `error` (ADR 0039 point 4).

### Partial

The read goes newest first and stops at the search budget (ADR 0039: 50,000 logs or 32 MiB), so a partial strip has counted only the newest part of the range.

- Buckets the read never reached are drawn as `.uncounted`: a full-height block in `--color-surface-strong`, with no error part. Without the mark, an uncounted hour would look like an hour with no logs, which is the wrong answer to "when did this start".
- The bucket where the read stopped is drawn as counted, from what was read. Newer buckets are exact. `max` takes counted buckets only.
- The summary gets `≥ ` on both numbers, then the partial sentence the facets already show: "≥ 50,000 logs · ≥ 37 errors. Counts stop after 50,000 logs or 32 MiB read, so they are minimums." The sentence is in the same `<p>`, so it is part of the accessible text (criterion 4).

### States

| State | Summary | Bars |
|---|---|---|
| Page load, counts not back yet | "Counting…" | None; the 64 px area stays, empty |
| New search started (Search, Enter, a facet change, Try again, page load, Back or Forward) | "Counting…" at once, as #549 clears its counts | Cleared at once, so no bar for other filters shows next to new rows |
| Counts back | "2,199 logs · 37 errors" | One per bucket |
| Partial | "≥ 50,000 logs · ≥ 37 errors. Counts stop after 50,000 logs or 32 MiB read, so they are minimums." | Counted buckets on the right (newer), `.uncounted` blocks on the left (older) |
| No logs match | "0 logs · 0 errors" | All `h0`: nothing drawn. The row table shows "No logs found" |
| Counts failed or timed out (any non-2xx, network error) | "Counts are not available." | None. The rows show as usual |
| Search itself failed | Whatever the counts request returned, as in #549 | As the counts |
| 401 on the counts request | Ends the Session and shows sign-in, as in #549 | |
| Load older logs, opening a row | Unchanged: no counts request | Unchanged |

- "Counting…" differs from #549's empty count spans on purpose: an empty summary over an empty area would look like a strip with no logs. It is not a live region and is not announced.
- No layout jump: the bar area keeps `--histogram-h` in every state and the summary always holds text. The strip grows only when the partial sentence wraps on a narrow screen.
- A failed counts request shows no error panel, moves no focus and leaves the status line alone.
- The bars have hover and focus states (#720) and a selected state (#551), and no disabled state: with no bars, the bar area is not a control.

### Layout

Desktop (60rem and up):

```
+------------------------------------------------------------------------+
| toolbar panel                                                    44+   |
+------------------------------------------------------------------------+
| 2,199 logs · 37 errors                                                 |  strip panel
|         ▂▂  ▃ ▂    ▂▂▃▅█▇▆▅▃▃▂▂▂▂ ...                                  |  bars, 64
+-------------+------------------------------------------+---------------+
| filters     | rows                                     | detail        |
```

- The strip spans the full form width, over the filters and the rows. It is a plain `.panel` (padding `--space-3`), about 116 px tall, so `.panes` keeps about 600 px at 1280 x 800.
- It needs no `flex` rule: a flex item with visible overflow never shrinks below its content, and `.panes` (`flex: 1 1 0`) takes the rest.
- At 1280 px, 60 bars over about 1,030 px of content are about 15 px wide with 2 px gaps.

Phone (below 60rem): normal flow, after the toolbar and before the Filters disclosure, full width. At 320 px the content is about 278 px, so 60 bars are about 2.7 px wide with 2 px gaps, still visible. At 200 % text, `--histogram-h` grows with the text and the summary wraps; nothing scrolls sideways.

### Tokens

Reused: `.panel`, `--histogram-h`, `--color-bar`, `--color-sev-error`, `--radius-sm`, `--color-text-muted`, `--text-md` (the body size), `--space-2`, and `--color-surface-strong` for the uncounted mark. No new token.

New, scoped to the Logs page:

- `.strip p`: `margin-block-end: var(--space-2); color: var(--color-text-muted)`.
- `.bars`: `display: flex; height: var(--histogram-h)`, and the column rules of #720. The system's 2 px histogram gap is a 1 px inline margin on each bar, so the columns touch.
- `.bars > span > i`: `flex: 1; margin-inline: 1px; overflow: hidden; background: var(--color-bar); border-radius: var(--radius-sm) var(--radius-sm) 0 0`. `overflow: hidden` rounds the error part's top corners with the bar's.
- `.bars i i`: `display: block; background: var(--color-sev-error)`.
- `.bars .uncounted`: `height: 100%; background: var(--color-surface-strong)`.
- `.bars .h1` to `.bars .h16`: `height: calc(k * var(--histogram-h) / 16)` for class `hk`. Absolute heights, not percentages, so the nested error part uses the same classes as the bar. `h0` needs no rule: an empty element is 0 px tall.

Contrast: the summary is `--color-text-muted` on `--color-panel` (5.84 light, 6.96 dark). Bars are `--color-bar` (3.42 light, 4.91 dark) and the error part `--color-sev-error` (3.91 light, 4.29 dark) on the panel, both at least 3:1. The uncounted block is decorative; the summary sentence carries its meaning. The error part differs from the bar by position (always on top) as well as colour, and the summary gives the error count in words.

### Screen reader and keyboard

- The strip is a region named by its summary: "2,199 logs · 37 errors, region". Bars are not in the accessibility tree.
- The bar area is one Tab stop, a slider named "Logs over time" (#720). No new live region. The status line stays the page's only `role="status"` and says nothing about the strip. A reader hears the new summary when moving to the strip.
- Focus order: toolbar, bar area, filter panel, rows. With no bars, Tab skips the bar area.

### Copy

- Waiting: "Counting…"
- Summary: "{logs} logs · {errors} errors", numbers with `toLocaleString("en-US")`, a normal space on each side of "·" (U+00B7). Exactly 1 reads "1 log" or "1 error". Partial numbers start with "≥ " as in #549: "≥ 50,000 logs · ≥ 37 errors".
- Partial sentence, after ". ": "Counts stop after 50,000 logs or 32 MiB read, so they are minimums." (the #549 hint, reused).
- Failed: "Counts are not available." (the first sentence of the #549 failed hint).

### e2e

Selection by role, label or visible text only (ADR 0020). The strip is `page.getByRole("region", { name: … })`. The bar area is the slider of #720. Single bars have no role and no text, so a test reaches them only through `evaluate` on that region (the count and bounding boxes of its descendants), never a CSS selector or class name. New tests in `e2e/tests/logs-page.spec.js`, each failing without the change:

1. Summary: with the seed's absolute range and no filters, the region's name is "{Any} logs · {Error} errors", the two numbers being the #549 "Any" and "Error" radio counts.
2. Filters apply: with `?severity=error`, the name is "{n} logs · {n} errors" with n the Error count; with a service row chosen, "logs" equals that row's count.
3. Bars hidden: the region's `ariaSnapshot()` holds only the summary paragraph and the slider.
4. Bucket count: Last 1 hour gives 60 bars; a Custom range of 31 days gives 31.
5. Heights: a route fixture answers with bucket totals 0, 1, 50, 100 and errors 0, 1, 0, 100. The bars measure 0, 4, 32 and 64 px; the second is red for its 4 px and the fourth for its 64 px.
6. Partial: a fixture sets `partial` and leaves the oldest buckets uncounted. The name starts with "≥ " and contains "Counts stop after 50,000 logs or 32 MiB read, so they are minimums."; the uncounted bars measure 64 px.
7. Failed: the counts request answers 500, and in a second run it is aborted. The name is "Counts are not available.", rows show, the status line reads "Showing …", and no error panel appears.
8. New search clears: park the second counts request (`park.js`). After the new search starts, the name is "Counting…" and the region holds no bars; after release, the new summary shows.
9. Zero logs: a Message contains text that matches nothing gives "0 logs · 0 errors" and "No logs found".
10. Layout: at 1280 x 800 the region is below the toolbar, above the Filters and Results boxes, and as wide as the toolbar. At 390 x 844 and 320 x 640, 100 % and 200 % text, it sits between the toolbar and the Filters disclosure with no horizontal page scroll.

### Affected surfaces

Hints for the architect: `routes/+page.svelte` (the strip between `.page-head` and `.panes`, its text from the existing `counts`, `countsFailed` and `show`, the CSS above), `lib/logs.js` if a helper is shared, the counts endpoint and its domain type (a bucket grouping in the same read, ADR 0039 point 2), an edit to ADR 0039 for the buckets, `e2e/tests/logs-page.spec.js`, and the seed if its errors are not spread over time.

### UI acceptance criteria

At 1280 x 800 unless stated.

1. A `<section>` named by its summary sits between the toolbar and the filters and rows; on phones it is in normal flow between the toolbar and the Filters disclosure.
2. The bar area is `--histogram-h` tall in every state, and its bars are not in the accessibility tree. It holds one bar per bucket, oldest on the left, with 2 px gaps, `--radius-sm` top corners, `--color-bar`, and the error part on top in `--color-sev-error`.
3. The bucket count follows the bucket rule: 60 for Last 1 hour, 31 for 31 days.
4. Bar and error heights are multiples of `--histogram-h / 16`. A zero count draws nothing, any non-zero count is at least one step, and the largest bucket fills the area.
5. The summary reads "N logs · M errors" with en-US grouping, "1 log" and "1 error" for exactly one, and applies every filter of the page.
6. Partial: both numbers start with "≥ ", the partial sentence follows in the same paragraph, and buckets the read did not reach show as full-height `--color-surface-strong` blocks.
7. Failed or timed out: "Counts are not available." and no bars; rows and status line as without the strip; no error panel and no focus move.
8. On a new search the summary reads "Counting…" and the bars clear at once. The strip's height does not change when counts arrive, unless the partial sentence wraps.
9. The page has exactly one `role="status"`; the strip has one Tab stop when it has bars, and none otherwise (#720).
10. Light and dark schemes: the summary meets 4.5:1, the bar and error colours meet 3:1 on the panel.
11. Phone at 390 x 844 and 320 x 640, 100 % and 200 % text: no horizontal scroll, and all 60 bars are visible.
12. `cargo test -p tinyobserve-telemetry-ui` passes: no `style=`, no `style:`, no `{@html}`, and the Logs route imports no uPlot. The PR states the first-load and total gzip bytes this story added; each is within the room above.

### Open questions

None blocking. For the PO, both left out of or added to the approved design for bytes or clarity:

- The strip has no time labels, so "when" is read from a bar's position across the range in the toolbar. Appending the existing range text ("between 13:03 and 14:03 today", the empty-state helper `between`) to the summary would cost an estimated 50 to 100 B. Resolved by #560 (see Time span), and per bar by #720 (see Cursor and tooltip).
- Buckets the read did not reach are marked with a grey block. If the PO prefers them empty, drop one rule and the `null` handling; the summary still says partial.

### Time span (#560)

The summary ends with the span the bars cover, after a third " · ": "2,199 logs · 37 errors · 14:03–15:03". No labels under the bars.

- Format: each end is `rowTime(date)` in its narrow form with the seconds and milliseconds cut (`.slice(0, -7)`), joined by an en dash (U+2013) with no spaces. One fixed form at every width: on wide screens the span does not take the rows' `YYYY-MM-DD` prefix.
- Ends: the range start and end the counts request covered (ADR 0039 point 8), never the first and last log. Times are local, like the rows.
- Precision: minutes, cut, not rounded. Last 1 hour started at 14:03:27 reads "14:03–15:03". An error of under a minute at each end is accepted: it matches `between()` in the empty state, and Last 1 hour already draws one-minute bars.
- Date: an end shows `MM-DD ` when its day is not today, as the rows do. When the start shows its date, the end shows its date too, even when the end is today, so "12-03 15:03–12-10 15:03" never reads as zero-length.
- Partial: the span is still the whole range, grey buckets included. It ends the counts part, before ". " and the partial sentence.
- "Counting…" and "Counts are not available." are unchanged and have no span.
- Examples, today being 12-10: "2,199 logs · 37 errors · 14:03–15:03"; "412 logs · 3 errors · 12-09 23:30–12-10 00:30"; "88,120 logs · 950 errors · 12-03 15:03–12-10 15:03" (Last 7 days); "≥ 50,000 logs · ≥ 412 errors · 12-03 15:03–12-10 15:03. Counts stop after 50,000 logs or 32 MiB read, so they are minimums."

### Cursor and tooltip (#720)

Pointing at a bar, tapping it, or moving to it with the keyboard frames the bar and shows a tooltip with the time span it covers, its logs and its errors. The bar area is one control with one Tab stop. The summary line keeps its text.

Job: when I see a burst on the chart, I want to read its time and size from the bar, so I can tell when it happened and how big it was without changing the time range.

#### Flow

1. Point at a column, tap it, or press Tab until the chart has focus.
2. The column gets a frame and the tooltip shows above it.
3. Move to another column with the pointer, a tap or the keys: the frame and the tooltip follow.
4. Leave the chart, press Escape or start a search: both disappear.

With no bars ("Counting…", "Counts are not available."), nothing shows and Tab skips the chart.

#### Budget

The limits are 155 KiB (158,720 B) for the first load and 305 KiB (312,320 B) in total. Before this story the bundle was 153,374 B and 306,565 B. This story used 2,750 B of the first load and 2,760 B of the total, which leaves 2,596 B and 2,995 B for #551.

- No new token, no new shared component, no icon, no new live region, no position arithmetic in script.
- Reused: `show` and `word` for the counts, `rowTime` for the times.

#### Markup

```html
<div class="bars" role="slider" tabindex="0" aria-label="Logs over time"
     aria-valuemax="30" aria-valuenow="30" aria-valuetext="12-29 02:10–02:46 · 412 logs · 3 errors">
  <span><i class="h3"><i class="h1"></i></i></span>          <!-- one column per Step, oldest first -->
  <span class="on">
    <i class="h16"><i class="h1"></i></i>
    <span class="tip end" aria-hidden="true">12-29 02:10–02:46 · 412 logs · 3 errors</span>
  </span>
</div>
```

- A column is the full height of the bar area and holds the bar. Columns touch: the 2 px between two bars is a 1 px inline margin on each bar, inside its column. So every point of the bar area belongs to one column, and the pointer never falls in a gap.
- The tooltip exists only while it shows, as a child of its column. Its place then follows from the column, with no measuring of the bar and no `style=`.
- With no bars, the element has no role, no name and no `aria-value*` attributes, and has `tabindex="-1"`.

#### Placement

The tooltip sits directly above the column, on top of the bar area (`bottom: 100%`), so it cannot cover its own bar or any other bar, whatever the bar's height or width. It covers part of the summary line while it shows.

Horizontally, a class picks one of three alignments. For column `i` of `n`, counted from 0:

| Class | When | Alignment |
|---|---|---|
| none | `3 * i < n` | Starts at the column's left edge |
| `end` | otherwise, `3 * (i + 1) > 2 * n` | Ends at the column's right edge |
| `mid` | otherwise | Centred on the column (`left: 50%; translate: -50%`) |

- Each alignment has at least two thirds of the bar area's width to use, so `max-width: 66cqi`, with `container-type: inline-size` on `.bars`, keeps the tooltip inside the strip at every width and for every number of bars, 1 included.
- When the bar area is at most `10rem` wide (a 320 px screen at 200 % text), the tooltip takes the full width of the bar area for every column, and the three alignments do not apply. At two thirds, the longest text takes 8 lines and is taller than the room above or below a chart in the middle of a 640 px high window. The frame still marks the bar. A `rem` in a container query follows the root's computed font size, so the rule also applies when only the text is enlarged; a `rem` in a media query would not.
- Room at 320 px: the bar area is about 278 px wide at 100 % text, so the tooltip is at most about 183 px and the normal text takes two lines. At 200 % text the area and the tooltip are about 238 px wide, about 204 px of it for text, and the longest text should take 4 to 6 lines. The longest part that cannot wrap, `23:59:30–`, needs about 120 px in a wide fallback font, so it fits. Lines break at spaces and after the en dash.
- At 100 % text, a tooltip of one line at desktop width, or two lines at 320 px, does not reach the toolbar controls. At 200 % text on a phone it can cover the bottom of the toolbar while it shows.
- If the document is scrolled so far that the tooltip's top would be above the window, it goes directly below the bar area instead (class `below`: `top: 100%; bottom: auto`). The check is its own `getBoundingClientRect().top < 0`, made when the tooltip is inserted and again on window scroll and resize while it shows.

Placing it beside the bar was rejected: it would hide the neighbouring bars, and a range of 1 or 3 Steps leaves no room beside a bar that fills the strip or its middle third.

#### Text

`{span} · {logs} · {errors}`, one string for the tooltip and `aria-valuetext`. A separator is " · " (U+00B7) with a normal space on each side.

Span:

- The bar covers from `range start + i * Step` to the start of the next bar, and never past the range end, so a short last bar ends at the range end. The range is the one the counts request sent. The Step is the smallest one in the list of ADR 0039 point 8 that gives at most 60 bars.
- Each time has the summary's form, `MM-DD HH:MM`, local, cut and not rounded, joined by an en dash (U+2013) with no spaces.
- The start always has its date, today included. The end has its date only when its local day differs from the start's. The summary differs on both points and does not change.
- Seconds (`HH:MM:SS`) show on both ends when this bar covers less than one minute. The test is on the bar, not the Step, so a 30-second last bar on a chart of one-minute bars never reads as zero-length.

Counts use `show` and `word` as the summary does: en-US thousands separators, "1 log" and "1 error" for exactly 1. When the reply is partial, both numbers of every counted bar start with "≥ ", 0 included. A bar the read did not reach says "not counted" in place of both counts.

| Case | Text |
|---|---|
| Normal | `12-29 02:10–02:46 · 412 logs · 3 errors` |
| No logs | `12-29 02:10–02:46 · 0 logs · 0 errors` |
| Exactly one | `12-29 02:10–02:46 · 1 log · 1 error` |
| Thousands | `12-29 02:10–02:46 · 12,345 logs · 1,234 errors` |
| Partial, counted | `12-29 02:10–02:46 · ≥ 412 logs · ≥ 3 errors` |
| Partial, counted, none found | `12-29 02:10–02:46 · ≥ 0 logs · ≥ 0 errors` |
| Partial, not reached | `12-29 02:10–02:46 · not counted` |
| Bar under one minute | `12-29 14:03:00–14:03:30 · 412 logs · 3 errors` |
| Across midnight | `12-28 23:45–12-29 00:15 · 412 logs · 3 errors` |
| Ends at midnight | `12-28 23:00–12-29 00:00 · 412 logs · 3 errors` |
| Under one minute, across midnight | `12-28 23:59:30–12-29 00:00:00 · 412 logs · 3 errors` |
| One-day bar | `12-28 15:03–12-29 15:03 · 412 logs · 3 errors` |
| Short last bar under one minute | `12-29 14:59:00–14:59:30 · 412 logs · 3 errors` |

The 36-minute span is a short last bar: a Custom range from 12-27 20:10 to 12-29 02:46 has 31 one-hour Steps, and the last one starts at 02:10.

Accepted limits: a last bar under one second, possible only when the URL holds milliseconds, can show the same second twice, and a bar across a clock change shows local times that do not differ by the Step.

#### Highlight

The column gets a 1 px frame over its full 64 px height: `outline: var(--border-width) solid var(--color-text); outline-offset: calc(-1 * var(--border-width))`. The bar keeps its colours.

- It looks the same on a full bar, a short bar, an empty column, a grey uncounted block and a red error part, because it marks the column. The outline paints over the bar, and its sides lie in the 1 px margins, so it does not hide a bar 2 px wide.
- Contrast: 15.66 light and 13.45 dark against the panel, 13.13 and 10.68 against an uncounted block. Against `--color-bar` in dark it is about 2.7, but the frame's sides always touch the panel or an uncounted block, which is what makes it visible.
- Forced colours: the system draws its own colours and removes shadows and fills, and keeps outlines and borders. The frame and the tooltip's border and text stay visible with no extra rule. The bars' fills are lost there, as before.
- No transition on the frame or the tooltip.

#### Pointer and touch

- `mouseenter` on a column shows its tooltip. `mouseleave` on the bar area hides it. The tooltip belongs to its column, and nothing separates the two, so the pointer can move onto it and it stays (WCAG 1.4.13, hoverable), though crossing another column on the way shows that column's tooltip. It stays until one of the events under Hiding (persistent).
- A press of the main button on a column shows its tooltip, also after Escape hid it. It can start a drag (#551).
- While the chart has keyboard focus (`:focus-visible`), the tooltip ignores the pointer (`pointer-events: none`), so a pointer at rest above the bars does not take the tooltip from the keys.
- Touch: a tap sends the same mouse events, so it shows the tooltip of the tapped column. A tap elsewhere hides it. A scroll that starts on the chart sends no mouse events and shows nothing. Use mouse events, not pointer events: `pointerleave` fires when the finger lifts and would hide the tooltip at once.
- A click with no drag changes nothing else. It gives the chart focus, as a click on any focusable element does, with no focus ring.
- The chart is one 64 px tall target that selects by position, so the target size rule applies to the chart and not to a column.

Hiding, for both the frame and the tooltip, when no selection is open (#551 says what happens during one):

| Event | Result |
|---|---|
| The pointer leaves the bar area | Hidden, also when the chart has focus |
| Escape, wherever focus is | Hidden. Focus does not move. The listener is on the window, because the pointer can show a tooltip while focus is elsewhere. The default action is not prevented, so Escape in a field or in the detail panel still does its own work |
| The chart loses focus | Hidden |
| A new search starts | Hidden at once, with the bars, and the keyboard position is forgotten |

After Escape, the tooltip returns when the pointer enters another column, on a press, or when a key moves the position. When new bars appear under a pointer that did not move, the browser may show the tooltip of the new bar.

#### Keyboard

| Key | Result |
|---|---|
| Tab, Shift+Tab | The chart takes focus once, between Search and the filters. Next press leaves it |
| Left, Right | One bar older, one bar newer. Stops at the first and last bar |
| Home, End | First (oldest) bar, last (newest) bar |
| Escape | Hides the tooltip and the frame, keeps focus and the position |
| Shift with Left, Right, Home or End; Enter | Selects bars and zooms: see Drag to zoom (#551) |

- Focus shows the tooltip at once: on the bar that already shows it (a click), else on the bar where the keyboard was last, else on the last bar. The last bar is the newest, as the first row is, and a partial read always counts it.
- An arrow starts from the bar that shows the tooltip, else from the last keyboard position.
- Left, Right, Home and End prevent the default scroll, also at the ends. Up, Down, Page Up, Page Down and Space keep theirs. With Ctrl, Alt or Meta held, the chart handles no key, so Alt+Left still goes back.
- Focus shows the global focus ring around the bar area. With `:focus-visible`, a mouse click shows none.
- When a new search clears the bars while the chart has focus, `tabindex` goes from 0 to -1. Focus stays on the element, is never lost to the page, and Tab goes on from there. When the counts return the chart is a Tab stop again; the tooltip stays hidden until the next key.
- With no bars, the handlers do nothing.

#### Screen reader

- The chart is `role="slider"` with the name "Logs over time". `aria-valuenow` is the bar's position from 0, `aria-valuemax` the last position, and `aria-valuemin` keeps its default 0. `aria-valuetext` is the tooltip text of the bar at that position. A keyboard selection has its own text (#551).
- On focus a reader says the name, the role and the text. On each move NVDA, JAWS and VoiceOver read the new `aria-valuetext`, because they announce value changes of the focused slider.
- The three `aria-value*` attributes follow the keyboard position and never the hovered bar, so moving the pointer announces nothing, even when the chart has focus.
- The children of a slider are not exposed, and the tooltip is `aria-hidden="true"` as well, so its text is not read twice. The bars stay out of the accessibility tree.
- No live region. The status line stays the page's only `role="status"`.
- The region keeps its name, the summary.

Rejected: a listbox with `aria-activedescendant` needs an ID and a name on each of 60 options and adds "1 of 60" to each reading. `role="img"` or `role="application"` with a live region would be a second live region, can queue a message for each key repeat, and gives a control no value.

#### Tokens

All reused. In `+page.svelte`:

- `.bars`: `display: flex; height: var(--histogram-h); position: relative; z-index: var(--z-overlay); container-type: inline-size`. The `z-index` is here, not on the tooltip, because containment can make the bar area its own stacking context.
- `.bars > span` (column): `position: relative; display: flex; flex: 1; align-items: flex-end`.
- `.bars > span > i` (bar): the #471 bar rule, plus `margin-inline: 1px`.
- `.on`: the frame above.
- `.tip`: `position: absolute; bottom: 100%; left: 0; width: max-content; max-width: 66cqi; padding: var(--space-1) var(--space-2); border: var(--border-width) solid var(--color-border); border-radius: var(--radius); background: var(--color-panel); box-shadow: var(--shadow-overlay); font-size: var(--text-sm); line-height: var(--leading-tight)`. The text is `--color-text` on `--color-panel` (15.66 light, 13.45 dark).
- `.end`: `right: 0; left: auto`. `.mid`: `left: 50%; translate: -50%`. `.below`: `top: 100%; bottom: auto`.
- After `.end` and `.mid`, which have the same specificity: `@container (max-width: 10rem) { .bars > span { position: static; } .tip { inset-inline: 0; width: auto; max-width: none; translate: none; } }`. A static column makes `.bars` the tooltip's containing block. The rule does not set `top` or `bottom`, so `.below` still works.

#### Affected surfaces

Hints for the architect: `routes/+page.svelte` (strip markup and CSS, `run` clears the state where it clears `counts`, `count` keeps the range it sent), `lib/logs.js` (a function that gives a bar's span), a Svelte `{@attach}` on the tooltip for the `below` check. The API does not change. ADR 0039 states the Step list that the page now uses too.

Two states are needed: the bar shown (pointer or keyboard, or none) and the keyboard position. #551 adds two.

#### e2e

In `e2e/tests/logs-page.spec.js`. The chart is `page.getByRole("slider", { name: "Logs over time" })` and the tooltip is `page.getByText("…", { exact: true })`. Point at bar `i` with the mouse at `(i + 0.5) / n` of the slider's bounding box. Text tests use the timezone UTC, a fixed clock, and a counts fixture with one entry per Step of the range, or the spans do not match the range.

1. Pointer: over a full, a short and an empty bar, near the top of the column, the exact text shows. Between two bars a tooltip still shows. Moving off the chart hides it.
2. Text: each row of the table above, from fixtures and Custom ranges, including the short last bar and the bars under one minute.
3. Partial: a counted bar shows "≥ " on both numbers, an unreached one shows "not counted" and no 0.
4. Placement: for the first, middle and last bar, at 1280 x 800 and at 320 x 640 with 100 % and 200 % text, the tooltip's box is inside the window and above the slider's box, and the page has no horizontal scroll. Also with a 1-second range (1 bar) and a 3-second range (3 bars), and at 320 px with the slider scrolled to the top of the window, where the tooltip is below it. At 320 x 640 and 200 % text, use the longest text (`12-28 23:59:30–12-29 00:00:00 · ≥ 12,345 logs · ≥ 1,234 errors`) on the first, middle and last bar with the slider centred in the window: the tooltip's box is inside the window, does not overlap the slider's box, and is as wide as the slider.
5. Escape with focus in Message contains hides a tooltip shown by the pointer. Escape on the chart hides it and keeps focus; the next arrow moves on from the same bar.
6. New search: park the second counts request (`park.js`). The tooltip goes at once, the slider is gone while "Counting…" shows, and the slider returns with the counts.
7. Keyboard: Tab from Search focuses the slider and shows the last bar; the next Tab leaves it. Left, Right, Home and End move and stop at the ends, and the page does not scroll. Alt+Left goes back.
8. Screen reader: after each key, `aria-valuetext` equals the tooltip text. After pointer moves, `aria-valuetext` is unchanged. The page has one `role="status"`.
9. Touch (a context with `hasTouch`): a tap shows the tooltip and a tap on the summary hides it.
10. Failed counts: no slider, and Tab from Search goes to the filters.

Existing tests to change: the `bars` helper reads each column's first child, and "the bars are hidden from the accessibility tree" expects the summary paragraph and one slider, with no bar and no tooltip text besides the slider's value.

#### UI acceptance criteria

At 1280 x 800 unless stated.

1. Every point of the bar area, gaps and empty columns included, shows one frame and one tooltip, with no flicker while the pointer crosses the chart.
2. The text matches the table for each case. The summary line is unchanged.
3. The tooltip is above the bar area, covers no bar, and is fully inside the window for the first, middle and last bar, at 1280 px and 320 px, at 100 % and 200 % text, the longest text included. When there is no room above, it is below. At 320 px and 200 % text it is as wide as the bar area.
4. The frame is visible on a full, short, empty, uncounted and red bar, in light and dark, and with forced colours.
5. Leaving the chart, Escape, losing focus and a new search each hide both. The pointer can move onto the tooltip without hiding it.
6. The chart is one Tab stop with a visible ring. The keys behave as in the table, and the page does not scroll on the four handled keys.
7. With no selection, the slider's value text equals the tooltip on every keyboard move. It never follows the pointer. The page has exactly one `role="status"`.
8. A tap shows the tooltip; scrolling from the chart does not.
9. While "Counting…" and after a failure there is no slider and no Tab stop, and focus that was on the chart is not lost.
10. `cargo test -p tinyobserve-telemetry-ui` passes with the 155 KiB and 305 KiB limits, and the PR states the bytes this story added.
11. By hand, with NVDA or another available screen reader: each arrow press reads the tooltip text once.

### Drag to zoom (#551)

Dragging over the bars, or pressing Shift with the arrow keys, selects a run of bars. Releasing the button, or Enter, searches that time range as a Custom range. The browser's Back button returns to the previous range. This section adds to "Cursor and tooltip (#720)": what it does not mention works as there.

Job: when I see a burst on the chart, I want to select it, so I can read its logs without typing times.

#### Flow

1. Press on a bar and drag, or focus the chart and press Shift with an arrow key.
2. A line under the bars marks the selection. The tooltip shows its time span, logs and errors.
3. Release, or press Enter. The selection and the tooltip go, Time range becomes Custom with From and To filled in, and the chart and rows reload.
4. Back returns to the previous range and its filters. Forward zooms in again.

Exits: Escape drops the selection. A click with no drag changes no range. The selection table below lists the rest.

#### Budget

A prototype with nearly all the behaviour measured +1,326 B on the first load and +1,325 B in total. The room is 2,596 B and 2,995 B. The target is at most 1,700 B on each, which covers the line, the reading and the fixes to the prototype, and leaves at least 896 B and 1,295 B. The limits do not change. No new token, component, icon, button or live region.

#### Selection

A selection has a fixed end, where it started, and a moving end. It covers every bar from one to the other, both included, in either direction. The tooltip and the 1 px frame are on the moving end.

A selection is either a pointer selection, while the main button is down, or a keyboard selection. The page must keep "the button is down" apart from the fixed end. Without that, a mouse move with no button drops a keyboard selection.

Pointer:

- A press of the main button starts a selection at the bar under the pointer. While the button is down, the moving end is the bar under the pointer.
- Only the horizontal position counts, for the press and for each move: `floor((x - left) / width * n)`, limited to the first and last bar, with the bar area's box read at each event. So a drag above, below or beside the chart keeps working and stops at the chart's edge. The tooltip is a child of its column, so a press on it must also use the position. Otherwise the selection would start at the tooltip's bar and jump at the first move.
- A release zooms when the selection has two bars or more, with the moving end at the release's own position, not the last move's. On one bar it is a click: no zoom, and the tooltip stays only when the pointer is over the chart or its tooltip.
- `user-select: none` on `.bars` stops text selection. Do not use `preventDefault` on the press, because a click must still focus the chart. A press on the tooltip is the exception: it replaces the tooltip, so the page prevents the default and focuses the chart itself.
- `cursor: crosshair` on the columns is the only hint that dragging works.
- Touch does not select. A tap shows the tooltip.

Keyboard, with focus on the chart:

| Key | No selection | Selection open |
|---|---|---|
| Shift with Left, Right, Home or End | Starts at the bar an arrow would start from (#720), then moves the other end as the key does | Moves the moving end, which grows or shrinks the selection |
| Left, Right, Home, End | As #720 | Drops the selection and moves one bar, or to the end, from the moving end |
| Enter | Nothing | Zooms, one bar included |
| Escape | As #720 | Drops the selection and hides the tooltip. Focus and the position (the moving end) stay |

- A selection shrunk back to one bar is still a selection. Shift+Right on the last bar, or Shift+Left on the first, selects that bar alone.
- With Ctrl, Alt or Meta held, the chart handles no key, Enter included.

#### While a selection is open

"Dropped" means that the selection ends, the time range does not change, and a later release does nothing.

| Event | Pointer selection | Keyboard selection |
|---|---|---|
| Window scroll | Stays. The tooltip checks its room again (above or below) | Same |
| Window resize | Stays on the same bars, and the next move uses the new width. The tooltip checks its room again | Stays on the same bars. The tooltip checks its room again |
| A new search starts | Dropped with the bars, tooltip hidden | Same |
| The chart loses focus | Dropped, tooltip hidden | Same |
| The window loses focus | Dropped, tooltip hidden, because the chart loses focus. When the window is back, the focused chart shows the tooltip of one bar | Same |
| The pointer leaves the chart | Stays and follows the horizontal position | Stays, and so does its tooltip |
| The pointer leaves the window | Same, for as long as the browser reports moves | Stays |
| Button released outside the chart or window | Two bars or more: zooms. One bar: no zoom, tooltip hidden | Nothing |
| A release that never arrives | Stays until the next mouse move with the main button up, which drops it and hides the tooltip. The tooltip returns when the pointer enters another column. A new press starts again | Does not apply |
| Another mouse button | Ignored, both press and release. If its menu takes the main release, the row above applies | Ignored |
| Hover over a bar | Is the drag | Ignored: the selection and tooltip do not move |
| Main button pressed on the chart | Does not happen, except after a lost release: starts again | Dropped, and a pointer selection starts. With no drag, the pressed bar's tooltip shows |
| Main button pressed elsewhere | As above | Dropped, because the chart loses focus |
| A counts reply arrives | Changes nothing. New counts follow a new search, which has already dropped the selection. A late reply to an older search is ignored | Same |
| Back or Forward | Dropped when the page loads the other URL. Leaving the page ends it too | Same |
| Escape, wherever focus is | Dropped, tooltip hidden. The release does nothing. Until then the pointer only shows tooltips, as in a hover | Dropped, tooltip hidden |
| Arrows, Home, End, Enter, with or without Shift | Ignored by the chart | See the keyboard table |
| Tab | Dropped, because the chart loses focus | Same |
| Load older logs settles, in success or failure | Stays. A failure does not move focus to "Try again" | Same |

A press while the chart has no bars starts nothing, even if the counts arrive before the release.

#### Zoom

- From is the start of the first selected bar, floored to the second. To is the end of the last one, ceiled to the second. The range only widens, so no log of the selected bars is lost, except in the limits below.
- The other filters are those of the search the chart counts, which are the URL's. After a search that failed while its counts came back, the URL still has the older filters: use those of the counts. Typed but unsubmitted edits are dropped, as with Back.
- The zoom adds one history entry and keeps focus and scroll: `goto(url, { reset: false })`. The page then loads that URL as it loads any URL, so From and To show the new range.
- A zoom to the Custom range already shown does nothing: no request and no history entry. The pointer selection ends as after a click. The keyboard selection stays open.
- Selecting every bar of a relative range such as Last 1 hour does zoom: the range becomes Custom and stops following the clock. Back to a relative range searches it again up to now.
- From Enter or the release until the counts return, the chart is "Counting…" and not a slider, as for any search. Focus stays on it. Then no tooltip shows until a key, and the position is the last bar again. As in #720, the browser may show the tooltip of a bar that appears under a resting pointer.

Example: Last 1 hour searched at 15:03:45.250 starts at 14:03:45.250. Bars 10 to 12 cover 14:13:45.250 to 14:16:45.250. The zoom asks for 14:13:45 to 14:16:46.

Accepted limits:

- From and To are local times with no offset, so a time in the repeated hour of a clock change reads as its first pass. From can then start up to an hour early. To moves on until it reads back at or after the real end, up to an hour late. Both only widen.
- The server refuses more than 31 days. When widening a whole 31-day range would pass that, From moves up to keep 31 days. This drops less than one second at the oldest edge, or up to an hour if either end is in the repeated hour.

#### Marking

Each selected column gets a 2 px line directly under the bar area:

`.sel { border-block-end: var(--chart-line) solid var(--color-text); margin-block-end: calc(-1 * var(--chart-line)); }`

- The columns touch, so the lines join into one. The negative margin keeps the 64 px for the bar, so no bar moves and the panel keeps its height.
- The line never touches a bar, so it is the same under a full, short, empty, uncounted or red bar. Contrast with the panel is 15.66 light and 13.45 dark.
- It differs from the frame of #720 by place and shape: a line under each selected bar, against a box around one bar. The moving end has both.
- Forced colours keep borders, so the line stays with no extra rule.
- With keyboard focus, the focus ring runs directly under the line (3.61 light and 3.47 dark between them). With forced colours the two can have the same colour, and the selected part then shows as a thicker edge.
- A pointer selection of one bar has no line, because releasing would not zoom. A keyboard selection of one bar has it, because Enter would. So the line always means "this will zoom".
- No transition.

Rejected: a `--color-surface-strong` background has 1.19 contrast with the panel in light and 1.26 in dark, and looks like an uncounted bar. A frame on every selected bar looks like the one-bar frame and is heavy on bars 2.7 px wide. An inset shadow is lost with forced colours.

#### Tooltip placement

The tooltip is a child of the moving end's column, and the three alignments, the narrow rule and the `below` check of #720 apply to that column. The width limit does not depend on the number of selected bars, so a selection needs no rule of its own. The tooltip can change side as the moving end crosses a third of the chart.

- Below the chart, the tooltip of a selection starts under the line (`top: calc(100% + var(--chart-line))`), so the line stays visible. Without a selection it starts at the bar area, with no gap that would hide it when the pointer moves onto it. `z-index: var(--z-sticky)` on `.tip` keeps the columns after it from painting over its shadow.
- The longest text is `12-28 23:59:30–12-29 00:00:30 · ≥ 50,000 logs · ≥ 50,000 errors`, one character longer than the longest of #720. It should need no more lines at 320 px and 200 % text (about 204 px for text). The e2e test must confirm that it fits.

#### Text

The form is that of one bar: `{span} · {logs} · {errors}`.

- Span: from the start of the first selected bar to the end of the last. The date rules are those of #720. Seconds show on both ends when the Step or the selection is under one minute, so they do not disappear as the selection grows. For one bar this is the rule of #720.
- Counts: the sums over the selected bars the read reached, with `show` and `word`. On a partial reply both numbers start with "≥ ", also when some selected bars were not counted: the sum is still a minimum. When none was counted, "not counted" replaces both.

| Case | Text |
|---|---|
| Normal | `12-29 00:10–02:46 · 442 logs · 5 errors` |
| No logs | `12-29 00:10–02:46 · 0 logs · 0 errors` |
| Totals of exactly one | `12-29 00:10–02:46 · 1 log · 1 error` |
| Partial, all or some bars counted | `12-29 00:10–02:46 · ≥ 442 logs · ≥ 5 errors` |
| Partial, no bar counted | `12-29 00:10–02:46 · not counted` |
| Across midnight | `12-28 23:10–12-29 02:46 · 442 logs · 5 errors` |
| Under one minute | `12-29 14:03:10–14:03:40 · 442 logs · 5 errors` |
| 30-second Steps, over one minute | `12-29 14:03:30–14:05:00 · 442 logs · 5 errors` |

#### Screen reader

- `aria-valuenow` stays the keyboard position, which is the moving end of a keyboard selection.
- `aria-valuetext` of a keyboard selection is "Selected " and the tooltip text. With no selection it is the text of the bar at the keyboard position, as in #720.
- A drag changes neither attribute after the press, so moving the pointer still announces nothing.
- "Selected" tells a selection of one bar, which Enter zooms, from no selection. The line shows the same to a sighted user.

Readers announce a changed value of the focused slider. With the 31 one-hour Steps of #720, where bar `i` (from 0) has `i + 1` logs and 1 error, and focus on the last bar:

| Action | Key | Value text |
|---|---|---|
| Starts | Shift+Left | `Selected 12-29 01:10–02:46 · 61 logs · 2 errors` |
| Grows | Shift+Left | `Selected 12-29 00:10–02:46 · 90 logs · 3 errors` |
| Shrinks | Shift+Right | `Selected 12-29 01:10–02:46 · 61 logs · 2 errors` |
| Shrinks to one bar | Shift+Right | `Selected 12-29 02:10–02:46 · 31 logs · 1 error` |
| Is dropped | Escape | `12-29 02:10–02:46 · 31 logs · 1 error` |

After Enter, the status line announces the new search as for any search. There is no new live region.

#### Tokens

All reused: `--chart-line` and `--color-text` for the line, `--z-sticky` for the tooltip. `.bars` gets `user-select: none`, and its columns `cursor: crosshair`.

#### Affected surfaces

Hints for the architect: `routes/+page.svelte` (pointer and key handlers, the selection state, `.sel`), `lib/logs.js` (the times of a run of bars, and the search string of a zoom). Two states join those of #720: the fixed end, and whether the main button is down. Moves and releases need window listeners. The API does not change.

#### e2e

In `e2e/tests/logs-page.spec.js`, with the slider, tooltip text and fixtures of #720. Time range, From and To are found by label. The line is read as the frame is: `evaluate` on the slider, then the computed bottom border of its children.

1. Drag right, drag left, and drag past each edge of the chart, released outside: Time range is Custom, From and To are the edges of the selection, and the counts request has that range and the same service, severity, text and attributes.
2. While dragging: the lines are under the selected bars only, and the tooltip has each text of the table above.
3. A click, a drag out and back to the same bar, and a press released outside on the same bar: no request, the range is unchanged, no line. The tooltip shows after the first two and not after the last.
4. Escape during a drag, then the release: no request and an unchanged range.
5. Two zooms, then Back twice and Forward: the range and filters of each step return. A typed but unsubmitted text is gone after a zoom.
6. Whole seconds: with a clock at 15:03:45.250 and Last 1 hour, the zoom has the From and To of the example.
7. Clock change, timezone Europe/Paris on 2026-10-25: a selection in the second 02:00 hour gives a range that covers it. In UTC, all of a Last 31 days range with a clock on a half second gives a range that the page accepts, of exactly 31 days.
8. Keyboard: Shift with each of the four keys, shrinking to one bar, a plain arrow, Enter with and without a selection, Escape. A one-bar selection zooms with Enter. Ctrl+Enter does nothing. Focus stays on the chart after the zoom, and no tooltip shows until a key (mouse away from the chart).
9. Screen reader: each value text of the table above. During a drag the value text does not change. The page has one `role="status"`.
10. Keyboard selection with the mouse: a hover, leaving the chart and a right click do not change it. A click drops it and shows the clicked bar.
11. Pointer selection: a right button press and release changes nothing. A mouse move with no button (dispatched, for the lost release) drops it. So do focus loss and a new search, and the later release does nothing.
12. A zoom to the Custom range already shown: no request, and Back goes to the entry before it.
13. Placement: the placement test of #720 with a selection of the longest text, moving end first, middle and last, at 1280 x 800 and at 320 x 640 with 100 % and 200 % text. Scroll and resize during a selection keep the selection, and the tooltip in the window.
14. A press on the tooltip away from its bar, then a move of 1 px: no selection of two bars.
15. After a failed search whose counts came back, a zoom keeps the filters of the failed search.
16. On a touch screen, a tap shows the tooltip and does not change the range.

#### UI acceptance criteria

At 1280 x 800 unless stated.

1. A drag in either direction over two bars or more, released anywhere, sets the Custom range from the start of the first bar to the end of the last, and reloads the chart and the rows with the same other filters.
2. During the drag, the selected bars have the line and the tooltip shows their span and totals, with the texts of the table.
3. A click, and a drag that ends on its first bar, change no range.
4. Each event of the selection table has the listed result.
5. Each zoom adds one history entry. Back and Forward step through the ranges with their filters.
6. From and To are whole seconds and cover the selected bars, within the accepted limits.
7. The keys behave as in the keyboard table, and focus stays on the chart after a zoom.
8. The value text is that of the screen reader table. It does not follow the pointer.
9. The line shows under full, short, empty, uncounted and red bars, in light, dark and forced colours, and no bar moves when it appears.
10. With a selection, the tooltip is inside the window and covers no bar, at 1280 px and at 320 px with 100 % and 200 % text, the longest text included.
11. Dragging selects no text on the page.
12. `cargo test -p tinyobserve-telemetry-ui` passes with the unchanged limits, and the PR states the bytes this story added.
13. By hand, with NVDA or another available screen reader: each Shift+arrow reads the selection once, and Escape reads the single bar.

#### Open questions

None blocking.

## What the API gives us

The design follows `POST /api/logs/search` as it exists today:

- Required: `start_unix_nano` (inclusive) and `end_unix_nano` (exclusive). The range must be positive and at most 31 days.
- Optional filters: `service` (exact match on the `service.name` resource attribute, case sensitive), `min_severity` (`trace`, `debug`, `info`, `warn`, `error`, `fatal`; records with severity number 0 never match), `text` (case-insensitive substring of the message body, only matches string bodies), `attributes` (exact match on a log or resource attribute; values are strings, booleans or numbers, and the JSON type matters).
- `limit`: default 100, clamped to 1000. The page uses 100.
- Results come newest first. `next_cursor` is `null` when nothing older matches. A page can hold fewer than `limit` records, or none at all, while `next_cursor` is still set.
- Errors: `401` (plain text), `400` with `{"error": "..."}`, `503` with `Retry-After: 1` and one of "too many requests in flight", "storage is not available", "search timed out", "storage read timed out", and `500` "search failed".
- Each log has `time_unix_nano` (string), `observed_time_unix_nano`, `severity_number`, `severity_text`, `body` (any JSON value or `null`), `attributes`, `resource_attributes`, `scope_name`, `scope_version`, `trace_id`, `span_id` (hex, may be empty) and `flags`.

There is no endpoint that lists services. The service field therefore stays free text, with suggestions taken from results already loaded.

## Flow

1. The operator opens `/`. The page loads `index.html`, `app.css` and `app.js` from the same server.
2. The page reads filters from the URL query string (see "URL state"), or uses the defaults: last 1 hour, no filters.
3. The page runs the search at once.
   - `401`: show the sign-in view (step 4).
   - Success: show the logs view with results (step 5).
4. Sign-in view. The operator pastes the token and presses Sign in.
   - Accepted: the server sets the cookie. The page shows the logs view and re-runs the search from step 3.
   - Refused: an inline error. The operator corrects the token and tries again.
5. Logs view. The operator changes the time range or filters and presses Search (or Enter in any field). The new search replaces the list and updates the URL.
6. The operator expands a row to read the full message and all attributes.
7. At the end of the list, the operator presses "Load older logs" to fetch the next page with `next_cursor`. Repeat until the range is exhausted.
8. At any time, Sign out ends the session and returns to the sign-in view.

Exits: success (logs found), empty (nothing matches, change filters), blocked (token refused, server unreachable, server error).

## Sign-in

The token is asked once per browser and stored only in an `HttpOnly` cookie. JavaScript never stores the token. It only sends it once to the login endpoint.

The page cannot read an `HttpOnly` cookie, so it learns the session state from the search response: a `401` means "not signed in". To tell a first visit from an expired session, the page keeps one non-secret flag in `localStorage` (`tinyobserve.signedIn = "1"`), set after a successful sign-in and removed on sign out.

### Login endpoint (proposal for the architect)

The design needs these behaviours. ADR 0004 records the cookie details.

- `POST /api/session` with `{"token": "..."}`: `204` and a `Set-Cookie` on success, `401` when the token is not in `api.tokens`.
- `DELETE /api/session`: clears the cookie, `204`.
- Cookie: `HttpOnly`, `SameSite=Strict`, `Path=/api`, `Max-Age` 30 days. `Secure` when the request carries `X-Forwarded-Proto: https` (many homelabs use plain HTTP on a LAN, where a `Secure` cookie would not be stored).
- The search endpoint accepts either the cookie or the existing `Authorization: Bearer` header.
- "Expired" covers both the cookie reaching its `Max-Age` and the token being removed from the config. Both show as a `401` on search.

### Sign-in layout

```
+--------------------------------------+
| tinyobserve                          |   header, no Sign out button
+--------------------------------------+

     +----------------------------+
     | Sign in                    |      h1
     | [notice: session ended]    |      only in the expired / signed out cases
     | Enter an API token ...     |      intro paragraph
     |                            |
     | API token                  |      label
     | [************************] |      input type=password
     | Error: That token was ...  |      field error, only after a refusal
     |                            |
     | [        Sign in         ] |      primary button, full card width
     +----------------------------+
```

The card is centered, `max-width: 24rem`, padding `--space-6` (`--space-4` in the narrow layout), background `--color-surface`, radius `--radius`. Fields and button stack with `--space-4` gaps.

The input is `type="password"`, `name="token"`, `autocomplete="current-password"`, `autocapitalize="off"`, `spellcheck="false"`, `required`. The browser's password manager can then offer to save it.

### Sign-in states

| State | What the operator sees |
|---|---|
| First visit (no flag) | No notice. Focus is in the token input. |
| Session ended (flag set, search returned `401`) | Notice "Your session has ended. Enter the token again." Focus is in the token input. |
| Signed out | Notice "You are signed out." Focus is in the token input. |
| Submitting | Button text changes to "Signing in…" and the button ignores further presses. The input stays editable. |
| Empty submit | Field error "Error: Enter a token." No request is sent. |
| Wrong token (`401`) | Field error "Error: That token was not accepted. Check it against `api.tokens` in the tinyobserve config." The input keeps its value, gets `aria-invalid="true"` and focus, and its text is selected. |
| Too many attempts (`429`, only if the architect adds throttling) | Field error "Error: Too many attempts. Wait a minute, then try again." |
| Server unreachable or other error | Field error "Error: Can't reach tinyobserve. Check your connection, then try again." |
| Success | The sign-in view hides, the logs view shows, the search runs. Focus moves to the logs view `<h1>`. |

## Logs view

### Layout, wide (48rem and up)

```
+------------------------------------------------------------------------+
| tinyobserve   Logs                                        [Sign out]   |  header
+------------------------------------------------------------------------+
| [Skip to results] (visible on focus only)                              |
|                                                                        |
| Time range      Service        Min. severity   Message contains        |
| [Last 1 hour v] [api       ]   [Any        v]  [disk full        ]     |
|                                                                [Search]|
| > More filters                                                         |
|                                                                        |
| Showing 100 logs, newest first. Times are in Europe/Paris.             |  status line
|                                                                        |
| 2026-11-29 14:03:27.512  ERROR  api    connection refused to db:5432…  |  row
| 2026-11-29 14:03:27.401  WARN   api    retrying in 2s                  |  row
| v 2026-11-29 14:03:20.003  INFO  worker  job 42 done                   |  expanded row
|   +------------------------------------------------------------------+ |
|   | job 42 done                                                      | |  full message
|   | Log attributes      job.id        42                             | |
|   | Resource attributes service.name  worker                         | |
|   | ...                                                              | |
|   +------------------------------------------------------------------+ |
| ...                                                                    |
|                         [Load older logs]                              |  footer of list
+------------------------------------------------------------------------+
```

- Header: full width, `--color-surface` background, content constrained to `--content-max`. Left: the product name "tinyobserve" in `--weight-bold` and the `<h1>` "Logs" in `--text-title`. Right: Sign out, a secondary button.
- Main column: `max-width: --content-max`, centered, side padding `--space-4`. Regions are separated by `--space-5`.
- Filter form: a flex row that wraps, gap `--space-4`, fields aligned on their bottom edge. Field widths: time range `12rem`, service `12rem`, severity `10rem`, message `flex: 1 1 16rem`. Search, the primary button, sits at the end of the row. "More filters" is a `<details>` under the row.
- When the time range is "Custom", a second row appears under the first with "From" and "To" (`datetime-local`), each `14rem` wide.
- Rows: one line each, a CSS grid with columns `[time] 23ch [severity] 5ch [service] minmax(6rem, 12rem) [message] 1fr`, gap `--space-3`. The time, severity and service cells do not wrap. The service and message cells are cut with an ellipsis.
- Rows are separated by a 1 px `--color-border` line. Row padding `--space-2` `--space-3`, minimum height `--target`.

### Layout, narrow (below 48rem)

```
+------------------------------+
| tinyobserve Logs  [Sign out] |
+------------------------------+
| Time range                   |
| [Last 1 hour             v]  |
| Service                      |
| [api                      ]  |
| Min. severity                |
| [Any                     v]  |
| Message contains             |
| [disk full                ]  |
| > More filters               |
| [          Search          ] |   full width
|                              |
| Showing 100 logs, newest...  |
|                              |
| > 14:03:27.512 ERROR api     |   row line 1
| connection refused to        |   message, up to 3 lines
| db:5432 after 3 attempts…    |
|------------------------------|
| ...                          |
| [     Load older logs      ] |   full width
+------------------------------+
```

- Fields stack, full width, gap `--space-3`. Search becomes full width at the end of the form.
- "From" and "To" stack under the time range when it is "Custom".
- Each row is a wrapping flex row (see "Narrow row and large text"). At 100% text, line 1 holds chevron, time, severity and service; a service too long for line 1 moves to its own line and is cut with an ellipsis only when wider than that line. The message always starts a new line, wrapped and cut after 3 lines (`line-clamp: 3`, with the `-webkit-` prefixed form).
- In the narrow layout line 1 shows the time without the date (`14:03:27.512`) when the log is from today in local time, and `11-28 14:03:27.512` otherwise. The full date and time is always in the expanded details and in the `datetime` attribute.
- Load older logs is full width.

Nothing in either layout scrolls sideways. Long words, URLs, IDs and JSON use `overflow-wrap: anywhere`.

### Narrow row and large text

Fix for #301. Below 48rem the logs page row uses the rule that #197 made for logs Panel rows: "Narrow row and large text" in `dashboards-page.md`. Read that section for the per-field behaviour; it is not repeated here. The only change for #301 is where the rule lives:

- Move the four rules in the `@media (max-width: 47.99rem)` block of `dashboards.css` (`.panel .logs summary`, `.panel .logs .chev`, `.panel .logs time`, `.panel .logs .msg`) to a new `@media (max-width: 47.99rem)` block in `app.css`, with the selectors `.logs summary`, `.logs .chev`, `.logs time`, `.logs .msg` and the same declarations. Keep the `:has(.panel) > #dashboards-status` rule in `dashboards.css`. Both lists are `<ol class="logs">` with rows built by `row(log)` in `app.js`, so one rule covers both.
- In `app.css`, keep the base `.logs summary` `grid-template-columns` line. It keeps the grid for widths between 47.99rem and 48rem, where neither media query applies. Keep the base `display: grid` and everything else too. The `.msg` `grid-column` rules stay; they are harmless in a flex row.
- 48rem and up: unchanged on both pages. `rowTime()` and the #189 time format are unchanged.
- No new tokens, no new colour pair, no inline style, no JavaScript change.

Expected result on the logs page at 320 px (main padding `--space-4` and row padding `--space-3`, no card, so rows are about 48 px wider than in a Panel at 200%):

| Text size | Summary content width | Collapsed row |
|---|---|---|
| 100% | about 264 px | `> time ERROR service` (a 60-character service on its own line), then message up to 3 lines: under 140 px |
| 200% | about 208 px (about 12 mono characters) | `> time` (2 lines; 3 for `MM-DD HH:MM:SS.mmm`), `ERROR`, service, message up to 3 lines: under 360 px today, under 400 px for an earlier day |

The time still breaks inside the number at 200% text. Where it should break is #302, which this rule does not settle.

Accessibility: WCAG 1.4.4 and 1.4.10, as in the #197 section. At 320 px and any text size up to 200%, time and service are never 0 px wide and the time is never clipped; only the service ellipsis and the message clamp cut text, and the open row shows it in full. No horizontal scroll. The summary stays one focus stop, at least `--target` high, read in DOM order.

### Filters

| Field | Control | Maps to | Notes |
|---|---|---|---|
| Time range | `<select>`: Last 15 minutes, Last 1 hour (default), Last 6 hours, Last 24 hours, Last 7 days, Last 31 days, Custom | `start_unix_nano`, `end_unix_nano` | Relative ranges use "now" when the search runs, including each "Load older logs" request of the same search (the page keeps the start and end of the first page so pages stay consistent). |
| From, To | `<input type="datetime-local" step="1">`, only for Custom | same | Local time. Prefilled with the last range used, so switching to Custom shows something sensible. |
| Service | `<input type="text" list="services">` with a `<datalist>` | `service` | Suggestions are the distinct `service.name` values seen in loaded results during this visit. Empty means any service. Trimmed before sending. |
| Min. severity | `<select>`: Any, Trace and above, Debug and above, Info and above, Warn and above, Error and above, Fatal only | `min_severity` | "Any" sends nothing. |
| Message contains | `<input type="search">` | `text` | Empty sends nothing. Not trimmed (spaces can matter). |
| Attributes (in More filters) | `<textarea rows="3">`, one `key=value` per line | `attributes` | See below. |

Attribute lines: the key is the text before the first `=`, trimmed. A key in double quotes is read up to the closing quote instead: `\"` and `\\` stand for `"` and `\`, and whitespace inside the quotes is kept. Quote a key that contains `=`, starts or ends with spaces, or starts with `"` (`"flag=checkout.v2"=on`). The value is the rest, trimmed, and its type is read this way: `true` and `false` become booleans, a whole number (`200`, `-1`) becomes an Int when it fits 64 bits, a decimal or exponent number (`1.5`, `1.0`, `1e-7`, `2.5E+3`) becomes a Double when it is finite (one too large for a Double, such as `1e400`, stays a string), text in double quotes becomes the string inside the quotes (so `"200"` searches the string `200`; for a single-line value the first and last `"` are removed and everything between them is kept as written, `"` and `\` included, because values have no escapes: only a quoted key uses `\"` and `\\`), anything else is a string. Blank lines are ignored.

"More filters" opens by itself on page load when the URL holds attribute filters, so active filters are never hidden. Its summary shows the count when filters are set: "More filters (2 active)".

### Client-side checks

The page checks these before sending, shows a field error, moves focus to the first invalid field, and sends nothing:

| Check | Field | Message |
|---|---|---|
| Custom range with From or To empty | the empty one | "Error: Enter a date and time." |
| From is not before To | To | "Error: To must be after From." |
| Range longer than 31 days | To | "Error: The range can be at most 31 days." |
| Attribute line without `=` or with an empty key | Attributes | "Error: Line 2 needs the form key=value." (with the real line number) |

### URL state

After each successful search the page writes the filters to the query string with `history.replaceState`, so reload and bookmarks keep them. A zoom on the chart adds a history entry instead (#551). Parameters: `range` (`15m`, `1h`, `6h`, `24h`, `7d`, `31d` or `custom`), `from` and `to` (local `datetime-local` values, only for custom), `service`, `severity`, `text`, and one `attr` per attribute line, or `qattr` when the line starts with a double quote. `attr` is always read with the plain rule (text before the first `=`), so older saved URLs keep their key reading. An unquoted exponent value in an older URL, such as `tiny=1e-7`, now reads as a Double; quote it, `tiny="1e-7"`, to search the text. The token and cursors never go in the URL. Unknown or invalid parameters fall back to the defaults without an error.

### Result rows

The list is an `<ol class="logs" aria-label="Logs, newest first">`. Each item is a `<li>` holding a `<details>`. The `<summary>` is the row. The browser then handles expand, collapse, keyboard and screen reader state with no JavaScript.

Row content, in this order:

1. Time: `<time datetime="2026-11-29T13:03:27.512Z">` showing local time `YYYY-MM-DD HH:MM:SS.mmm` (narrow layout: see above). `--font-mono`, `--text-small`, `--color-text-muted`.
2. Severity badge, as defined in `README.md`.
3. Service: the `service.name` resource attribute, or "(no service)" in `--color-text-muted` when absent. `--text-small`.
4. Message, `--font-mono`, `--text-small`, `--color-text`:
   - string body: the text, with line breaks shown as spaces in the row;
   - `null` body: "(no message)" in `--color-text-muted`;
   - any other body: compact JSON.

Remove the default `<summary>` marker and draw a text chevron instead ("▸" collapsed, "▾" expanded) before the time, in `--color-text-muted`, `aria-hidden="true"`. The open state is also shown by `--color-surface` on the row and its details. Hover on a row: `--color-surface` background.

### Expanded details

Inside the `<details>`, under the summary, a block with `--color-surface` background and padding `--space-3`:

1. Full message: `<pre>` in `--font-mono`, `--text-small`, `white-space: pre-wrap`, `overflow-wrap: anywhere`. Non-string bodies are pretty-printed JSON with 2-space indent.
2. A `<dl>` per group, each with a small heading (`<h2>`, `--text-small`, `--weight-bold`):
   - "Log attributes": from `attributes`, keys sorted.
   - "Resource attributes": from `resource_attributes`, keys sorted.
   - "Details": Time (local, full, and UTC ISO 8601 with nanoseconds, for example `2026-11-29T13:03:27.512345678Z`), Observed time (same format), Severity (`severity_text`, then `severity_number` in parentheses), Scope (`scope_name` and `scope_version`, omitted when both are empty), Trace ID, Span ID (omitted when empty), Flags (omitted when 0).
   - An empty group shows "None".
3. `<dl>` layout: wide, a two-column grid `minmax(8rem, 16rem) 1fr`; narrow, the key above its value. Keys in `--color-text-muted`. Values in `--font-mono`; object and array values as pretty JSON in `<pre>` with the same wrapping rules. All text is selectable so the operator can copy IDs.

Rows expand independently. Several can be open at once. A new search closes them all because the list is replaced.

### Loading older logs

At the end of the list, a secondary button "Load older logs" shows while `next_cursor` is not `null`. It is not infinite scroll: the operator decides when to fetch, and keyboard and screen reader users do not lose their place.

Pressing it sends the same query with `cursor` set. New rows are appended after the existing ones. Focus stays on the button, which stays at the end of the list. The status line updates.

A page with no records but a cursor is normal for this API. The page then keeps the button and the status says "No more matches in this stretch. Older logs may still match."

When `next_cursor` is `null`, the button is replaced by the text "No older logs in this range." in `--color-text-muted`.

To keep a phone responsive, the page stops offering more pages once 5,000 rows are loaded. The button is replaced by "5,000 logs loaded. Narrow the time range or filters to see older ones."

## States

| State | Where | What the operator sees |
|---|---|---|
| Initial load | Logs view | The form with the defaults or the URL values. The status line says "Searching…". The list is empty. |
| Searching (new search) | Logs view | Status "Searching…". The previous list stays visible with `opacity: 0.6` and `aria-busy="true"` on the `<ol>`. Search stays usable: pressing it again cancels the running request (`AbortController`) and starts a new one. |
| Loading older | End of list | The button text changes to "Loading…" and ignores further presses. Existing rows stay as they are. |
| Results | Logs view | Status "Showing 100 logs, newest first. Times are in Europe/Paris." (real count and the browser time zone name). After more pages: "Showing 300 logs, newest first. …" |
| Empty | Logs view | No list. A notice: heading "No logs found", text "Nothing matches these filters between 13:03 and 14:03 today. Try a wider time range or remove a filter." (real range, formatted like the rows). Status "No logs found." |
| Partial | End of list | "Load older logs" present. See "Loading older logs". |
| Exhausted | End of list | "No older logs in this range." |
| Row cap | End of list | "5,000 logs loaded. Narrow the time range or filters to see older ones." |
| Field errors | Form | See "Client-side checks". |
| Session ended | The current request returns `401` (a request already replaced by a newer one is ignored) | The logs view hides and the sign-in view shows with "Your session has ended". After sign-in the page re-runs the search with the same filters. |
| Server busy (`503`) | Logs view or end of list | The page waits for `Retry-After` (1 s) and retries once, silently. If it fails again, an error panel (see "Error copy"). |
| Other error on a new search | Logs view | The list is cleared. An error panel with a "Try again" button that repeats the same search. Focus moves to the panel heading. |
| Other error on Load older | End of list | Rows stay. An error panel replaces the button, with "Try again" that repeats the same page request. Focus moves to the "Try again" button. |
| Focus | All controls | `README.md` focus outline. On a `<summary>` the outline wraps the whole row. |
| Disabled | None | No control is disabled. Buttons that are busy ignore presses and say so in their text. |

### Error copy

Error panels have a heading and one sentence. The heading is the same for every search error: "The search did not work".

| Cause | Sentence |
|---|---|
| `503` "search timed out" or "storage read timed out" | "The search took too long. Try a shorter time range or add a filter." |
| `503` "too many requests in flight" | "The server is busy with other searches. Try again in a moment." |
| `503` "storage is not available" | "The log storage is not available. Check that tinyobserve is running correctly, then try again." |
| `400` | "The server refused the search: {error from the response}." |
| `500` or unknown status | "The server could not run the search. Check the tinyobserve logs, then try again." |
| Network failure | "Can't reach tinyobserve. Check your connection, then try again." |

## Keyboard and screen reader

Focus order in the logs view: Skip to results, Sign out, Time range, (From, To), Service, Min. severity, Message contains, More filters, (Attributes), Search, the first row, each following row, Load older logs.

- "Skip to results" is the first focusable element, hidden until focused, and moves focus to the status line (`tabindex="-1"`).
- Enter in any text field submits the form. In the attributes textarea, Enter adds a line, as usual.
- Rows: Tab moves between rows, Enter or Space toggles one. Content inside an open row is not focusable, so Tab goes straight to the next row.
- After a new search finishes, focus stays where it was (usually Search). The status line announces the count. The page does not move focus into the list.
- The status line is the only `role="status"` region. It announces "Searching…", then the result sentence. Error panels use `role="alert"`.
- A row's accessible name is its visible text in order, for example "2026-11-29 14:03:27.512 ERROR api connection refused to db:5432". The chevron is hidden from assistive technology.
- `<h1>` per view: "Sign in" and "Logs". Detail group headings are `<h2>`. The document title is "Sign in · tinyobserve" or "Logs · tinyobserve".

## Copy

| Element | Text |
|---|---|
| Sign-in heading | Sign in |
| Sign-in intro | Enter an API token from the tinyobserve config. This browser remembers it for 30 days, so you only enter it once. |
| Token label | API token |
| Sign-in button | Sign in / Signing in… |
| Logs heading | Logs |
| Sign out button | Sign out |
| Skip link | Skip to results |
| Field labels | Time range, From, To, Service, Min. severity, Message contains, Attributes |
| Service hint | Exact service.name. Leave empty for all services. |
| Message hint | Ignores case. Only matches text messages. |
| Attributes hint | One key=value per line, for example http.status_code=500. Put a value in quotes to match it as text. Quote a key that contains =, for example "flag=checkout.v2"=on. |
| Time zone hint (under Time range, Custom only) | In your local time zone, Europe/Paris. |
| Search button | Search |
| More filters summary | More filters / More filters (2 active) |
| Load button | Load older logs / Loading… |
| Retry button | Try again |
| Detail group headings | Log attributes, Resource attributes, Details |

All other copy is in the state, sign-in and error tables above.

## Affected surfaces

Hints for the architect to check against the code:

- A new crate `telemetry-ui` (ADR 0003, issue #7 comment) holding `index.html`, `app.css` and `app.js`, exposing an asset lookup the binary hands to the API listener. Behind a `ui` cargo feature.
- `telemetry-api` server: serve the assets on `GET /`, `/app.css`, `/app.js`; add the session endpoints; accept the cookie on search.
- `telemetry-api` config: maybe a cookie lifetime, if it should be configurable (the design assumes a fixed 30 days).

## UI acceptance criteria

Sign-in:

1. With no cookie, opening `/` shows the sign-in view with focus in the token input and no notice.
2. A wrong token shows the "not accepted" error next to the field, starting with "Error: ", and the input has `aria-invalid="true"`.
3. A correct token shows the logs view with results, without a reload. Reloading the page then shows the logs view directly.
4. After Sign out, the sign-in view shows "You are signed out." and reloading still shows the sign-in view.
5. When the session expires, the next search shows the sign-in view with "Your session has ended".
6. The token never appears in `localStorage`, `sessionStorage`, `document.cookie` or the URL.

Logs view:

7. With a cookie, `/` shows logs from the last hour, newest first, each row showing time, severity label, service and message.
8. Each filter changes the request body as the filter table says, and the URL updates after the search.
9. Reloading a URL with filters restores the same form values and results.
10. Expanding a row with Enter, Space or a click shows the full message, both attribute groups and the details group. Expanding another row leaves the first one open.
11. With more than 100 matching logs, "Load older logs" appends the next page and keeps focus on the button. When the range is exhausted, "No older logs in this range." replaces it.
12. Each client-side check shows its message and sends no request.
13. Each error status from the API shows the matching sentence from "Error copy". A `503` is retried once before the panel shows.
14. An empty result shows the "No logs found" notice with the real range.

Layout and accessibility:

15. At 320 px wide and at 200% zoom on a 1280 px window, no page shows a horizontal scrollbar, including with a 10 KB single-line message and a 64-character trace ID open.
16. In the narrow layout, messages wrap and stop after 3 lines in the row, and show in full when expanded.
16a. At 320 x 640 with the root font size at 100% and then 200%, with a today row holding a 60-character service and a 10 KB one-line message and a row from two days ago: every row, found by its time and its service and message text, has the time wider than 0, the service wider than twice the row font size, and `time.scrollWidth <= time.clientWidth`; the today row is under 140 px (100%) and under 360 px (200%) high; the earlier-day row is under 140 px (100%) and under 400 px (200%); the 10 KB message is 2.5 to 3.2 line heights; `document.documentElement.scrollWidth <= innerWidth`. Opening the 10 KB row shows the full body in the row's details with no horizontal scroll (#301).
16b. At 1280 px, logs page rows and logs Panel rows look as before #301; logs Panel rows at 320 px keep the #197 results.
17. Every severity shows its text label. Switching the OS theme changes the colors, and every pair in the `README.md` contrast table still passes.
18. The whole flow (sign in, filter, search, expand, load older, sign out) works with the keyboard alone, with a visible focus outline on every stop, in the focus order above.
19. A screen reader announces "Searching…" and then the result count, and announces error panels when they appear.
20. Buttons, inputs and rows are at least 44 px high.
21. The browser network panel shows requests to the page's own origin only, and the assets stay within the caps that `assets_stay_within_budget` enforces. (This story first set a 30 KB target; those caps replaced it.)

## Dependencies

- `README.md` tokens and components (new with this story).
- The login and logout endpoints and cookie support on search, described in "Login endpoint". They do not exist yet.
- No new external dependency.

## Out of scope

Charts, traces, live tail and saved searches (story #7). Also left out to stay small: a manual theme switch, copy buttons (text is selectable), "filter by this value" links in the details, and a list of services from the server. Add them when an operator asks.
