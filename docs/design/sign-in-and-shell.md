# Sign-in and app shell

Note: #502 adds Alerts as the fifth nav entry; the phone tabs are a wrapping flex row (design-system.md, App shell).

Note: round 3 (2026-12-06) moved the views onto the observability console direction the PO chose on #461 (200 px slate sidebar, 44 px toolbar panel, white panels on a light ground, 360 px sign-in panel). The flow, states, keyboard order, copy and the session check are unchanged.

Design spec for story #461, "Give the new UI its own look and a working sign-in" (#87). It uses the tokens, components and shell of `design-system.md`. It replaces the "Sign-in" section of `logs-page.md`. Session start follows the PO decision on #215 (option B): the app asks `GET /api/session` first and requests no data before it knows the answer.

## Job

When I open tinyobserve in a browser, I want to get to my telemetry with at most one token entry per browser, so I can start investigating without friction and without a console full of errors.

## Session check (ADR 0004 point 8)

- `GET /api/session`, read-only, same origin, cookie sent as usual (`Path=/api`). It always answers `200` with `{"signed_in": true}` or `{"signed_in": false}`, and `Cache-Control: no-store`. It never answers `401`, so a fresh browser logs nothing.
- The UI treats any other status, an unreadable body, or a network failure as "the check failed". It never treats that as "signed out".
- `POST /api/session` (sign in) and `DELETE /api/session` (sign out) are unchanged (ADR 0004).
- The non-secret `localStorage` flag `tinyobserve.signedIn = "1"` stays. It only chooses between the first-visit and the session-ended copy. It is set when the check or a sign-in says "signed in" and removed on sign-out. If storage is blocked, the flag reads as absent.

## Flow

1. The operator opens `/`, `/metrics`, `/traces` or `/dashboards`. Every path serves the same app (ADR 0033). The app shows the **Checking** view and calls `GET /api/session`.
2. The check answers:
   - `signed_in: true`: set the flag and show the shell with the page of the current path (step 4).
   - `signed_in: false`, flag absent: **Sign-in** view, no notice.
   - `signed_in: false`, flag set: **Sign-in** view, notice "Your session has ended. Enter the token again." Remove the flag.
   - Failed: **Check failed** view (exit: blocked). "Try again" returns to step 1 without reloading the page.
3. Sign-in view. The operator pastes the token and presses Sign in (or Enter).
   - `2xx`: set the flag and show the shell with the page of the current path. The URL does not change. Opening `/` lands on Logs.
   - `401`: field error, stay (exit: blocked until a correct token).
   - Network failure or another status: field error, stay.
4. Shell. The operator moves between pages with the nav (client-side navigation, no reload).
5. Sign out: `DELETE /api/session`.
   - `2xx`: remove the flag and show the Sign-in view with "You are signed out." The URL does not change.
   - Failure: a shell alert. The operator stays signed in.
6. Session ended while using a page: any data request a page makes that answers `401` shows the Sign-in view with "Your session has ended. Enter the token again." and removes the flag. After sign-in, the same path's page shows again and loads its data from the start.

Sign-in is a view state of the root layout, not a route: only the five page paths serve the app, so a `/sign-in` URL would 404 on reload.

## Views

All views share the frame of `design-system.md`, App shell: the slate sidebar on desktop, the slate top bar on phones. Before sign-in the frame holds the wordmark only: no nav, no Sign out, no tab row, no skip link. Keeping the frame means nothing jumps when the operator signs in: the nav and Sign out appear in a sidebar that was already there.

### Checking

- `<main id="content" aria-busy="true">` with one `<p class="boot-status">Checking your session…</p>`, in the position and width of the sign-in panel, `--text-md`, `--color-text-muted`, no panel around it.
- The text is hidden for the first 400 ms so a fast check shows no flash: `visibility: hidden` plus `animation: boot-reveal 0s 400ms forwards`, keyframe `to { visibility: visible; }`. This is not motion: the global reduced-motion rule must exempt it (`.boot-status` keeps its animation), or the text never shows for those users.
- Not a live region. Document title: "tinyobserve". No focusable element.

### Sign-in

Desktop (1280 x 800):

```
x: 0        200                     560                 920              1280
   +---------+----------------------------------------------------------------+
   |         |                                                                |
   |tinyobs. |                       ground --color-bg                        |
   |         |                                                                |
   |         |                     +--------------------+                     |
   |         |                     | Sign in            |  h1 15 px           |
   |         |                     | [You are signed    |  notice, when any   |
   |         |                     |  out.             ]|                     |
   |         |                     | Enter an API token |  intro              |
   |         |                     | from the ...       |                     |
   |         |                     | API token          |  label 12 px        |
   |         |                     | [****************] |  input 28, mono     |
   |         |                     | Error: That token..|  field error        |
   |         |                     | [     Sign in    ] |  primary 28         |
   |         |                     +--------------------+                     |
   |         |                     360 px panel, centred both ways            |
   +---------+----------------------------------------------------------------+
```

Phone (320 px):

```
+------------------------------------+
| tinyobserve                        |  44 top bar, no tabs
+------------------------------------+
|                                    |  24
| +--------------------------------+ |
| | Sign in                        | |  304 px panel, 8 px from each edge
| | ...                            | |
| +--------------------------------+ |
```

- `<main id="content">` for the Checking, Sign-in and Check-failed views: `display: grid`, `grid-template-columns: min(var(--card-max), 100%)`, `justify-content: center`, padding `--space-5` `--space-2` on phones (top-aligned, so the on-screen keyboard does not push the panel off screen). Desktop: `min-height: 100dvh`, `align-content: safe center`, padding `--space-3`, so the panel is centred both ways in the work area and falls back to top-aligned when it is taller than the window.
- Panel `<div class="signin-card">`: fills the one grid column (360 px, or the main's content width when narrower), a panel (`--color-panel`, 1 px `--color-panel-border`, `--radius`, `--shadow-panel`), padding `--space-4`. Children stack with `--space-3` gaps; the form's field and button too. Label to input: `--space-1`.
- Sizes: 360 px wide at 1280 and 1440 (centre x 740 at 1280, 820 at 1440); 304 px at 320; 360 px at 390 (x 15).
- Title: `<h1>` "Sign in", `--text-xl`, `--weight-bold`.
- Notice (signed out, session ended): `.notice` above the intro.
- Form: `<form novalidate>` (the app does its own empty check so the message matches the rest of the UI).
- Input: height `--control-h` (28 px, 44 px coarse), `type="password" id="token" name="token" autocomplete="current-password" autocapitalize="off" spellcheck="false" required`, full width, `--font-mono` `--text-sm`. `aria-describedby` lists the notice id when a notice shows and the error id when an error shows.
- Button: `<button type="submit" class="button-primary">`, full width, height `--control-h` (28 px, 44 px coarse). It is the only accent in the work area.

### Check failed

The same position, holding an error panel instead of the form. The `.signin-card` drops its panel styling here (no background, border, shadow or padding: `.signin-card:has(> .error-panel)`), so the error panel is the only box.

```
                 +--------------------------------------+
                 | Can't reach tinyobserve              |   h2 in the error panel, focused
                 | Check your connection, then try      |
                 | again.                               |
                 | [ Try again ]                        |   primary button
                 +--------------------------------------+
```

- The card holds a visually hidden `<h1>` "tinyobserve" (one `<h1>` per view) and the error panel (`role="alert"`). "Try again" is `button-primary` because it is the only action.
- Focus moves to the panel heading. "Try again" shows the busy label "Checking…" while the new check runs, instead of going back to the Checking view, so focus is not lost.
- Document title: "tinyobserve".

### Signed in (shell with an empty page)

Desktop (1280 x 800):

```
x: 0        200 212                                                  1268 1280
   +---------+---------------------------------------------------------+---+
   |         |                                                             |  y 0..12
   |tinyobs. | +---------------------------------------------------------+ |  y 12..56
   |         | | Logs                                                    | |  toolbar panel
   |#Logs####| +---------------------------------------------------------+ |  nav y 64
   | Metrics |                                                             |  y 56..64 gap
   | Traces  | +---------------------------------------------------------+ |  y 64
   | Dashbo. | | This page is being rebuilt. It returns in a later       | |  empty page panel
   |         | | update.                                                 | |
   |         | +---------------------------------------------------------+ |
   |Sign out |                                                             |  y 760..788
   +---------+-------------------------------------------------------------+
```

- Sidebar, wordmark, nav and Sign out: `design-system.md`, App shell, Desktop. Measured at 1280 x 800: sidebar x 0, 200 x 800; wordmark cell y 12 to 56; nav links x 8, 184 x 28, at y 64, 96, 128 and 160; Sign out 184 x 28 at y 760.
- Toolbar panel: x 212, y 12, 1056 x 44 at 1280; 1216 x 44 at 1440. In this story it shows the page `<h1>` only. The query field, time range select and primary button are slots that the page stories (#462 to #465) fill; this story renders no placeholder control, because a control that does nothing is a dead end for keyboard and screen-reader users.
- Empty page panel: a `.panel` with the class `empty`, starting 8 px under the toolbar, full work-area width, height of its content. Text in `--text-md`, `--leading`, `--color-text-muted`, max line length `--measure`.
- All five nav entries are present and each points to its route with its `<h1>` (Logs, Metrics, Traces, Dashboards or Alerts) and the empty page panel. The shell is final; each page story replaces the empty panel of its route without touching the shell. pages.spec.js opens all five paths and expects their `<h1>`.
- The empty page text is temporary and never reaches main: the switch to main happens only at parity (#87 decision 7).
- Document title: "<Page> · tinyobserve".

Phone (320 x 640): top bar y 0 to 44 (wordmark, Sign out 28 px on the right); tabs y 45 to 77, five tabs of equal share, never under their text width, 32 px tall; toolbar panel x 8, y 85, 304 x 44 (374 at 390); empty page panel from y 137, 304 px wide. Details: `design-system.md`, App shell, Phone.

### Sidebar item states

| State | Desktop nav item, Sign out | Phone tab |
|---|---|---|
| Rest | `--color-chrome-muted` text, `--weight-medium`, transparent | same |
| Hover | `--color-chrome-hover` background, `--color-chrome-text` | same |
| Current (`aria-current="page"`, links only) | `--color-accent` fill, `--color-on-accent` text, `--weight-bold`, `--radius` | `--color-accent` fill of the whole cell, `--color-on-accent`, `--weight-bold` |
| Focus | 2 px `--color-focus` ring, 2 px outside the item, on the slate | 2 px `--color-focus` ring inside the cell; the current tab's ring uses `--color-chrome-text`, because `--color-focus` is invisible on the accent fill |
| Busy (Sign out only) | Label "Signing out…", `aria-busy="true"`, presses ignored | Top bar Sign out, same |

## States

| State | What the operator sees | Focus |
|---|---|---|
| Fresh browser, check pending | Frame with the wordmark only. After 400 ms, "Checking your session…". | Nothing focused |
| Fresh browser, `signed_in: false`, no flag | Sign-in panel, no notice. Title "Sign in · tinyobserve". | Token input (moved by script once the view renders) |
| `signed_in: false`, flag set | Sign-in panel with notice "Your session has ended. Enter the token again." | Token input. The notice is in its description, so it is read with the field |
| Check failed (network) | Error panel "Can't reach tinyobserve" / "Check your connection, then try again." / Try again | Panel heading |
| Check failed (other status or bad body) | Error panel "Can't check your session" / "tinyobserve answered with an error. Check the tinyobserve logs, then try again." / Try again | Panel heading |
| Retrying the check | The same panel, button reads "Checking…" and ignores presses | Stays on the button |
| Empty submit | Field error "Error: Enter a token." No request. | Token input, text selected |
| Submitting (busy) | Button reads "Signing in…", `aria-busy="true"`, ignores presses. Input stays editable. | Unchanged |
| Wrong token (`401`) | Field error "Error: That token was not accepted. Check it against api.tokens in the tinyobserve config." Input keeps its value, gets `aria-invalid="true"` and a `--color-danger` border. | Token input, text selected |
| Network failure or other status on sign-in | Field error "Error: Can't reach tinyobserve. Check your connection, then try again." | Token input, text selected |
| Signed in | Shell, page of the current path. Input cleared. | Page `<h1>` (`tabindex="-1"`, no visible ring) |
| Navigating between pages | Client-side navigation. The current nav item moves. | SvelteKit default: focus resets to the top of the document and its announcer reads the new title |
| Signing out | Sign out reads "Signing out…", `aria-busy="true"`, ignores presses | Unchanged |
| Signed out | Sign-in panel with notice "You are signed out." Page state is dropped. | Token input |
| Sign-out failed | Shell alert: "Can't sign out. Check your connection, then try again." The page stays. The alert clears on the next sign-out attempt or navigation. | Stays on Sign out |
| Session ended during use | Sign-in panel with notice "Your session has ended. Enter the token again." | Token input |
| Hover, focus | Sidebar item states above; work-area controls per `design-system.md`. One focus color, `--color-focus`, everywhere, except the current phone tab, whose ring uses `--color-chrome-text`. | |
| Disabled | No control is ever disabled. Busy buttons say so in their label. | |

Shell alert: `<div class="shell-alert" role="alert">`, empty and `hidden` unless filled. When filled, it floats over the bottom of the work area so the frame does not shift: `position: fixed`, `z-index: var(--z-overlay)`, `--color-danger-subtle` background, 1 px `--color-danger` border, `--radius`, `--shadow-overlay`, `--text-md` `--color-text`, min height `--row-h`, padding `--space-2` `--space-3`, max width `--measure`. Desktop: `inset-block-end: var(--space-3)`, `inset-inline-start: calc(var(--sidebar-w) + var(--space-3))`. Phone: `inset-block-end` and `inset-inline` `--space-2`.

## Keyboard and screen reader

- Sign-in order: token input, Sign in. The frame has no focusable element. Enter in the input submits.
- Check-failed order: Try again.
- Shell order: Skip to content, Logs, Metrics, Traces, Dashboards, Sign out, then the page. Skip to content moves focus to `<main id="content" tabindex="-1">`. On phones the visual order is wordmark, Sign out, tabs; the DOM order (nav before Sign out) stays, which is the same order as the desktop sidebar. This is accepted: Sign out sits apart in the top bar's end, and moving it in the DOM would change desktop order too.
- Accessible names: nav landmark "Pages", links by their text, the current one with `aria-current="page"`. Sign out, Sign in and Try again by their text. The token input by its label "API token".
- Live regions: the field error (`role="alert"`, always in the DOM), the error panel (`role="alert"`) and the shell alert (`role="alert"`). The notice is not live: it shows with the view, and the input's description carries it. The Checking text is not live.
- SvelteKit's `#svelte-announcer` stays in the DOM, hidden by the global `.visually-hidden` declarations (ADR 0033 point 9; the build removes its inline style), and announces page titles on client-side navigation.
- Landmarks: one `<header>` (banner: the sidebar or the top bar), one `<nav>` (signed in only), one `<main>`.

## Copy

Unchanged from round 2.

| Element | Text |
|---|---|
| Wordmark | tinyobserve |
| Checking | Checking your session… |
| Sign-in heading | Sign in |
| Sign-in intro | Enter an API token from the tinyobserve config. This browser remembers it for 30 days, so you only enter it once. |
| Token label | API token |
| Sign-in button | Sign in / Signing in… |
| Empty token | Error: Enter a token. |
| Wrong token | Error: That token was not accepted. Check it against api.tokens in the tinyobserve config. |
| Sign-in network or other error | Error: Can't reach tinyobserve. Check your connection, then try again. |
| Signed-out notice | You are signed out. |
| Session-ended notice | Your session has ended. Enter the token again. |
| Check failed, network | Can't reach tinyobserve / Check your connection, then try again. |
| Check failed, server | Can't check your session / tinyobserve answered with an error. Check the tinyobserve logs, then try again. |
| Retry button | Try again / Checking… |
| Nav | Logs, Metrics, Traces, Dashboards |
| Sign out button | Sign out / Signing out… |
| Sign-out failure | Can't sign out. Check your connection, then try again. |
| Skip link | Skip to content |
| Empty page | This page is being rebuilt. It returns in a later update. |
| Titles | tinyobserve (checking, check failed) / Sign in · tinyobserve / Logs · tinyobserve / Metrics · tinyobserve / Traces · tinyobserve / Dashboards · tinyobserve |

## Implementation notes

Hints for the architect to check against the code.

Markup changes (the only ones):

1. `crates/telemetry-ui/src/lib/EmptyPage.svelte`: replace `<div class="notice">This page is being rebuilt. It returns in a later update.</div>` with `<div class="panel empty">This page is being rebuilt. It returns in a later update.</div>`. The text stays the same.
2. `crates/telemetry-ui/static/favicon.svg`: change the `rect` fill from `#2f6fde` to the accent `#4f5fe8`.

`+layout.svelte` needs no change. The sidebar is the existing `<header class="shell-header">`, restyled: fixed on the left on desktop, a two-row grid on phones. Its DOM order (wordmark, nav, Sign out) is the visual order top to bottom, and Sign out reaches the bottom with `margin-block-start: auto`. The shell alert, the sign-in card, the error panel and `<main class="page">` keep their elements and classes; only CSS changes.

CSS changes in `crates/telemetry-ui/src/app.css` (declare only the tokens the shell uses, as today):

- New values for `--color-*`, `--radius`, `--toolbar-h` (44 px), `--card-max` (360 px). New tokens: `--color-panel`, `--color-panel-border`, `--color-focus` at `#5b6cf0` in both themes, `--shadow-panel`, `--shadow-overlay`, `--sidebar-w`, `--z-overlay`. The work-area tokens get dark overrides; the chrome tokens do not.
- Removed: `--rail-w`, `--header-h`, `--space-7`, `--indicator`, `--z-header`, `--color-chrome-accent`, `--color-chrome-border`, the sidebar's `--color-focus` override, the sticky toolbar, and the dark-theme sidebar border rules.
- `body` background becomes the ground (`--color-bg`); inputs use `--color-panel`.
- The reduced-motion rule adds `animation: none`, and `.boot-status` is exempted so "Checking your session…" still appears.
- `--row-h`, `--dot-size`, `--tracking-label`, `.label`, `.sev` and the page panels wait for #462, which first renders a row.

Keep these exactly, because e2e tests or the accessibility contract rely on them:

- `<header class="shell-header">` as the banner landmark; `<nav class="shell-nav" aria-label="Pages">` with five `<a>` links "Logs", "Metrics", "Traces", "Dashboards", "Alerts" and `aria-current="page"` on the current one.
- `<button type="button" class="button-chrome">` "Sign out" / "Signing out…" with `aria-busy`.
- `<a class="skip-link" href="#content">` "Skip to content", only when signed in.
- `<div class="shell-alert" role="alert" hidden>`.
- `<main id="content">`, with `class="page" tabindex="-1"` in the shell.
- `<h1>` "Sign in"; `<div class="notice" id="signin-notice">`; `<label for="token">API token</label>`; the input `id="token"` with its `type`, `name`, `autocomplete`, `autocapitalize`, `spellcheck`, `required`, `aria-invalid` and `aria-describedby`; `<p class="field-error" id="token-error" role="alert">`; `<button type="submit" class="button-primary">` "Sign in" / "Signing in…"; `<form novalidate>`; `<div class="signin-card">`.
- The check-failed `<h1 class="visually-hidden">tinyobserve</h1>`, `<div class="error-panel" role="alert">`, `<h2 tabindex="-1">` and the "Try again" / "Checking…" button.
- `<p class="boot-status">` with `aria-busy="true"` on its `<main>`.
- The `<title>` strings, the copy table above, and EmptyPage's `<div class="page-head"><h1 tabindex="-1">`.
- No `style=`, no `style:`, and no new inline script (the CSP hash test expects exactly one).

## UI acceptance criteria

Behaviour (unchanged):

1. Fresh browser on `/`: no request other than the app's own files and `GET /api/session` before the sign-in panel shows. The console shows no error (#215).
2. Fresh browser: the sign-in panel shows with no notice, focus in "API token", title "Sign in · tinyobserve", no nav and no Sign out.
3. A check slower than 400 ms shows "Checking your session…", also under reduced motion. A faster one shows nothing before the panel.
4. With the session check failing, the error panel shows with its heading focused, and "Try again" reads "Checking…" while it runs, then recovers when the server is back.
5. Empty submit shows "Error: Enter a token." and sends no request. A wrong token shows the wrong-token error, `aria-invalid="true"`, a danger border, and selected text. Both errors are announced.
6. A correct token on `/` shows the shell with "Logs" current, the `<h1>` "Logs" focused, title "Logs · tinyobserve". On `/metrics` it shows Metrics. The URL does not change.
7. Reloading while signed in shows the page directly. The sign-in panel never flashes.
8. Clearing `localStorage` while the cookie is valid, then reloading, still shows the page.
9. Sign out shows "You are signed out." with focus in the input. Deleting the token from the config, then reloading, shows "Your session has ended. Enter the token again."
10. Keyboard only: the shell order is Skip to content, the five nav links, Sign out, page. Every focused element shows a ring, including in the sidebar.
11. No `style=` or `style:` in `src/`, no runtime-injected style, no web font, no image in the wordmark, no request to another host. `cargo test -p tinyobserve-telemetry-ui` passes.
12. `#svelte-announcer` is not visible and still exists in the DOM.

Look (round 3). CSS px from `getBoundingClientRect` or `getComputedStyle`, 0.5 px tolerance on sizes, fine pointer unless stated.

13. Desktop 1280 x 800, signed in: `<header>` at x 0, 200 x 800. `<main id="content">` starts at x 200 and is 800 px tall. The five nav links share x 8, are 184 x 28, and have five different y values. Sign out is 28 px tall and its bottom edge is 12 px above the viewport bottom. The current link has `font-weight` 600, background `rgb(79, 95, 232)` and color `rgb(255, 255, 255)`; another link has a transparent background.
14. Desktop, signed in: the toolbar (`.page-head`) is at x 212, y 12, 1056 x 44, has a 6 px border radius and a non-`none` `box-shadow`; its `<h1>` computes `font-size: 15px`, `font-weight: 600`; `body` computes `font-size: 13px`. The empty page panel (`.panel.empty`) starts at y 64. At 1440 x 900 the toolbar is 1216 px wide.
15. Desktop sign-in view: the panel is 360 px wide, its horizontal centre is x 740 (centre of x 200 to 1280) and its vertical centre is y 400. The token input and Sign in are 28 px tall. The `<header>` holds no link and no button.
16. Phone 320 x 640, signed in: no horizontal scroll. The `<header>`'s first row is 44 px tall. The five nav links are visible, share one y, have an equal share of the width (never under their text width) and are 32 px tall. Sign out is 28 px tall. The toolbar is at x 8 and 304 px wide. A 200-character Dashboard title wraps in the toolbar with no horizontal scroll.
17. Phone 390 x 844: the five tabs share the row, each at least as wide as its text, the toolbar 374 px wide, no horizontal scroll. Sign-in panel 360 px wide.
18. Phone 320, sign-in view: the panel is 304 px wide at x 8, 24 px below the top bar.
19. 200% zoom on a 1280 px window (640 CSS px): the phone layout (tabs, no sidebar), no horizontal scroll.
20. Coarse pointer (Chromium, `hasTouch` and `isMobile`): nav tabs, Sign out, the token input and Sign in are 44 px tall.
21. Light theme: `body` background `rgb(247, 248, 250)`, `<header>` `rgb(30, 31, 38)`, `.signin-card` `rgb(255, 255, 255)`, Sign in `rgb(79, 95, 232)`.
22. Dark theme: `body` `rgb(20, 21, 26)`, `<header>` `rgb(30, 31, 38)`, `.signin-card` `rgb(28, 29, 36)`, Sign in `rgb(79, 95, 232)` and 28 px tall. A dark-theme reload shows no white flash.
23. Focus: a focused nav link and the focused token input compute `outline-color: rgb(91, 108, 240)` and `outline-width: 2px`. Exception: the current phone tab computes `rgb(255, 255, 255)`.
24. Reduced motion: a nav link computes `transition-duration: 0s`.
25. Page stories, not this one: rows 24 px tall (44 coarse), column labels 11 px uppercase, a severity dot 7 px, facets 200 px, detail 320 px. The empty pages render none of them.

### e2e assertions that change

In `e2e/tests/app.spec.js`:

| Test | Today | Round 3 |
|---|---|---|
| "The dark theme paints the dark tokens" | body `rgb(18, 20, 24)`, header `rgb(23, 25, 29)`, button `rgb(126, 166, 255)` | body `rgb(20, 21, 26)`, header `rgb(30, 31, 38)`, button `rgb(79, 95, 232)`; height 28 unchanged |
| "The light theme paints the light tokens" | body `rgb(255, 255, 255)`, header `rgb(23, 25, 29)`, button `rgb(47, 111, 222)` | body `rgb(247, 248, 250)`, header `rgb(30, 31, 38)`, button `rgb(79, 95, 232)` |
| "The wide sign-in panel is 320 px, 64 px down, centered right of an empty rail" | width 320, y 64, centre x (176 + 1280) / 2 | Rename "The wide sign-in panel is 360 px, centred in the work area beside an empty sidebar"; width 360, centre x (200 + 1280) / 2, centre y 400 |
| "The wide shell is a 176 px rail beside a 36 px toolbar, …" | header width 176, main x 176, `borderLeftColor` `rgb(126, 166, 255)`, toolbar 36 px and sticky, scroll test | Rename "The wide shell is a 200 px sidebar beside a 44 px toolbar panel, …"; width 200, main x 200, current link `backgroundColor` `rgb(79, 95, 232)`, toolbar 44 px at x 212, y 12. Drop the sticky and scroll assertions |
| "A short wide screen keeps 28 px rail targets and scrolls the rail" | | Rename "rail" to "sidebar"; values unchanged |
| "The shell fits a 320 px screen with 32 px tabs and 28 px controls" | | Unchanged |
| coarse pointer | | Unchanged |

Add one test for criterion 23 (focus color). No selector changes: every role, label, id and text the specs use stays.

## Dependencies

- Tokens and components of `design-system.md`, which this story implements for the shell.
- `GET /api/session` (ADR 0004 point 8), already landed with this story.

## Out of scope

- The Logs, Metrics, Traces and Dashboards page content, including the facets, histogram strip, row table and detail panel (#462 onwards).
- A manual theme toggle.
- Sign-in throttling (rejected in ADR 0004).
