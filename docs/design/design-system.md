# tinyobserve design system

Note: round 3 (2026-12-06) replaced the round-2 look with the observability console direction the PO chose on #461. Rounds 1 and 2 are superseded; their tokens are mapped in "Tokens from older specs".

Note: #463 (2026-12-06) re-specifies `--chart-height` at the `60rem` breakpoint and adds `--chart-sample-w` and the legend slot classes; `metrics-page.md` has the page.

Note: #462 (2026-12-06) builds the Logs panels at parity with today's Logs page (PO decision on #462). Facet value rows with counts wait for #470; the histogram strip is built in #471. Page panels below says what #462 builds; `logs-page.md` has the page.

Note: #464 (2026-12-07) adds the Range fields component that Logs, Metrics and Traces share, re-specifies the waterfall tokens at the `60rem` breakpoint, adds `--traces-columns`, allows script-set custom properties for waterfall geometry only, and stops the nav links from keeping a stale range; `traces-page.md` has the page.

The visual system of the SvelteKit web UI (ADR 0033, #87, #461). Every page uses these tokens, components and rules. A raw color, size, spacing or duration value in a rule is a defect: add a token here first.

## Direction

The category-standard observability console, played straight: a dark slate sidebar, a light work area of white panels, dense rows, and one indigo accent. The density and finish bar is a commercial log explorer: maximum rows per screen, nothing roomy. tinyobserve has no product-specific motif, no vendor branding, no logo and no copied layout: convention is the commitment.

- Sidebar: slate `#1e1f26` in both themes, 200 px wide. It holds the wordmark, the five pages and Sign out at the bottom. On phones it becomes a top bar plus a row of tabs.
- Work area: ground `#f7f8fa` light, `#14151a` dark. Content sits in panels: white light, `#1c1d24` dark, 6 px radius, a hairline border and a 1 px soft shadow. Panels are separated by 8 px gaps.
- Type: 13 px system UI, 12 px tabular monospace for times and values, 11 px uppercase column labels.
- Density: 24 px rows, 28 px controls, 44 px for both with a coarse pointer.
- One accent, indigo. It marks the current nav item, the primary action and focus. Nothing else uses it.
- Severity and state: a colored dot plus a word. The word is in the text color, so color is never the only cue.

Color strategy: restrained. A cool neutral ramp, one accent, the severity set.

### Contract colors adjusted for contrast

The direction contract names `#5b6cf0` for the accent. White text on it measures 4.33:1, below the 4.5:1 that 13 px text needs. So:

- Fills that carry text (primary button, current nav item) use `--color-accent` `#4f5fe8` (5.08:1 with white), a slightly deeper shade of the same indigo.
- `#5b6cf0` stays as it is wherever it carries no text: the focus ring (`--color-focus`, 3:1 or more on every surface, both themes) and the info dot (`--color-sev-info`).

The contract's severity colors are dots. Two fail 3:1 on light panels and get a deeper light-theme shade; the dark theme keeps the contract value:

- Amber `#f5a524` measures 2.04:1 on white. Light uses `#b87100` (3.89:1). Dark keeps `#f5a524`.
- Debug grey `#9ca3af` measures 2.54:1 on white. Light uses `#767c89` (4.19:1). Dark keeps `#9ca3af`.
- Red `#e5484d` passes as a dot (3.91:1 on white) but not as text, so error text (field errors) uses `--color-danger` `#c4262b` light and `#ff8b85` dark.

The reference sketch's control border `#dde0e6` (1.3:1 on white) and muted text `#6b7280` (4.27:1 on the selected row) also fail; `--color-border` and `--color-text-muted` below replace them.

## Theme

- The theme follows `prefers-color-scheme`. There is no manual toggle in scope.
- `:root` has `color-scheme: light dark` and declares the light values and the sidebar (chrome) values. `@media (prefers-color-scheme: dark) { :root { ... } }` overrides the work-area tokens only. The sidebar is the same in both themes.
- `app.html` carries `<meta name="color-scheme" content="light dark">`, so a dark-theme user sees no white flash before the stylesheet loads.

## Color tokens

app.css declares only the tokens the shipped pages use; a page story adds the tokens it needs from these tables.

### Work area

| Token | Light | Dark | Use |
|---|---|---|---|
| `--color-bg` | `#f7f8fa` | `#14151a` | Ground of the work area (`body`), behind the panels |
| `--color-panel` | `#ffffff` | `#1c1d24` | Panels, toolbar, sign-in panel, inputs, secondary buttons |
| `--color-panel-border` | `#e3e6eb` | `#2a2c35` | Panel hairline (decorative) |
| `--color-divider` | `#eceef2` | `#262832` | Row lines, lines between regions inside a panel (decorative) |
| `--color-surface` | `#f3f4f7` | `#23252e` | Row hover, secondary button hover, notices |
| `--color-surface-strong` | `#e9ebf0` | `#2c2f3a` | Pressed secondary button, a block nested in a panel |
| `--color-accent-subtle` | `#eef0fe` | `#262a45` | Selected row, `::selection` |
| `--color-border` | `#878c99` | `#727788` | Input, select and secondary button borders (UI component, 3:1) |
| `--color-text` | `#1f2330` | `#e4e6eb` | Body text, data, links, severity and state words |
| `--color-text-muted` | `#5f6573` | `#a1a7b4` | Column labels, hints, counts, secondary values, empty-state text |
| `--color-accent` | `#4f5fe8` | `#4f5fe8` | Primary button and current nav item fill. Never text |
| `--color-accent-hover` | `#4352da` | `#4352da` | Primary button hover and active |
| `--color-on-accent` | `#ffffff` | `#ffffff` | Text on the two accent fills |
| `--color-focus` | `#5b6cf0` | `#5b6cf0` | Focus ring, everywhere including the sidebar |
| `--color-danger` | `#c4262b` | `#ff8b85` | Field error text, invalid input border, error panel and shell alert border, FATAL badge fill |
| `--color-on-danger` | `#ffffff` | `#14151a` | FATAL badge text |
| `--color-danger-subtle` | `#fdecec` | `#2a1a1d` | Error panel and shell alert background |
| `--color-sev-error` | `#e5484d` | `#e5484d` | ERROR and FATAL dot, error part of a histogram bar |
| `--color-sev-warn` | `#b87100` | `#f5a524` | WARN dot |
| `--color-sev-info` | `#5b6cf0` | `#5b6cf0` | INFO dot |
| `--color-sev-debug` | `#767c89` | `#9ca3af` | TRACE, DEBUG and UNSET dot |
| `--color-ok` | `#1a7f45` | `#3fb06a` | In the direction contract (OK dot plus the word "OK", Dashboard thresholds) |
| `--color-bar` | `#7381f1` | `#7381f1` | Histogram bar (all records) |
| `--color-grid` | `#eceef2` | `#2a2c35` | Chart grid lines (decorative) |
| `--color-series-1` | `#1f55c6` | `#86a8ff` | Chart line, slot 1 |
| `--color-series-2` | `#b45309` | `#f0b45a` | Chart line, slot 2 |
| `--color-series-3` | `#0f766e` | `#2dd4bf` | Chart line, slot 3 |
| `--color-series-4` | `#a21caf` | `#f0abfc` | Chart line, slot 4 |
| `--color-series-5` | `#6d28d9` | `#c4b5fd` | Chart line, slot 5 |
| `--color-series-6` | `#4d7c0f` | `#a3e635` | Chart line, slot 6 |
| `--color-series-7` | `#b91c1c` | `#ff8a80` | Chart line, slot 7 |
| `--color-series-8` | `#57534e` | `#d6d3d1` | Chart line, slot 8 |

Shadows are tokens too:

| Token | Light | Dark | Use |
|---|---|---|---|
| `--shadow-panel` | `0 1px 2px rgb(16 18 27 / 0.06)` | `0 1px 2px rgb(0 0 0 / 0.5)` | Every panel and the toolbar |
| `--shadow-overlay` | `0 4px 16px rgb(16 18 27 / 0.12)` | `0 4px 16px rgb(0 0 0 / 0.6)` | A panel that sits over another: the overlaid detail panel, the shell alert, the skip link, the histogram tooltip |

### Sidebar (chrome), both themes

| Token | Value | Use |
|---|---|---|
| `--color-chrome` | `#1e1f26` | Sidebar, phone top bar and tab row |
| `--color-chrome-text` | `#ffffff` | Wordmark, hovered and current nav item, current tab |
| `--color-chrome-muted` | `#a9adbb` | Nav items, tabs and Sign out at rest |
| `--color-chrome-hover` | `#2a2c35` | Nav item, tab and Sign out hover background; line between the phone top bar and the tab row (decorative) |

### Measured contrast

WCAG 2.x relative luminance. Text needs 4.5:1. Focus rings, dots, bars, chart lines and control borders need 3:1. Every pair below passes. Re-measure when a value changes.

Light theme:

| Pair | panel `#ffffff` | ground `#f7f8fa` | surface `#f3f4f7` | selected `#eef0fe` | surface-strong `#e9ebf0` |
|---|---|---|---|---|---|
| `--color-text` | 15.66 | 14.73 | 14.24 | 13.81 | 13.13 |
| `--color-text-muted` | 5.84 | 5.50 | 5.31 | 5.15 | 4.90 |
| `--color-danger` (text) | 5.74 | 5.40 | 4.87 | | |
| `--color-focus` (ring) | 4.33 | 4.08 | | 3.82 | 3.63 |
| `--color-border` (component) | 3.36 | 3.17 | 3.06 | | |
| `--color-sev-error` (dot) | 3.91 | 3.68 | 3.56 | 3.45 | 3.28 |
| `--color-sev-warn` (dot) | 3.89 | 3.66 | 3.54 | 3.43 | 3.26 |
| `--color-sev-info` (dot) | 4.33 | 4.08 | | 3.82 | 3.63 |
| `--color-sev-debug` (dot) | 4.19 | 3.94 | 3.81 | 3.70 | 3.51 |
| `--color-ok` (dot) | 5.04 | 4.74 | 4.58 | 4.45 | 4.23 |
| `--color-bar` (bar) | 3.42 | | | | |
| series 1 to 8, lowest (series 6) | 4.99 | | 4.54 | | |

Dark theme:

| Pair | panel `#1c1d24` | ground `#14151a` | surface `#23252e` | selected `#262a45` | surface-strong `#2c2f3a` |
|---|---|---|---|---|---|
| `--color-text` | 13.45 | 14.60 | 12.23 | 11.21 | 10.68 |
| `--color-text-muted` | 6.96 | 7.55 | 6.33 | 5.80 | 5.53 |
| `--color-danger` (text) | 7.42 | 8.06 | 6.75 | | |
| `--color-focus` (ring) | 3.88 | 4.21 | 3.52 | 3.23 | 3.08 |
| `--color-border` (component) | 3.77 | 4.09 | 3.42 | | |
| `--color-sev-error` (dot) | 4.29 | 4.66 | 3.90 | 3.58 | |
| `--color-sev-warn` (dot) | 8.23 | 8.93 | 7.48 | 6.86 | |
| `--color-sev-info` (dot) | 3.88 | 4.21 | 3.52 | 3.23 | 3.08 |
| `--color-sev-debug` (dot) | 6.61 | 7.18 | | | |
| `--color-ok` (dot) | 6.10 | 6.62 | 5.55 | 5.09 | 4.84 |
| `--color-bar` (bar) | 4.91 | | | | |
| series 1 to 8, lowest (series 1) | 7.24 | | 6.59 | | |

Fills, notices and the sidebar (same in both themes unless stated):

| Pair | Ratio |
|---|---|
| `--color-on-accent` on `--color-accent` / `--color-accent-hover` | 5.08 / 6.07 |
| `--color-text` on `--color-danger-subtle` | 13.71 light, 13.31 dark |
| `--color-text-muted` on `--color-danger-subtle` | 5.11 light, 6.88 dark |
| `--color-danger` on `--color-danger-subtle` | 5.02 light, 7.35 dark |
| `--color-on-danger` on `--color-danger` (FATAL badge) | 5.74 light, 8.06 dark |
| `--color-chrome-text` on `--color-chrome` / `--color-chrome-hover` | 16.42 / 13.91 |
| `--color-chrome-muted` on `--color-chrome` / `--color-chrome-hover` | 7.33 / 6.21 |
| `--color-focus` on `--color-chrome` / `--color-chrome-hover` (ring) | 3.79 / 3.21 |

Rules that follow from the tables:

- No state or severity color is ever text. Words next to dots use `--color-text`. The only colored text is `--color-danger` (errors).
- The accent is never text and never a border. It is a fill with `--color-on-accent` text.
- The focus ring is drawn with a 2 px offset, so on an accent fill it sits on the surrounding surface, not on the fill (`#5b6cf0` on `#4f5fe8` is 1.17:1).
- Panel edges (`--color-panel-border`), dividers and the grid are decorative and carry no contrast requirement. A panel is never the only boundary of a control: inputs and secondary buttons have `--color-border`.
- Do not put text in a series color. Series colors are lines and bars only.

## Typography

System stacks only. No web font, no icon font, nothing from another host.

| Token | Value | Use |
|---|---|---|
| `--font-sans` | `system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif` | Everything that is not a time, a value or an ID |
| `--font-mono` | `ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace` | Times, numeric values, IDs, attribute keys, the query field, the token input |
| `--text-xs` | `0.6875rem` (11 px) | Column labels |
| `--text-sm` | `0.75rem` (12 px) | Mono data (times, values, keys), field labels, hints, field errors, status line, phone tabs, facet counts |
| `--text-md` | `0.8125rem` (13 px) | Base size of `body`: UI text, row text, inputs, buttons, nav, wordmark, notices, severity words |
| `--text-lg` | `0.875rem` (14 px) | `<h2>` section headings |
| `--text-xl` | `0.9375rem` (15 px) | `<h1>`: page title in the toolbar, sign-in title |
| `--text-value` | `2rem` | The number of a Dashboard value tile (the dashboards story may re-specify it) |
| `--leading` | `1.5` | Prose: intro paragraphs, notices, empty-state text |
| `--leading-tight` | `1.25` | Rows, controls, headings, labels |
| `--tracking-label` | `0.04em` | Column labels only |
| `--weight-regular` | `400` | Body, data |
| `--weight-medium` | `500` | Field labels, nav items, secondary buttons |
| `--weight-bold` | `600` | Headings, wordmark, column labels, primary button, current nav item, ERROR and FATAL words, the detail panel heading |

- Sizes are in `rem`; the root size is left to the browser, so the user's text size setting applies. Pixel values assume the 16 px default.
- `body`: `--font-sans`, `--text-md`, `--leading`, `--color-text` on `--color-bg`, `font-variant-numeric: tabular-nums`, so numbers line up in columns in both stacks.
- Headings use `text-wrap: balance` and `overflow-wrap: anywhere` (a 200-character Dashboard title wraps in the toolbar).
- Column label (class `.label`, and `<th scope="col">`): `--text-xs`, uppercase by CSS, `--tracking-label`, `--weight-bold`, `--color-text-muted`, `--leading-tight`. Only for column and facet-group labels. Never on buttons, field labels, headings or nav items.

## Space, size and shape

The spacing scale is a 4 px grid.

| Token | Value | Use |
|---|---|---|
| `--space-1` | `0.25rem` (4) | Label to control, dot to word, gap between nav items, toolbar block padding |
| `--space-2` | `0.5rem` (8) | Gap between panels, work-area padding on phones, cell and input inline padding, gap between toolbar controls, sidebar inline padding |
| `--space-3` | `0.75rem` (12) | Panel padding, work-area padding on desktop, sidebar block padding, button, nav item and toolbar inline padding, sign-in panel gaps |
| `--space-4` | `1rem` (16) | Sign-in panel padding |
| `--space-5` | `1.5rem` (24) | Sign-in panel block margin on phones |
| `--space-6` | `2rem` (32) | Large separations (empty-state blocks) |
| `--row-h` | `1.5rem` (24); `2.75rem` (44) with `pointer: coarse` | Minimum height of a data row and a facet row |
| `--control-h` | `1.75rem` (28); `2.75rem` (44) with `pointer: coarse` | Height of buttons, inputs, selects, sidebar nav items and Sign out; minimum width of buttons |
| `--tab-h` | `2rem` (32); `2.75rem` (44) with `pointer: coarse` | Height of a phone tab |
| `--toolbar-h` | `2.75rem` (44) | Minimum height of the toolbar panel, height of the sidebar wordmark cell, height of the phone top bar |
| `--sidebar-w` | `12.5rem` (200) | Sidebar width |
| `--facets-w` | `12.5rem` (200) | Facet panel width (#462) |
| `--detail-w` | `20rem` (320) | Detail panel width (#462) |
| `--histogram-h` | `4rem` (64) | Bar area of the histogram strip (#471) |
| `--rows-columns` | `23ch 5rem clamp(6rem, 20%, 12rem) minmax(0, 1fr)` | Desktop columns of the Logs row table: time, level, service, message. Used on an element whose font is `--font-mono` `--text-sm`, so `23ch` is 23 mono characters (#462) |
| `--panes-min-h` | `20rem` (320) | Minimum height of the Logs page on desktop, so a short window scrolls the document instead of crushing the panels (#462) |
| `--chart-height` | `15rem` (240); `20rem` (320) from `60rem` up | Plot height of a chart (#463) |
| `--chart-line` | `2px` | Chart line width, the top border of a legend sample (#463), and the line under selected histogram bars (#551) |
| `--chart-sample-w` | `1.5rem` (24) | Width of a legend line sample (#463) |
| `--traces-columns` | `23ch 5rem clamp(6rem, 20%, 12rem) minmax(0, 1fr) 8ch 9ch` | Desktop columns of the Traces results rows: time, status, service, root span, duration, spans. Used on an element whose font is `--font-mono` `--text-sm`, as `--rows-columns` (#464) |
| `--bar-height` | `0.5rem` (8) | Waterfall bar and bar track height (#464) |
| `--bar-min` | `2px` | Minimum waterfall bar width, so a 0 ns span still shows (#464) |
| `--indent` | `0.75rem` (12) | Waterfall indent per tree level (#464) |
| `--indent-cap` | `4`; `16` from `60rem` up | Deepest waterfall level that still indents, unitless (#464) |
| `--card-max` | `22.5rem` (360) | Sign-in panel width |
| `--measure` | `40rem` | Maximum width of prose (notices, empty states, intro text) |
| `--dot-size` | `0.4375rem` (7) | Severity and state dot diameter |
| `--radius` | `0.375rem` (6) | Panels, toolbar, inputs, buttons, nav items, notices |
| `--radius-sm` | `0.125rem` (2) | Histogram bar tops, FATAL badge |
| `--border-width` | `1px` | Every border and divider |
| `--focus-width` | `2px` | Focus ring width |
| `--focus-offset` | `2px` | Focus ring offset |
| `--z-sticky` | `10` | Sticky column header inside a scrolling panel |
| `--z-overlay` | `20` | Overlaid detail panel, histogram bar area with its tooltip (#720); the skip link and the shell alert use `calc(var(--z-overlay) + 1)` |
| `--opacity-stale` | `0.6` | Previous results while a new request runs; a disabled control |

Data pages use the full width of the work area: there is no maximum content width. Prose keeps `--measure`.

#464 re-specifies the old waterfall tokens (`--bar-height`, `--bar-min`, `--indent`, `--indent-cap`) in the table above; only the `--indent-cap` breakpoint moves, from `48rem` to `60rem`.

No gradients. Depth comes from the ground-to-panel step, the hairline and `--shadow-panel`. One exception draws lines, not a shade: the waterfall bar track's 1 px `--color-grid` lines at 25, 50 and 75% are a hard-stop `linear-gradient` with no colour transition (#464).

## Breakpoints and density

- One layout breakpoint: `60rem` (960 px). Below it is the phone layout (phones, tablets in portrait, and a 1280 px desktop at 200% zoom, which is 640 CSS px). At or above it is the desktop layout with the sidebar. Write CSS mobile first and add desktop rules in `@media (min-width: 60rem)`.
- A second width, `80rem` (1280 px), applies only to the detail panel of #462: below it the detail panel overlays the row table; at or above it the detail panel is a column.
- A third width, `20rem` (320 px), applies only to the Alert rows (#512): below it each cell of a row takes its own line, because at 200 % zoom on a phone no two cells fit one line.
- Density follows the pointer, not the width: `@media (pointer: coarse)` raises `--row-h`, `--control-h` and `--tab-h` to 44 px. A desktop at 200% zoom keeps compact controls; a phone gets touch-size targets. The 24 px WCAG 2.2 minimum (2.5.8) holds everywhere: the smallest target is a 24 px row.
- The layout works from 320 px wide and at 200% zoom with no horizontal page scroll. Long unbroken text (IDs, URLs, JSON) uses `overflow-wrap: anywhere`. A wide table scrolls inside its own panel, never the page.

## Motion

- `--duration-fast`: `120ms`. `--duration-panel`: `160ms`. `--ease`: `cubic-bezier(0.2, 0, 0, 1)`.
- Hover and press of buttons, nav items, tabs and rows: `background-color`, `color` and `border-color` transitions at `--duration-fast` `--ease`.
- The detail panel (#462) slides in when it is inserted: a CSS `@keyframes` from `translate: var(--space-2) 0; opacity: 0` to rest, at `--duration-panel` `--ease`. It closes with no animation. Nothing else moves, scales or fades.
- `@media (prefers-reduced-motion: reduce)`: `transition: none` and `animation: none` on everything (one global rule), except the delayed reveal of "Checking your session…", which is a `visibility` step, not motion, and is exempted by its own rule.
- Motion is CSS only. Svelte `transition:`, `in:`, `out:` and `animate:` directives are not used.

## Browser surfaces

- `::selection`: `--color-accent-subtle` background, `--color-text` text.
- `:root`: `accent-color: var(--color-accent)` (checkboxes and facet radios), `caret-color: var(--color-text)`.
- Scroll regions: `scrollbar-color: var(--color-border) transparent`; the sidebar uses `var(--color-chrome-hover) transparent`.
- Links: `--color-text`, underlined, `text-underline-offset: 0.15em`. Nav items and tabs are the only links without an underline.

## CSP and markup rules

The CSP is `default-src 'self'` with only the hashed bootstrap script (ADR 0033). These follow from it:

- No `style=` attribute and no Svelte `style:` directive. State shows through classes, `[hidden]`, `aria-*` and `data-*` attributes styled in CSS. Histogram bar heights (#462) therefore cannot be inline styles: #471 draws them with 16 height classes, not uPlot.
- One exception (#464): the waterfall's per-row geometry (`--depth`, `--start`, `--width`) is continuous data that no fixed class set can hold. A Svelte action sets those three custom properties with `node.style.setProperty`, which the CSP allows (it governs markup and `setAttribute("style")`, not the CSSOM), as today's page and uPlot do. Nothing else uses it: colours, states and every other size stay in classes and tokens.
- No `<style>` in `<svelte:head>` and no compiler option that injects CSS at runtime (`css: "injected"`). Component `<style>` blocks are fine: the build extracts them to files.
- No `{@html}`, no images or fonts by `data:` URL, no request to another host.
- `[hidden] { display: none !important; }` is global.
- SvelteKit's `#svelte-announcer` gets the `.visually-hidden` declarations in the global stylesheet, so it stays available to screen readers, and the build removes its inline style (ADR 0033 point 9).
- The global stylesheet is one file imported by the root layout and is part of the first load; keep it near its current size (about 10 KiB). The budget is 155 KiB for the first load and 305 KiB for all JS and CSS (#87 decision 4), enforced by `cargo test -p tinyobserve-telemetry-ui`.
- No icons. Dots are CSS `::before` circles.

## Components

Shared primitives are global classes in the one global stylesheet. Pages add Svelte components for their own structures.

| Component | Markup | Spec |
|---|---|---|
| Panel | `<section class="panel">` or any element with `.panel` | `--color-panel` background, 1 px `--color-panel-border`, `--radius`, `--shadow-panel`, padding `--space-3`. A panel that scrolls (filters, the row table's scroll region, detail) has `overflow: auto` and `min-height: 0`. Panels never nest. |
| Toolbar | `<div class="page-head">` | A panel: see App shell, Toolbar. |
| Primary button | `<button class="button-primary">` | `--color-accent` background, `--color-on-accent` text, `--weight-bold`, `--text-md`, height `--control-h`, inline padding `--space-3`, `--radius`, no visible border. Hover and active: `--color-accent-hover`. One per view. |
| Secondary button | `<button class="button">` | `--color-panel` background, `--color-text`, `--weight-medium`, 1 px `--color-border`, same size. Hover `--color-surface`, active `--color-surface-strong`. |
| Sidebar button | `<button class="button-chrome">` | Styled as a nav item (see App shell): transparent, `--color-chrome-muted`, no border. Only in the sidebar and the phone top bar. |
| Busy button | Any button with `aria-busy="true"` | Text changes to the busy label ("Signing in…"). The handler ignores presses while busy. Do not set `disabled`: it drops focus. No spinner. |
| Range fields | `RangeFields`, a Svelte component placed in the toolbar | The Time range select and the Custom From and To fields of Logs, Metrics and Traces. One definition, specified under App shell, Range fields (#464). |
| Field | `<div class="field">` with `<label>`, the control, optional `<p class="hint" id>` | Label above the control, `--text-sm`, `--weight-medium`, `--color-text`, gap `--space-1`. Hint `--text-sm` `--color-text-muted`, linked with `aria-describedby`. Never a placeholder as the label. |
| Text input, select | `<input>`, `<select>` | Height `--control-h`, inline padding `--space-2`, `--color-panel` background, 1 px `--color-border`, `--radius`, `--text-md`. Query, token, keys and IDs use `--font-mono` `--text-sm`. |
| Field error | `<p class="field-error" id role="alert">` after the control | Always rendered, empty when there is no error, so filling it is announced. `--text-sm`, `--color-danger`. Text starts with "Error: ". On error the control gets `aria-invalid="true"`, a `--color-danger` border, and the error id in `aria-describedby`. To repeat the same error, clear the text first, then set it. |
| Notice | `<div class="notice">` | Neutral information inside a panel. `--color-surface` background, no border, `--radius`, padding `--space-2` `--space-3`, `--text-md`, `--leading`, max width `--measure`. The Alert note under Status line is a `<p class="notice">`. |
| Error panel | `<div class="error-panel" role="alert">` with `<h2 tabindex="-1">`, one `<p>`, optional button | `--color-danger-subtle` background, 1 px `--color-danger` border, `--radius`, padding `--space-3`, gap `--space-2`, max width `--measure`. Heading `--text-md` `--weight-bold` `--color-text`. |
| Status line | `<p class="status" role="status" aria-atomic="true">` | Polite live region for loading and result counts. `--text-sm`, `--color-text-muted`. One per page. On Logs and Metrics opened from an Alert, a `<p class="notice">` right after the status line, inside the same panel, reads "Opened from an Alert. This page cannot show: …." It shows when the list of items is non-empty. The items come from the Alert link's `missing` parameter, joined by "; ", for example `pod=(none)`, `data before 2026-11-08 10:00:00`, `Step 5 s`. When the Alert's aggregation is not offered, Metrics appends it, for example `Aggregation Sum`. The notice is not a live region: the same sentence joins the status line as visually hidden text when loading ends, after a result or a failure, not while loading. Submitting the search form clears both, and on Metrics so does any edit to the query. Try again keeps the visible note, and the hidden copy rejoins the status line when loading ends. |
| Column label | `<span class="label">`, `<th scope="col">` | See Typography. Left aligned, numbers right aligned. |
| Severity | `<span class="sev sev-warn">WARN</span>` | See Severity. |
| Data row | Page-defined (`<tr>`, `<li>`) | See Row table. |
| Visually hidden | `.visually-hidden` | `position: absolute; width: 1px; height: 1px; margin: -1px; padding: 0; overflow: hidden; clip-path: inset(50%); white-space: nowrap;` |
| Skip link | `<a class="skip-link" href="#content">` | Visually hidden until focused. On focus: fixed at `--space-2` from the top-left, `z-index: calc(var(--z-overlay) + 1)`, `--color-panel` background, `--color-text`, 1 px `--color-border`, `--radius`, `--shadow-overlay`, height `--control-h`, inline padding `--space-3`. |
| Focus target | `[tabindex="-1"]` (headings, `<main>`) | No ring when focused from script: `[tabindex="-1"]:focus { outline: none; }`. |

Every interactive element has these states:

- Focus: `:focus-visible { outline: var(--focus-width) solid var(--color-focus); outline-offset: var(--focus-offset); }`, the same in the sidebar and the work area. Never remove it without this replacement. Rows and tabs draw it inside (`outline-offset: calc(-1 * var(--focus-width))`) because their container clips the outside.
- Hover and active: as in the table, through `--duration-fast` color transitions only.
- Disabled: avoid. Prefer a working control that explains what is wrong when used, or a busy label. If a control must be disabled, use the `disabled` attribute and `opacity: var(--opacity-stale)`.
- Loading: the status line says so. Previous results stay at `--opacity-stale` with `aria-busy="true"` on their container. No spinner.

## Severity

Severity and state are a dot plus a word, so color is never the only cue.

- `.sev`: `display: inline-flex; align-items: center; gap: var(--space-2)`, `--text-md`, `--color-text`, `--leading-tight`, `white-space: nowrap`. `::before` is the dot: empty content, `--dot-size` square, `border-radius: 50%`, `flex: none`, background set by the modifier.
- In a table, the severity column has a fixed width of `calc(var(--dot-size) + var(--space-2) + 6ch)`, so it never changes width between rows. The Logs row table uses the `5rem` level column of `--rows-columns` instead (#462).
- The word comes from the data in uppercase. It is never recolored.

| `severity_number` | Word | Class | Dot |
|---|---|---|---|
| 0 | `severity_text` in uppercase, cut to 5 characters, or `UNSET` when empty | `.sev-debug` | `--color-sev-debug` |
| 1 to 4 | `TRACE` | `.sev-debug` | `--color-sev-debug` |
| 5 to 8 | `DEBUG` | `.sev-debug` | `--color-sev-debug` |
| 9 to 12 | `INFO` | `.sev-info` | `--color-sev-info` |
| 13 to 16 | `WARN` | `.sev-warn` | `--color-sev-warn` |
| 17 to 20 | `ERROR` | `.sev-error`, word `--weight-bold` | `--color-sev-error` |
| 21 to 24 | `FATAL` | `.sev-fatal`: the word is a badge, `--color-danger` fill, `--color-on-danger` text, `--weight-bold`, inline padding `--space-1`, `--radius-sm` | `--color-sev-error` |

The ranges are the OpenTelemetry severity numbers and match the `min_severity` values of the search API. A non-severity state (a span error, a Dashboard threshold) uses the same markup with `.sev-error`, `.sev-warn` or `.sev-ok` (`--color-ok`) and a word such as "OK", "Warn", "Critical".

## App shell

The root layout renders the shell around every signed-in page. Before sign-in the sidebar (desktop) or the top bar (phone) holds the wordmark only. States, copy and focus are in `sign-in-and-shell.md`.

```html
<a class="skip-link" href="#content">Skip to content</a>
<header class="shell-header">
  <span class="wordmark">tinyobserve</span>
  <nav class="shell-nav" aria-label="Pages">
    <a href="/" aria-current="page">Logs</a> <a href="/metrics">Metrics</a>
    <a href="/traces">Traces</a> <a href="/dashboards">Dashboards</a>
    <a href="/alerts">Alerts</a>
  </nav>
  <button type="button" class="button-chrome">Sign out</button>
</header>
<div class="shell-alert" role="alert" hidden></div>
<main id="content" class="page" tabindex="-1">
  <div class="page-head"><h1 tabindex="-1">Logs</h1> [page controls] </div>
  [page panels]
</main>
```

The `<header>` is the banner landmark in both layouts (wordmark, navigation, Sign out), so it is not an `<aside>`. The wordmark is text only, not a link.

### Desktop (60rem and up)

```
x: 0        200 212                                                      W-12  W
   +---------+-------------------------------------------------------------+
   |         |                                                             |  12
   |tinyobs. | +---------------------------------------------------------+ |
   |         | | Logs   [query ...........................] [range] [Go] | |  44 toolbar panel
   |#Logs####| +---------------------------------------------------------+ |
   | Metrics |                                                             |   8 gap
   | Traces  | +---------------------------------------------------------+ |
   | Dashbo. | | page panels                                             | |
   |         | |                                                         | |
   |         | +---------------------------------------------------------+ |
   |Sign out |                                                             |  12
   +---------+-------------------------------------------------------------+
```

- Sidebar (`.shell-header`): `position: fixed`, `inset-block: 0`, `inset-inline-start: 0`, width `--sidebar-w`, `--color-chrome`, `display: flex; flex-direction: column`, padding `--space-3` block and `--space-2` inline, `overflow-y: auto`. No border: the slate against the ground is the edge in both themes.
- Wordmark: height `--toolbar-h`, inline padding `--space-3`, centered vertically, "tinyobserve" in `--text-md` `--weight-bold` `--color-chrome-text`. Its box lines up with the toolbar panel (both start at y 12 and are 44 px tall).
- Nav: a column, gap `--space-1`, margin-block-start `--space-2`. Each link: full sidebar inner width (184 px), height `--control-h`, inline padding `--space-3`, `--radius`, `--text-md`, `--weight-medium`, `--color-chrome-muted`, no underline. Hover: `--color-chrome-hover` background, `--color-chrome-text`. Current (`aria-current="page"`): `--color-accent` background, `--color-on-accent` text, `--weight-bold`. Focus: the ring outside the link (2 px offset), on the slate.
- Nav hrefs (#463): a link to another page carries the current page's time range query (`range`, plus `from` and `to` for Custom); the current page's link, Dashboards and Alerts stay bare. `aria-current` compares the path only.
- No stale range (#464): the links carry the range of the page on screen only. Logs, Metrics and Traces publish their range while they are shown and clear it when they go away, so on the Dashboards list, the error page or any page that sets no range, every nav link is bare. The trace ID and `span` of an open trace (`/traces/<id>`) are never carried.
- Sign out: the sidebar button, styled exactly as a nav item at rest and on hover, left-aligned text, at the bottom (`margin-block-start: auto`), full inner width.
- Work area: `body` has `padding-inline-start: var(--sidebar-w)`. `<main class="page">` is a flex column, `min-height: 100dvh`, padding `--space-3`, gap `--space-2`. The work area scrolls with the document, so navigation resets scroll as SvelteKit expects. A page that needs panels with their own scroll (Logs, #462) gives its own wrapper a height; see Page panels.
- At 1280 px the work area content is 1056 px wide (x 212 to 1268); at 1440 px it is 1216 px (x 212 to 1428).

### Phone (below 60rem, including 320 and 390 px)

```
+------------------------------------+
| tinyobserve              Sign out  |  44 top bar, --color-chrome
+--------+--------+--------+---------+
|  Logs  | Metrics| Traces |Dashboards| Alerts  32 tabs (44 coarse), 5 equal shares
|########|        |        |         |  current cell: accent fill
+--------+--------+--------+---------+
| 8                                  |
| +--------------------------------+ |
| | Logs                           | |  44 toolbar panel
| +--------------------------------+ |
| +--------------------------------+ |  8 gap
| | page panels, one column        | |
```

- The header is in normal flow (not fixed or sticky). Grid areas `"wordmark signout" "nav nav"`, columns `1fr auto`, `--color-chrome`.
- Top bar: height `--toolbar-h` (44 px). Wordmark with inline padding `--space-3`. Sign out on the right, height `--control-h`, inline margin-end `--space-2`, styled as a nav item. With a coarse pointer it is 44 px and fills the bar.
- No menu button. The contract's phone sketch names a menu, but the five pages fit one tab row at 320 px and Sign out fits in the top bar, so a menu would hide one item behind an extra tap. The tab row is the menu.
- Tabs: `display: flex; flex-wrap: wrap` with `flex: 1 0 0` on each link, so every tab has an equal share and never less than its own text, 1 px `--color-chrome-hover` top border. Each link fills its cell: centered text, height `--tab-h`, `--text-sm`, `--weight-medium`, inline padding `--space-1`, `--color-chrome-muted`. Hover: `--color-chrome-hover`, `--color-chrome-text`. Current: `--color-accent` fill, `--color-on-accent`, `--weight-bold`, the same cue as the desktop sidebar. Focus ring inside the cell. At 320 px the five tabs share one row and "Dashboards" in bold 12 px fits. From 60rem the sidebar sets `flex-wrap: nowrap` and `flex: none`. A larger text size wraps the cells to two rows instead of overflowing.
- Work area: `<main class="page">` is a flex column with padding `--space-2`, gap `--space-2`, normal document scroll, no fixed height. At 320 px panels are 304 px wide; at 390 px, 374 px.

### Toolbar

- `.page-head` is a panel: `--color-panel`, 1 px `--color-panel-border`, `--radius`, `--shadow-panel`. Flex row that wraps, `align-items: center`, column gap `--space-2`, row gap `--space-1`, `min-height: var(--toolbar-h)`, padding `--space-1` `--space-3`.
- Order, left to right: the page `<h1>` (`--text-xl`, `--weight-bold`, `tabindex="-1"`, margin-inline-end `--space-2`), the query field (`flex: 1`, `min-width: 12rem`, `--font-mono` `--text-sm`), the time range select, the primary button. Page stories add the controls; a page without a query field puts its controls after the title, right-aligned (`margin-inline-start: auto` on the first control).
- On phones the controls wrap under the title; the query field takes the full row.
- The toolbar height is a minimum: a long title wraps and the toolbar grows. Nothing in it is cut or overflows. It is not sticky: it scrolls away with the page, which gives the rows the full screen height.
- Every page has a visible `<h1>` in the toolbar.

### Range fields (#464)

One component, `RangeFields`, renders the time range controls of Logs, Metrics and Traces. Today each route has its own copy of the markup and of the `.field-inline` CSS; #464 replaces the three with this one definition. Logs and Metrics must look and behave exactly as before: their layout criteria still pass unchanged.

Markup, rendered with no wrapper element, so every node is a direct child of `.page-head` and the toolbar rules below apply:

```html
<div class="field-inline">
  <label for="range">Time range</label>
  <select id="range" name="range" aria-describedby="range-hint (Custom only)">
    <option value="15m">Last 15 minutes</option> <option value="1h">Last 1 hour</option>
    <option value="6h">Last 6 hours</option> <option value="24h">Last 24 hours</option>
    <option value="7d">Last 7 days</option> <option value="31d">Last 31 days</option>
    <option value="custom">Custom</option>
  </select>
</div>
<!-- Custom only: -->
<p class="hint" id="range-hint">In your local time zone, Europe/Paris.</p>
<div class="field-inline"><label for="from">From</label><input type="datetime-local" id="from" name="from" step="1"></div>
<p class="field-error" id="from-error" role="alert"></p>
<div class="field-inline"><label for="to">To</label><input type="datetime-local" id="to" name="to" step="1"></div>
<p class="field-error" id="to-error" role="alert"></p>
```

- Ids, names, labels, option values, option text and order are today's, because the e2e specs select by them. One page renders one `RangeFields`, so the ids stay unique.
- From and To carry `aria-invalid="true"` and `aria-describedby` pointing at their error only while it shows an error. The page supplies the error text ("Error: …", the Field error rules) and the field stays the first invalid field the page focuses.
- `.field-inline`: `display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-1); min-width: 0; max-width: 100%`. Label `--text-sm` `--weight-medium`. Select and inputs at their natural width, `min-width: 0; max-width: 100%`. Inputs and the select follow Text input, select.
- In the toolbar, the hint and both field errors take `flex-basis: 100%`; from `60rem` up they also take `order: 1`, so they sit on a row under the toolbar's controls. An empty field error takes no space (it leaves the flow), so the toolbar keeps 44 px until there is an error.
- `.field-inline` and these toolbar rules are global (one stylesheet), because the other toolbar fields (Message contains, Metric, Aggregation, Quantile) use `.field-inline` too. No route keeps a copy.
- Placement: after the page's own toolbar fields and before the primary button. Logs: Message contains, Range fields, Search. Metrics: Metric, Aggregation, Quantile, Range fields, Show chart. Traces has no query field, so the Time range field takes `margin-inline-start: auto` on desktop and Range fields and Search sit right-aligned after the `<h1>`.
- Phone: each `.field-inline` keeps label beside control and wraps under the title; From and To take a row each.
- Behaviour the pages share: choosing Custom while From is empty fills From and To with a window the page passes in (Logs and Traces: the window of the page's last accepted search, else the last hour, as today's page; Metrics: the last hour, as the #463 page). Every change to a range field publishes the range to the nav links at once (see No stale range under App shell). Pages can react to a change (Metrics reloads its names list).
- States: focus is the global ring; nothing is disabled; while Custom is not chosen, From, To and the hint are not rendered.

## Page panels

These panels are specified here so every page inherits them. #462 (Logs) builds the filter panel, the row table and the detail panel. The facet value rows (#470) start with Min. severity in #549; the histogram strip is built in #471. Traces and Metrics reuse the panels where they fit.

### Desktop arrangement of the Logs page (built in #462)

```
+------------------------------------------------------------------------+
| toolbar panel                                                    44+   |
+-------------+------------------------------------------+---------------+
| filters     | row table: status line (fixed)           | detail        |
| 200         |            column head (sticky)          | 320, on demand|
| own scroll  |            rows ... Load older logs      | own scroll    |
|             |            (own scroll)                  |               |
+-------------+------------------------------------------+---------------+
   all gaps 8 px; the whole arrangement is exactly one viewport tall
```

Height and scroll, desktop (60rem and up). This is the only place the page gets a fixed height; the shell stays as it is (`<main>` has `min-height`, the document scrolls):

- The page wraps its toolbar and panels in one element (the search `<form class="logs">`), a flex column with gap `--space-2`, `height: calc(100dvh - 2 * var(--space-3))` and `min-height: var(--panes-min-h)`. It fills `<main>`'s content box, so the document does not scroll.
- The toolbar is `flex: none` and keeps its natural height (it grows when it wraps).
- The bottom row (`.panes`) is `flex: 1 1 0; min-height: 0; display: flex; gap: var(--space-2); position: relative`. Its panels take its full height.
- Three elements scroll, each on its own: the filter panel, the row table's scroll region (`.rows-scroll`) and the detail panel. Nothing else does. A window shorter than `--panes-min-h` plus the padding scrolls the document as well.

Phone (below 60rem): no fixed height and no inner scroll. The form, the filter panel, the row table and the detail panel are in normal flow and the document scrolls, as in the shell.

The histogram strip (#471) goes between the toolbar and `.panes`. It needs no flex rule: it never shrinks below its content.

### Facets (filter panel built in #462, severity rows built in #549)

#462 builds the panel and fills it with today's filter fields:

- `<aside class="panel filters" aria-label="Filters">`, width `--facets-w`, `flex: none`, `overflow: auto`, `min-height: 0` on desktop. It holds one `<details>`: on desktop it is always open and its `<summary>` is `display: none`; on phones the summary shows and the details is closed by default.
- Its fields are `.field` blocks stacked with gap `--space-3`, each control full width.

#470 adds value rows with counts. The PO decided single-select: a facet is a radio group, not checkboxes, and choosing a row sets that filter and searches at once. #549 builds the first one, Min. severity; `logs-page.md`, "#549: severity counts in the filters", has the full spec.

- Each group is a `<fieldset>` with no border, padding or margin, rows stacked with no gap. Its `<legend>` looks like the panel's field labels (`--text-sm`, `--weight-medium`, margin-block-end `--space-1`), not the uppercase `.label`, so the panel has one label style. Groups and fields stack with gap `--space-3`.
- Each value is a `<label class="check">` row (shared with the Traces page: `display: flex; align-items: center; gap: var(--space-2)`, min height `--control-h`, `--text-md`) holding a native `type="radio"` (`accent-color` gives the accent), the value, one space, then the count in `--font-mono` `--text-sm` `--color-text-muted` pushed right with `margin-inline-start: auto`. No hover background, to keep the CSS small; the label is the whole row's click target.
- Counts use `toLocaleString("en-US")`. A partial count shows as `≥ 1,234`, with a `.hint` under the rows saying why; a failed count leaves the count empty, with a `.hint` saying the filter still works. Counts are part of each radio's name and are never announced in a live region.

### Histogram strip (#471)

`logs-page.md`, "#471: the histogram strip", has the full spec.

- A full-width panel, a `<section>` named by its first line: the count summary in `--text-md` `--color-text-muted` ("2,199 logs · 37 errors"), which is also the region's accessible name. Below it the bar area, `--histogram-h` tall.
- Bars: one per Step, each in a full-height column. The columns touch, and a 1 px inline margin on each bar leaves 2 px between bars. Top corners `--radius-sm`. The bar is `--color-bar`; the error and fatal part of the bar sits on top in `--color-sev-error`.
- Heights are 16 classes, `h1` to `h16`, each `k * --histogram-h / 16`, rounded up so any non-zero count shows at least one step. The error part is a child of its bar and uses the same classes.
- When the count stopped at the read budget, buckets it did not reach are full-height `--color-surface-strong` blocks, and the summary says the counts are minimums.
- Cursor (#720): pointing at a column, tapping it or moving to it with the keyboard frames the column in 1 px `--color-text` and shows a tooltip, for example "12-29 02:10–02:46 · 412 logs · 3 errors". `logs-page.md`, "Cursor and tooltip (#720)", has the full spec.
- Tooltip: `--color-panel`, 1 px `--color-border`, `--radius`, `--shadow-overlay`, `--text-sm` `--color-text`. It sits directly above the bar area, or below when there is no room above, so it covers no bar. It is at most two thirds of the bar area wide, or its full width when the bar area is at most `10rem` wide, and a class aligns it to the column's start, centre or end. It has no animation.
- Keyboard: the bar area is one Tab stop, `role="slider"` named "Logs over time", with the tooltip text as `aria-valuetext`. Left, Right, Home and End move from bar to bar. Escape hides the tooltip. With no bars it is not a control and not a Tab stop. It adds no live region, and pointer moves are not announced.
- Selection (#551): dragging over bars, or Shift with the arrow keys, selects a run of bars. A `--chart-line` line in `--color-text` directly under the bar area marks them, and the tooltip shows their span and totals. Releasing or Enter searches that range, Escape drops the selection, and the browser's Back button undoes a zoom. `logs-page.md`, "Drag to zoom (#551)", has the full spec.
- The strip is the only place with this tooltip and this selection.

### Row table (built in #462)

The rows are a list of buttons, not a `<table>`: each row must be one focus stop that opens the detail panel and, below 60rem, wraps onto several lines. `aria-selected` is not valid on a table row outside a grid, and a grid would need roving focus that today's page does not have.

```html
<section class="panel rows-panel" aria-label="Results">
  <p class="status" role="status" aria-atomic="true">Showing 100 logs, newest first. Times are in Europe/Paris.</p>
  <div class="rows-scroll">
    <div class="rows-head" aria-hidden="true"><span class="label">Time</span><span class="label">Level</span><span class="label">Service</span><span class="label">Message</span></div>
    <ol class="logs" aria-label="Logs, newest first">
      <li><button type="button" class="log-row" aria-expanded="false" aria-controls="log-detail">
        <time datetime="…">2026-11-29 14:03:27.512</time><span class="sev sev-error">ERROR</span><span class="svc">api</span><span class="msg">connection refused…</span>
      </button></li>
    </ol>
    [list footer: Load older logs / end note / error panel]
  </div>
</section>
```

- `.rows-panel`: `flex: 1; min-width: 0`, padding `0 var(--space-2)`. Desktop: a flex column; the status line is `flex: none`, padding-block `--space-1`; `.rows-scroll` is `flex: 1 1 0; min-height: 0; overflow: auto; scroll-padding-block-start: var(--row-h)` (a focused row is never hidden under the sticky head). Phone: block, no overflow.
- `.rows-head` (desktop only, `display: none` on phones): the same grid as a row, height `--row-h`, sticky (`position: sticky; top: 0; z-index: var(--z-sticky)`, `--color-panel` background), 1 px `--color-divider` bottom border. It is visual only; each row reads as its own text.
- `.log-row`, desktop: full width, `display: grid; grid-template-columns: var(--rows-columns); column-gap: var(--space-2); align-items: center`, padding `0 var(--space-2)` (so no cell padding eats a track), min height `--row-h`, `--leading-tight`, 1 px `--color-divider` bottom border, no other border, transparent background, text left aligned. Its own font is `--font-mono` `--text-sm` (the time cell and the `ch` of `--rows-columns`); `.sev`, `.svc` and `.msg` use `--font-sans` `--text-md`. Every cell is one line: `white-space: nowrap; overflow: hidden; text-overflow: ellipsis`; the severity cell never cuts.
- `.log-row`, phone: the narrow row of `logs-page.md`: a wrapping flex row, padding `--space-1` `--space-2`, the message on its own lines, 3 lines at most.
- Hover: `--color-surface`. Open (`aria-expanded="true"`): `--color-accent-subtle`. No colored side border. No column changes width.
- Focus: each row is its own Tab stop (parity with today's page); Enter, Space or a click opens the detail panel, and the same on the open row closes it. The focus ring is drawn inside the row.

### Detail panel (built in #462)

```html
<aside class="panel detail" id="log-detail" aria-labelledby="detail-title">
  <div class="detail-head">
    <h2 id="detail-title" tabindex="-1"><time …>2026-11-29 14:03:27.512</time> <span class="sev sev-error">ERROR</span> api</h2>
    <button type="button" class="button">Close</button>
  </div>
  <pre class="detail-message">full body</pre>
  <h3>Log attributes</h3><dl>…</dl>  <h3>Resource attributes</h3><dl>…</dl>  <h3>Details</h3><dl>…</dl>
</aside>
```

- Rendered only while a row is open (`{#if}`), so it slides in on insertion (see Motion). Width `--detail-w`, `flex: none`. One at a time: opening another row replaces its content.
- Head: a flex row, `align-items: flex-start`, gap `--space-2`. The heading is `--text-md` `--weight-bold` `--color-text`, `flex: 1`, `overflow-wrap: anywhere`; its time is `--font-mono` `--text-sm`. "Close" is a secondary button.
- Message: `<pre>`, `--font-mono` `--text-sm` `--color-text`, `white-space: pre-wrap; overflow-wrap: anywhere`, margin-block `--space-2`. A 10 KB body wraps fully, with no inner or page horizontal scroll.
- Groups: `<h3>` in `--text-sm` `--weight-bold` `--color-text`, margin-block-start `--space-3`. Each `<dl>` is a grid `minmax(6rem, 40%) 1fr`, column gap `--space-2`; each pair min height `--row-h` with a 1 px `--color-divider` bottom border. Keys `--font-mono` `--text-sm` `--color-text-muted`; values `--font-mono` `--text-sm` `--color-text`; both `overflow-wrap: anywhere`. Object and array values are a `<pre>` with the message's wrapping. An empty group shows "None" in `--color-text-muted`.
- Focus: opening moves focus to the heading (no ring, see Focus target). Close, or Escape while focus is in the panel or on a row, closes it and returns focus to the row that opened it. A new search that replaces the list closes it.
- 80rem and up: a column to the right of the row table, its own scroll (`overflow: auto; min-height: 0`). 60rem to 80rem: it overlays the right edge of the row table (`position: absolute` in `.panes`, `inset-block: 0`, `inset-inline-end: 0`, `z-index: var(--z-overlay)`, `--shadow-overlay`, own scroll), so the table keeps its width. Phone: a full-width panel in flow after the row table, no own scroll.

## How the other pages use the system

Constraints for the page stories, not page designs.

- **Metrics**: toolbar holds the metric field, aggregation, time range and the primary button. The chart is a panel; lines in `--color-series-1` to `-8` at `--chart-line`, grid `--color-grid`, axis text `--text-xs` `--color-text-muted` with tabular figures. uPlot comes from npm inside a Svelte component; its stylesheet is a file, never injected. Legend and value table are row tables. A legend sample shows its series through a class, `.slot-1` to `.slot-8`: colour `--color-series-N`, solid, dashed or dotted by slot, never an inline style (#463, `metrics-page.md`).
- **Traces**: results are a row table. The waterfall is a panel; bars are `--bar-height` tall in `--color-series-1` (not the accent), error spans in `--color-sev-error` and marked with the ERROR severity word. The span detail reuses the detail panel's look as a sticky column (#464, `traces-page.md`).
- **Dashboards**: Panels are `.panel` in a grid with `--space-2` gaps, one column on phones. Panel titles are column labels. Value tiles use `--text-value` in `--font-mono` and a state dot with a word.

## Tokens from older specs

The page specs (`logs-page.md`, `metrics-page.md`, `traces-page.md`, `dashboards-page.md`) were written against the pre-Svelte tokens, and rounds 1 and 2 of #461 changed some again. Where they conflict, this file wins:

| Old | Now |
|---|---|
| `--text-base` (1rem), round-1 `--text-md` 14 px | `--text-md` 13 px |
| `--text-small` | `--text-sm` 12 px (mono data, errors, hints) or `--text-xs` 11 px (column labels) |
| `--text-title` (1.25rem), round-1 `--text-xl` 18 px | `--text-xl` 15 px |
| `--target` (44 px everywhere), round-1 `--control-h` 32 px | `--control-h` 28 px, `--row-h` 24 px, `--tab-h` 32 px; 44 px only with a coarse pointer |
| `--radius` 0.375rem, round-1 0.25rem, round-2 3 px | `--radius` 6 px, `--radius-sm` 2 px |
| `--color-bg` as the data surface (white) | `--color-bg` is the ground; panels and inputs use `--color-panel` |
| `--color-border` as divider | `--color-divider` inside panels, `--color-panel-border` for panel edges. `--color-border` stays for control borders |
| `--content-max` | Removed: data uses the full width of the work area |
| `--header-h`, round-2 `--rail-w` 176 px | `--toolbar-h` 44 px (phone top bar too) and `--sidebar-w` 200 px |
| Round-2 `--color-chrome-accent`, `--color-chrome-border`, `--indicator` | Removed: current nav item and tab are accent fills; focus is `--color-focus` everywhere |
| `--color-accent` for links, link-styled buttons, the pressed metric-cell button | `--color-text` with an underline. The pressed state keeps `--weight-bold`, no underline and `aria-pressed` |
| `--color-accent` for waterfall bars | `--color-series-1` |
| Accent bottom border on the current nav link | Accent fill on the current nav item (sidebar) or tab (phone) |
| Selected row with an inset accent side border | `--color-accent-subtle` background plus `aria-selected` |
| Severity as colored text (`.sev .sev-error`), round-2 `.led` classes | Dot plus word in `--color-text`: `.sev .sev-error` |
| Round-2 `--color-sev-low`, `--led-size` | `--color-sev-debug`, `--dot-size` 7 px |
| "No shadows" | `--shadow-panel` on panels |
| Error panel 2 px left border | 1 px border on all sides, `--color-danger-subtle` background |
| "No animation and no transition" | Color transitions and the detail slide-in only, see Motion |
| Visually hidden page `<h1>` | Visible page `<h1>` in the toolbar |
| Sticky toolbar (round 2) | Not sticky; it scrolls with the document |
| Breakpoint `48rem` | `60rem` |

## Accessibility rules

The floor for every screen (WCAG 2.2 AA):

1. Every control has a visible `<label>`. Hints and errors attach through `aria-describedby`.
2. Everything works with a keyboard alone, in visual order, with a visible focus ring.
3. Targets are at least 24 px, and 44 px with a coarse pointer (`--control-h`, `--row-h`, `--tab-h`).
4. Each view has one `<h1>`. The document `<title>` is "<View> · tinyobserve".
5. Status changes go to the one `role="status"` region. Failures go to a `role="alert"` region or move focus to the error. A note that qualifies the shown result, such as what a page opened from an Alert cannot show, joins the status line as visually hidden text when loading ends.
6. Never convey meaning by color alone. Errors start with "Error: ", severities and states have a word next to the dot, the current nav item is bold as well as filled, links are underlined.
7. No horizontal page scroll at 320 px or at 200% zoom.
8. Contrast meets the tables above in both themes. 11 px column labels still need 4.5:1: use `--color-text-muted` or stronger.
9. `<meta name="viewport" content="width=device-width, initial-scale=1">`. Never block zoom.
10. `<html lang="en">`.

## Writing

- Plain words, short sentences, sentence case ("Load older logs"). Column labels are uppercased by CSS only; the source text stays sentence case, so screen readers read words, not letters.
- Buttons name the action: "Search", "Sign in", "Sign out", "Try again", "Close".
- Errors say what failed and what to do next.
- Busy labels end with the "…" character: "Signing in…", "Loading…".
- No em dash character anywhere in the UI text.

## Open questions

None.
