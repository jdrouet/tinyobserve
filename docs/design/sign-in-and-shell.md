# Sign-in and app shell

Note: round 2 (2026-12-06) moved the views onto the Rack Front Panel chrome (176 px rail, 36 px toolbar, 320 px sign-in panel, 28 px controls) after the PO review on #461; the flow, states, keyboard order and copy are unchanged.

Design spec for story #461, "Give the new UI its own look and a working sign-in" (#87). It uses the tokens, components and shell of `design-system.md`. It replaces the "Sign-in" section of `logs-page.md`. Session start follows the PO decision on #215 (option B): the app asks `GET /api/session` first and requests no data before it knows the answer.

## Job

When I open tinyobserve in a browser, I want to get to my telemetry with at most one token entry per browser, so I can start investigating without friction and without a console full of errors.

## Session check (assumed API shape, for the architect to confirm)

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

Sign-in is a view state of the root layout, not a route: only the four page paths serve the app, so a `/sign-in` URL would 404 on reload.

## Views

All views share the chrome of `design-system.md`, App shell: the graphite rail on wide screens, the 40 px top bar on narrow ones. Before sign-in, the chrome holds the wordmark only: no nav, no Sign out, no tab row, no skip link. The data surface right of the rail (or under the top bar) holds the view.

### Checking

```
+-------------+------------------------------------------+
| tinyobserve |                                          |
|-------------|                                          |  64 px
|             |      Checking your session…              |  <- shown only after 400 ms
|             |                                          |
```

- `<main id="content" aria-busy="true">` with one `<p class="boot-status">Checking your session…</p>`. Position and width are those of the sign-in panel (top margin `--space-7` wide, `--space-5` narrow; `--card-max`), `--text-md`, `--color-text-muted`.
- The text is hidden for the first 400 ms so a fast check shows no flash: `visibility: hidden` plus `animation: boot-reveal 0s 400ms forwards`, with keyframe `to { visibility: visible; }`. This is not motion, so it stays under reduced motion.
- Not a live region: announcing it on every load is noise. Document title: "tinyobserve". No focusable element.

### Sign-in

Wide:

```
+-------------+--------------------------------------------------------------+
| tinyobserve |                                                              |  rail: wordmark only
|-------------|                                                              |
|             |                                                              |  --space-7 (64 px)
|             |            +--------------------------------+                |
|             |            | Sign in                        |                |  h1, --text-xl (15 px)
|             |            | +----------------------------+ |                |
|             |            | | You are signed out.        | |                |  notice, only when there is one
|             |            | +----------------------------+ |                |
|             |            | Enter an API token from the    |                |  intro, --text-md, --leading
|             |            | tinyobserve config. This       |                |
|             |            | browser remembers it for 30    |                |
|             |            | days, so you only enter it     |                |
|             |            | once.                          |                |
|             |            | API token                      |                |  label, --text-sm
|             |            | [****************************] |                |  input, 28 px, mono
|             |            | Error: That token was not ...  |                |  field error, when there is one
|             |            | [          Sign in           ] |                |  primary button, 28 px
|             |            +--------------------------------+                |
|             |                     320 px panel                             |
```

Narrow (320 px):

```
+------------------------------------+
| tinyobserve                        |  40 px top bar, no tabs
+------------------------------------+
|                                    |  --space-5 (24 px)
| +--------------------------------+ |
| | Sign in                        | |  296 px panel
| | ...                            | |
| +--------------------------------+ |
```

- Panel: `<main id="content">` holds `<div class="signin-card">`, width `min(var(--card-max), 100% - 2 * var(--space-3))`, centered in the data surface, top-aligned with top margin `--space-7` (64 px) wide and `--space-5` (24 px) narrow, `--color-bg` background, 1 px `--color-divider` border, `--radius`, padding `--space-4`. Children stack with `--space-3` gaps; the form's field and button also stack with `--space-3`. The label-to-input gap is `--space-1`.
- At 1280 px the panel is 320 px wide. At 320 px it is 296 px wide.
- Title: the `<h1>` "Sign in", `--text-xl` (15 px), `--weight-bold`.
- Form: `<form novalidate>` (the app does its own empty check so the message matches the rest of the UI).
- Input: height `--control-h` (28 px, 44 px coarse), `type="password" id="token" name="token" autocomplete="current-password" autocapitalize="off" spellcheck="false" required`, full width, `--font-mono` (a token is data). `aria-describedby` lists the notice id when a notice shows and the error id when an error shows.
- Button: `<button type="submit" class="button-primary">`, full width, height `--control-h` (28 px, 44 px coarse). It is the only accent on the screen.

### Check failed

The same panel, holding an error panel instead of the form:

```
                 +--------------------------------------+
                 | Can't reach tinyobserve              |   h2 in the error panel, focused
                 | Check your connection, then try      |
                 | again.                               |
                 | [ Try again ]                        |   primary button
                 +--------------------------------------+
```

- The panel holds a visually hidden `<h1>` "tinyobserve" (one `<h1>` per view) and the error panel (`role="alert"`). The panel's own heading is the visible one. "Try again" is the panel's button, styled `button-primary` because it is the only action.
- Focus moves to the panel heading. "Try again" shows the busy label "Checking…" while the new check runs, instead of going back to the blank Checking view, so focus is not lost.
- Document title: "tinyobserve".

### Signed in (shell with an empty page)

```
+-------------+--------------------------------------------------------------+
| tinyobserve | Logs                                                         |  36 px toolbar, h1 15 px
|-------------|--------------------------------------------------------------|
|#Logs        | +-------------------------------------------------+          |
| Metrics     | | This page is being rebuilt. It returns in a     |          |  notice, inset --space-3
| Traces      | | later update.                                   |          |
| Dashboards  | +-------------------------------------------------+          |
|             |                                                              |
|[ Sign out ] |                                                              |
+-------------+--------------------------------------------------------------+
```

- All four nav entries are present and each points to its route with the page head (`<h1>` Logs, Metrics, Traces or Dashboards) and the notice. The reasons:
  - The shell is final, and each page story then fills its own route without touching the shell or the nav.
  - pages.spec.js, which this story adds to the ported list, opens all four paths and expects their `<h1>`.
  - The old UI had all four, so the operator's muscle memory holds through the migration.
- The notice text is temporary and never reaches main: the switch to main happens only at parity (#87 decision 7).
- Document title: "<Page> · tinyobserve".
- Phone and desktop layouts: `design-system.md`, App shell.

## States

| State | What the operator sees | Focus |
|---|---|---|
| Fresh browser, check pending | Chrome with the wordmark only. After 400 ms, "Checking your session…". | Nothing focused |
| Fresh browser, `signed_in: false`, no flag | Sign-in panel, no notice. Title "Sign in · tinyobserve". | Token input (moved by script once the view renders) |
| `signed_in: false`, flag set | Sign-in panel with notice "Your session has ended. Enter the token again." | Token input. The notice is in its description, so it is read with the field |
| Check failed (network) | Error panel "Can't reach tinyobserve" / "Check your connection, then try again." / Try again | Panel heading |
| Check failed (other status or bad body) | Error panel "Can't check your session" / "tinyobserve answered with an error. Check the tinyobserve logs, then try again." / Try again | Panel heading |
| Retrying the check | The same panel, button reads "Checking…" and ignores presses | Stays on the button |
| Empty submit | Field error "Error: Enter a token." No request. | Token input, text selected |
| Submitting | Button reads "Signing in…", `aria-busy="true"`, ignores presses. Input stays editable. | Unchanged |
| Wrong token (`401`) | Field error "Error: That token was not accepted. Check it against api.tokens in the tinyobserve config." Input keeps its value, gets `aria-invalid="true"` and a `--color-danger` border. | Token input, text selected |
| Network failure or other status on sign-in | Field error "Error: Can't reach tinyobserve. Check your connection, then try again." | Token input, text selected |
| Signed in | Shell, page of the current path. Input cleared. | Page `<h1>` (`tabindex="-1"`, no visible ring) |
| Navigating between pages | Client-side navigation. The current nav item moves. | SvelteKit default: focus resets to the top of the document and its announcer reads the new title |
| Signing out | Sign out reads "Signing out…", `aria-busy="true"`, ignores presses | Unchanged |
| Signed out | Sign-in panel with notice "You are signed out." Page state is dropped. | Token input |
| Sign-out failed | Shell alert above the toolbar (wide: right of the rail; narrow: under the tabs): "Can't sign out. Check your connection, then try again." The page stays. The alert clears on the next sign-out attempt or navigation. | Stays on Sign out |
| Session ended during use | Sign-in panel with notice "Your session has ended. Enter the token again." | Token input |
| Hover, focus | `design-system.md` states. In the rail and top bar the focus ring is `--color-chrome-accent`; on the data surface it is `--color-focus`. | |
| Disabled | No control is ever disabled. Busy buttons say so in their label. | |

Shell alert: `<div class="shell-alert" role="alert">`, empty and `hidden` unless filled. When filled, it is a full-width bar of the data surface above the toolbar: `--color-danger-subtle` background, 1 px `--color-danger` bottom border, `--text-md` `--color-text`, `min-height: var(--row-h)`, padding `--space-1` `--space-3`. It is not sticky; the toolbar below it is.

## Keyboard and screen reader

- Sign-in order: token input, Sign in. The chrome has no focusable element. Enter in the input submits.
- Check-failed order: Try again.
- Shell order: Skip to content, Logs, Metrics, Traces, Dashboards, Sign out, then the page. Skip to content moves focus to `<main id="content" tabindex="-1">`.
- Accessible names: nav landmark "Pages", links by their text, the current one with `aria-current="page"`. Sign out, Sign in and Try again by their text. The token input by its label "API token". The wordmark image has `alt=""`.
- Live regions: the field error (`role="alert"`, always in the DOM), the error panel (`role="alert"`) and the shell alert (`role="alert"`). The notice is not live: it shows with the view, and the input's description carries it. The Checking text is not live.
- SvelteKit's `#svelte-announcer` stays in the DOM, visually hidden by the global CSS, and announces page titles on client-side navigation.
- Landmarks: one `<header>` (banner: the rail or the top bar), one `<nav>` (signed in only), one `<main>`. The rail stays a `<header>`, not an `<aside>`.

## Copy

Strings that exist on main are kept as they are.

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
| Empty page notice | This page is being rebuilt. It returns in a later update. |
| Titles | tinyobserve (checking, check failed) / Sign in · tinyobserve / Logs · tinyobserve / Metrics · tinyobserve / Traces · tinyobserve / Dashboards · tinyobserve |

## Affected surfaces

Hints for the architect to check against the code:

- `crates/telemetry-ui/src/app.css`: restyle to `design-system.md` round 2. New tokens the shell uses: `--rail-w`, `--toolbar-h`, `--tab-h`, `--space-7` at 4rem, plus the new values of the existing ones. Removed: `--content-max`. The chrome tokens move out of the dark override (one value for both themes). As today, declare only the tokens the shell uses; `--row-h`, `--led-size`, `--tracking-label` and the LED classes wait for the first page story that renders a row or a state.
- `crates/telemetry-ui/src/routes/+layout.svelte`: one markup change, see below. Everything else is CSS.
- `crates/telemetry-ui/src/lib/EmptyPage.svelte`: no change. Its `.page-head` becomes the toolbar through CSS.
- `crates/telemetry-ui/static/favicon.svg`: change the `rect` fill from `#1f55c6` to the accent `#2f6fde`.
- e2e: `app.spec.js` CSS assertions, listed below.

### Markup changes in +layout.svelte

1. Remove the `<img src="/favicon.svg" alt="" width="16" height="16" />` from `<span class="wordmark">`. The wordmark is the text "tinyobserve" only.

Nothing else changes. The rail is the existing `<header class="shell-header">` restyled: fixed on the left in wide, a two-row grid in narrow. Its DOM order (wordmark, nav, Sign out) is already the visual order top to bottom, and Sign out reaches the bottom of the rail with `margin-block-start: auto`. No wrapper element is added: the wide layout offsets the data surface with `padding-inline-start: var(--rail-w)` on `body`.

Keep these exactly, because e2e tests or the accessibility contract rely on them:

- `<header class="shell-header">` as the banner landmark; `<nav class="shell-nav" aria-label="Pages">` with four `<a>` links "Logs", "Metrics", "Traces", "Dashboards" and `aria-current="page"` on the current one.
- `<button type="button" class="button-chrome">` "Sign out" / "Signing out…" with `aria-busy`.
- `<a class="skip-link" href="#content">` "Skip to content", only when signed in.
- `<div class="shell-alert" role="alert" hidden>`.
- `<main id="content">`, with `class="page" tabindex="-1"` in the shell.
- `<h1>` "Sign in"; `<div class="notice" id="signin-notice">`; `<label for="token">API token</label>`; the input `id="token"` with its `type`, `name`, `autocomplete`, `autocapitalize`, `spellcheck`, `required`, `aria-invalid` and `aria-describedby`; `<p class="field-error" id="token-error" role="alert">`; `<button type="submit" class="button-primary">` "Sign in" / "Signing in…"; `<form novalidate>`.
- The check-failed `<h1 class="visually-hidden">tinyobserve</h1>`, `<div class="error-panel" role="alert">`, `<h2 tabindex="-1">` and the "Try again" / "Checking…" button.
- `<p class="boot-status">` with `aria-busy="true"` on its `<main>`.
- The `<title>` strings, the copy table above, and EmptyPage's `<div class="page-head"><h1 tabindex="-1">`.
- No `style=`, no `style:`, and no new inline script (the CSP hash test expects exactly one).

## UI acceptance criteria

Behaviour (unchanged from round 1):

1. Fresh browser on `/`: no request other than the app's own files and `GET /api/session` before the sign-in panel shows. The console shows no error (#215).
2. Fresh browser: the sign-in panel shows with no notice, focus in "API token", title "Sign in · tinyobserve", no nav and no Sign out.
3. A check slower than 400 ms shows "Checking your session…". A faster one shows nothing before the panel.
4. With the session check failing (server stopped or network blocked), the error panel shows with its heading focused, and "Try again" reads "Checking…" while it runs, then recovers when the server is back.
5. Empty submit shows "Error: Enter a token." and sends no request. A wrong token shows the wrong-token error, `aria-invalid="true"`, a danger border, and selected text. Both errors are announced by a screen reader.
6. A correct token on `/` shows the shell with "Logs" current and the `<h1>` "Logs" focused, and title "Logs · tinyobserve". On `/metrics` it shows Metrics. The URL does not change.
7. Reloading while signed in shows the page directly. The sign-in panel never flashes.
8. Clearing `localStorage` while the cookie is valid, then reloading, still shows the page (cookie-only resume).
9. Sign out shows "You are signed out." with focus in the input. Deleting the token from the config, then reloading, shows "Your session has ended. Enter the token again."
10. Keyboard only: the shell order is Skip to content, the four nav links, Sign out, page. Every focused element shows a ring, including on the rail.
11. No `style=` or `style:` in `src/`, no runtime-injected style, no web font, no image in the wordmark, no request to another host. `cargo test -p tinyobserve-telemetry-ui` passes (budget and no inline style).
12. `#svelte-announcer` is not visible and still exists in the DOM.

Look (round 2). Values in CSS px from `getBoundingClientRect` or `getComputedStyle`, with a 0.5 px tolerance on sizes. Fine pointer unless stated.

13. Wide, 1280 x 800, signed in: the `<header>` is at x 0, 176 px wide and 800 px tall. `<main id="content">` starts at x 176. The four nav links share one x, have four different y values, and are 28 px tall. Sign out is 28 px tall and its bottom edge is within 16 px of the viewport bottom. The current link has `font-weight` 600 and a left border color `rgb(126, 166, 255)`.
14. Wide, signed in: the toolbar (`.page-head`) is 36 px tall, the `<h1>` computes `font-size: 15px` and `font-weight: 600`, and `body` computes `font-size: 13px`. The toolbar computes `position: sticky`.
15. Wide, sign-in view: the panel is 320 px wide, its top is 64 px from the viewport top, its horizontal center is the center of the data surface (x 176 to 1280), and the token input and Sign in button are 28 px tall. The `<header>` holds no link and no button.
16. Narrow, 320 x 640, signed in: no horizontal scroll. The four nav links are visible, share one y, are 32 px tall and of equal width. Sign out is 28 px tall. The header's first row is 40 px tall. A 200-character Dashboard title wraps in the toolbar with no horizontal scroll.
17. Narrow at 200% zoom on a 1280 px window (640 CSS px): the narrow layout (tabs, no rail), no horizontal scroll.
18. Coarse pointer (Chromium, `hasTouch` and `isMobile`): nav tabs, Sign out, the token input and Sign in are 44 px tall.
19. Light theme: `body` background `rgb(255, 255, 255)`, `<header>` background `rgb(23, 25, 29)`, Sign in background `rgb(47, 111, 222)`.
20. Dark theme: `body` background `rgb(18, 20, 24)`, `<header>` background `rgb(23, 25, 29)` (unchanged), Sign in background `rgb(126, 166, 255)`, Sign in 28 px tall. A dark-theme reload shows no white flash.
21. Reduced motion: a nav link computes `transition-duration: 0s`.
22. Page stories, not this one: data rows are 24 px tall (44 px coarse), silk-screen labels compute 11 px uppercase, and an LED dot is 6 px. The empty pages render no row, so this story cannot assert them.

### e2e assertions that change

In `e2e/tests/app.spec.js`:

| Test | Today | Round 2 |
|---|---|---|
| "The dark theme paints the dark tokens" | `body` background `rgb(15, 18, 23)` | `rgb(18, 20, 24)` |
| same | Sign in height 32 | 28 |
| "The shell fits a 320 px screen with 32 px controls" | title | "The shell fits a 320 px screen with 32 px tabs and 28 px controls" |
| same | nav links one y, height 32 | unchanged |
| same | Sign out height 32 | 28 |
| same | no horizontal scroll, long Dashboard title | unchanged |

Assertions to add for criteria 13 to 21 (one test per criterion group is enough: wide shell, wide sign-in, light theme, coarse pointer). The coarse-pointer test needs Chromium: Firefox has no `isMobile`, so skip it there. No other spec asserts CSS, and no selector changes: every role, label, id and text the specs use stays.

## Dependencies

- Tokens and components of `design-system.md`, which this story implements.
- `GET /api/session` with the shape above. It must land with this story.

## Out of scope

- The Logs, Metrics, Traces and Dashboards page content.
- A manual theme toggle.
- Sign-in throttling (rejected in ADR 0004).
