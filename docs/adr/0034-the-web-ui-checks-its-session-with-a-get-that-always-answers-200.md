# The web UI checks its session with a GET that always answers 200

Issues #461 and #215. A page that loads needs to know whether the browser is signed in. The cookie is HttpOnly, so the page cannot read it. Probing with an API call that answers 401 when signed out makes Chromium log a console error on every signed-out load.

## Decision

1. **Endpoint.** `GET /api/session` answers 200 with `{"signed_in":true}` or `{"signed_in":false}`. It never answers 401 and sends no `WWW-Authenticate` or `Set-Cookie`. Like every API reply it carries `Cache-Control: no-store`.
2. **Same check.** The boolean is the check that every other endpoint uses: constant-time token comparison, strict cookie parsing, a valid `Authorization: Bearer` header first, and the cookie only when no valid Bearer header is present (ADR 0004).
3. **Read-only.** The request changes no state, reads no body, needs no `Content-Type` and takes no in-flight permit. Other methods still answer 405, now with `Allow: GET, POST, DELETE`.
4. **CSRF.** `SameSite=Strict` stops the browser sending the cookie on a cross-site request. A same-site but cross-origin request may carry the cookie, but its page cannot read the JSON, because the server sends no `Access-Control-*` headers.
5. **Oracle.** With a Bearer header, the reply tells a caller whether a token is valid, unless the request also carries a valid session cookie: then an invalid Bearer header still gives `signed_in: true` through the cookie fallback. `POST /api/session` and Bearer search already tell the same, and ADR 0004 rejected throttling.

## Consequences

- The sign-in page resumes from the cookie alone, with no console error when signed out.
- `Content-Type: application/json` is required only on endpoints that change state or read a body.

## Considered Options

- **A `localStorage` "signed in" marker**: rejected. Cookie-only resume is lost when storage is cleared or blocked.
- **Answering 401 on GET**: rejected. Chromium logs it as a console error (#215).
