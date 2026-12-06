# Sign-in and app shell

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

All views share the shell header (`design-system.md`, App shell). Before sign-in, the header holds the wordmark only: no nav, no Sign out, no skip link.

### Checking

```
+------------------------------------+
| [#] tinyobserve                    |
+------------------------------------+

        Checking your session…            <- shown only after 400 ms
```

- `<main id="content" aria-busy="true">` with one `<p class="boot-status">Checking your session…</p>`. Position and width are those of the sign-in card (top margin `--space-7` wide, `--space-4` narrow; `--card-max`), `--text-md`, `--color-text-muted`.
- The text is hidden for the first 400 ms so a fast check shows no flash: `visibility: hidden` plus `animation: boot-reveal 0s 400ms forwards`, with keyframe `to { visibility: visible; }`. This is not motion, so it stays under reduced motion.
- Not a live region: announcing it on every load is noise. Document title: "tinyobserve". No focusable element.

### Sign-in

Wide:

```
+--------------------------------------------------------------------------+
| [#] tinyobserve                                                          |  chrome header, wordmark only
+--------------------------------------------------------------------------+
                                                                              --space-7
                 +--------------------------------------+
                 | Sign in                              |   h1, --text-xl
                 | +----------------------------------+ |
                 | | You are signed out.              | |   notice, only when there is one
                 | +----------------------------------+ |
                 | Enter an API token from the          |   intro, --leading
                 | tinyobserve config. This browser     |
                 | remembers it for 30 days, so you     |
                 | only enter it once.                  |
                 |                                      |
                 | API token                            |   label
                 | [********************************]   |   input, full width
                 | Error: That token was not accepted…  |   field error, when there is one
                 |                                      |
                 | [            Sign in             ]   |   primary button, full width
                 +--------------------------------------+
```

- Card: `<main id="content">` holds `<div class="signin-card">`, `max-width: var(--card-max)`, centered, top margin `--space-7`, `--color-bg` background, 1 px `--color-divider` border, `--radius`, padding `--space-5`. Children stack with `--space-4` gaps. The label-to-input gap is `--space-1`.
- Narrow: the card fills the width minus `--space-3` inline margin, top margin `--space-4`, padding `--space-4`. At 320 px the card is 296 px wide.
- Form: `<form novalidate>` (the app does its own empty check so the message matches the rest of the UI).
- Input: `type="password" id="token" name="token" autocomplete="current-password" autocapitalize="off" spellcheck="false" required`, full width, `--font-mono` (a token is data). `aria-describedby` lists the notice id when a notice shows and the error id when an error shows.
- Button: `<button type="submit" class="button-primary">`, full width.

### Check failed

The same card, holding an error panel instead of the form:

```
                 +--------------------------------------+
                 | Can't reach tinyobserve              |   h2 in the error panel, focused
                 | Check your connection, then try      |
                 | again.                               |
                 | [ Try again ]                        |   primary button
                 +--------------------------------------+
```

- The card holds a visually hidden `<h1>` "tinyobserve" (one `<h1>` per view) and the error panel (`role="alert"`). The panel's own heading is the visible one. "Try again" is the panel's button, styled `button-primary` because it is the only action.
- Focus moves to the panel heading. "Try again" shows the busy label "Checking…" while the new check runs, instead of going back to the blank Checking view, so focus is not lost.
- Document title: "tinyobserve".

### Signed in (shell with an empty page)

```
+--------------------------------------------------------------------------+
| [#] tinyobserve   Logs  Metrics  Traces  Dashboards            [Sign out] |
|                   ====                                                    |
+--------------------------------------------------------------------------+
| Logs                                                                      |  page head, h1
| +-----------------------------------------------+                        |
| | This page is being rebuilt. It returns in a   |                        |  notice
| | later update.                                 |                        |
| +-----------------------------------------------+                        |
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
| Fresh browser, check pending | Header with wordmark. After 400 ms, "Checking your session…". | Nothing focused |
| Fresh browser, `signed_in: false`, no flag | Sign-in card, no notice. Title "Sign in · tinyobserve". | Token input (moved by script once the view renders) |
| `signed_in: false`, flag set | Sign-in card with notice "Your session has ended. Enter the token again." | Token input. The notice is in its description, so it is read with the field |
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
| Signed out | Sign-in card with notice "You are signed out." Page state is dropped. | Token input |
| Sign-out failed | Shell alert under the header: "Can't sign out. Check your connection, then try again." The page stays. The alert clears on the next sign-out attempt or navigation. | Stays on Sign out |
| Session ended during use | Sign-in card with notice "Your session has ended. Enter the token again." | Token input |
| Hover, focus | `design-system.md` states. In the header the focus ring is `--color-chrome-accent`. | |
| Disabled | No control is ever disabled. Busy buttons say so in their label. | |

Shell alert: `<div class="shell-alert" role="alert">`, empty and `hidden` unless filled. When filled, it is a full-width bar under the header: `--color-danger-subtle` background, 1 px `--color-danger` bottom border, `--text-md` `--color-text`, padding `--space-2` and the page's inline padding.

## Keyboard and screen reader

- Sign-in order: token input, Sign in. The header has no focusable element. Enter in the input submits.
- Check-failed order: Try again.
- Shell order: Skip to content, Logs, Metrics, Traces, Dashboards, Sign out, then the page. Skip to content moves focus to `<main id="content" tabindex="-1">`.
- Accessible names: nav landmark "Pages", links by their text, the current one with `aria-current="page"`. Sign out, Sign in and Try again by their text. The token input by its label "API token". The wordmark image has `alt=""`.
- Live regions: the field error (`role="alert"`, always in the DOM), the error panel (`role="alert"`) and the shell alert (`role="alert"`). The notice is not live: it shows with the view, and the input's description carries it. The Checking text is not live.
- SvelteKit's `#svelte-announcer` stays in the DOM, visually hidden by the global CSS, and announces page titles on client-side navigation.
- Landmarks: one `<header>`, one `<nav>` (signed in only), one `<main>`.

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

- `crates/telemetry-ui/src/app.html`: `<meta name="color-scheme" content="light dark">`.
- `crates/telemetry-ui/src/routes/+layout.svelte` (new): global stylesheet import, session check, the Checking / Sign-in / Check failed views, the shell header, nav and Sign out. `+layout.js` keeps `ssr = false`.
- `crates/telemetry-ui/src/routes/+page.svelte`, plus new `metrics/`, `traces/` and `dashboards/` routes: page head and notice.
- One global stylesheet under `src/` with the tokens, base rules and components of `design-system.md`, including the `#svelte-announcer` rule.
- `crates/telemetry-ui/static/favicon.svg`: change its fill from `#0b57d0` to the new accent `#1f55c6`, since it is now also the wordmark mark.
- API: `GET /api/session` in telemetry-api, and the ADR 0004 amendment.
- e2e: `pages.spec.js` joins the ported list. `app.spec.js` expects an `<h1>` "tinyobserve" at `/`, which becomes "Sign in". `sign-in.js` keeps working: label "API token", heading "Sign in", button "Sign in", `POST /api/session`.

## UI acceptance criteria

1. Fresh browser on `/`: no request other than the app's own files and `GET /api/session` before the sign-in card shows. The console shows no error (#215).
2. Fresh browser: the sign-in card shows with no notice, focus in "API token", title "Sign in · tinyobserve", no nav and no Sign out.
3. A check slower than 400 ms shows "Checking your session…". A faster one shows nothing before the card.
4. With the session check failing (server stopped or network blocked), the error panel shows with its heading focused, and "Try again" reads "Checking…" while it runs, then recovers when the server is back.
5. Empty submit shows "Error: Enter a token." and sends no request. A wrong token shows the wrong-token error, `aria-invalid="true"`, a danger border, and selected text. Both errors are announced by a screen reader.
6. A correct token on `/` shows the shell with "Logs" current and the `<h1>` "Logs" focused, and title "Logs · tinyobserve". On `/metrics` it shows Metrics. The URL does not change.
7. Reloading while signed in shows the page directly. The sign-in card never flashes.
8. Clearing `localStorage` while the cookie is valid, then reloading, still shows the page (cookie-only resume).
9. Sign out shows "You are signed out." with focus in the input. Deleting the token from the config, then reloading, shows "Your session has ended. Enter the token again."
10. Shell, wide: header is one 3rem row, sticky on scroll, current item bold with a 2 px bar. Narrow (320 px and 480 px): two header rows, four nav cells in one row, no horizontal scroll. At 200% zoom on a 1280 px window: the narrow layout, no horizontal scroll.
11. Coarse pointer (phone emulation): buttons, inputs and nav cells are 44 px tall. Fine pointer: 32 px.
12. Light and dark follow the OS setting with the values of `design-system.md`. A dark-theme reload shows no white flash.
13. Keyboard only: the shell order is Skip to content, the four nav links, Sign out, page. Every focused element shows a ring, including in the dark header.
14. No `style=` or `style:` in `src/`, no runtime-injected style, no web font, no request to another host. The bundle stays within the #87 budget.
15. `#svelte-announcer` is not visible and still exists in the DOM.

## Dependencies

- Tokens and components of `design-system.md`, which this story implements.
- `GET /api/session` with the shape above. It must land with this story.

## Out of scope

- The Logs, Metrics, Traces and Dashboards page content.
- A manual theme toggle.
- Sign-in throttling (rejected in ADR 0004).
