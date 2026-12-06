<script>
  import { onDestroy, tick, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { afterNavigate, beforeNavigate, goto } from "$app/navigation";
  import { page } from "$app/state";
  import LogDetail from "../lib/LogDetail.svelte";
  import { post, takeResume } from "../lib/session.svelte.js";
  import {
    DEFAULTS,
    NETWORK_ERROR,
    ROW_CAP,
    TZ,
    activeCount,
    between,
    check,
    encode,
    failure,
    jsonText,
    local,
    millis,
    parseExact,
    rangeParams,
    readUrl,
    reviveLogs,
    rowTime,
    severity,
    snapshot,
  } from "../lib/logs.js";

  const wide = new MediaQuery("(min-width: 60rem)");
  const RANGE_HINT = `In your local time zone, ${TZ}.`;
  const ATTRIBUTES_HINT =
    'One key=value per line, for example http.status_code=500. Put a value in quotes to match it as text. Quote a key that contains =, for example "flag=checkout.v2"=on.';

  let form = $state({ ...DEFAULTS });
  let errors = $state({});
  let phoneOpen = $state(false);
  let rows = $state.raw([]);
  let services = $state.raw([]);
  let cursor = $state(null);
  let status = $state("Searching…");
  let empty = $state("");
  let error = $state("");
  let moreError = $state("");
  let loading = $state(false);
  let loadingMore = $state(false);
  let paged = $state(false);
  let open = $state.raw(null);
  let opener;
  let fromInput = $state();
  let toInput = $state();
  let attributesInput = $state();
  let errorHeading = $state();
  let moreRetry = $state();
  let loadButton = $state();
  let endNote = $state();

  const active = $derived(activeCount(form));
  const hasMore = $derived(cursor !== null && rows.length < ROW_CAP);
  const names = new Set();
  let controller;
  let accepted = null;
  let written;
  let leaving = false;

  onDestroy(() => controller?.abort());

  // A search must not call goto while the user is leaving for another page.
  // The Logs link to the URL already shown changes nothing the effect sees, so it loads here.
  beforeNavigate(({ to, type }) => {
    if (!to) return;
    if (to.route.id !== page.route.id) {
      leaving = true;
      controller?.abort();
    } else if (type === "link" && to.url.search === written) load(written);
  });

  afterNavigate(() => (leaving = false));

  // One effect covers mount, the Logs link, Back and Forward: the URL differs from what the page last wrote.
  $effect(() => {
    const search = (page.shallow?.url ?? page.url).search;
    if (search === written) return;
    untrack(() => load(search));
  });

  function load(search) {
    written = search;
    form = takeResume() ?? readUrl(search);
    phoneOpen = activeCount(form) > 0;
    begin(form);
  }

  function toRow(log) {
    const date = new Date(millis(log.time_unix_nano));
    const [word, cls] = severity(log);
    const service = log.resource_attributes?.["service.name"];
    if (service !== undefined) names.add(String(service));
    const body = log.body;
    return {
      log,
      date,
      word,
      cls,
      service: service === undefined ? "(no service)" : String(service),
      noService: service === undefined,
      msg:
        body === null
          ? "(no message)"
          : (typeof body === "string" ? body : jsonText(body)).replace(/\s*[\r\n]+\s*/g, " "),
      noMessage: body === null,
    };
  }

  function pause(ms, signal) {
    return new Promise((done) => {
      const timer = setTimeout(done, ms);
      signal.addEventListener("abort", () => (clearTimeout(timer), done()), { once: true });
    });
  }

  async function errorMessage(response) {
    try {
      return (await response.json()).error || "";
    } catch {
      return "";
    }
  }

  // Resolves to null when the request was replaced or ended the session: the caller ignores it.
  async function request(body, signal) {
    const text = encode(body);
    const send = () => post("/api/logs/search", text, signal, () => $state.snapshot(form));
    let response = await send();
    if (response?.status === 503) {
      await pause(Math.min(Number(response.headers.get("retry-after")) || 1, 5) * 1000, signal);
      if (signal.aborted) return null;
      response = await send();
    }
    if (!response || signal.aborted) return null;
    const result = response.ok
      ? { data: parseExact(await response.text()) }
      : { error: { status: response.status, message: await errorMessage(response) } };
    if (signal.aborted) return null;
    if (result.data) reviveLogs(result.data);
    return result;
  }

  async function reject(found) {
    errors = {};
    await tick();
    errors = found;
    if (found.attributes) phoneOpen = true;
    await tick();
    ({ from: fromInput, to: toInput, attributes: attributesInput })[Object.keys(found)[0]]?.focus();
  }

  function begin(filters) {
    const sent = $state.snapshot(filters);
    const found = check(sent, Date.now());
    if (found.errors) return reject(found.errors);
    errors = {};
    return run(false, found.body, found.window, sent);
  }

  function loadOlder() {
    if (loading || cursor === null || !accepted) return;
    return run(true, { ...accepted.body, cursor }, accepted.window);
  }

  function toggle(row, button) {
    if (open === row) {
      open = null;
      return;
    }
    open = row;
    opener = button;
    tick().then(() => document.getElementById("detail-title")?.focus());
  }

  function close() {
    open = null;
    opener?.focus();
  }

  async function run(more, body, window, sent) {
    controller?.abort();
    const mine = (controller = new AbortController());
    loading = true;
    if (more) {
      moreError = "";
      loadingMore = true;
    } else {
      loadingMore = false;
      open = null;
      empty = error = "";
      status = "Searching…";
    }
    try {
      const result = await request(body, mine.signal);
      if (!result) return;
      if (result.error) return showError(failure(result.error), more);
      if (!more) {
        accepted = { body, window };
        const params = "?" + snapshot(sent);
        if (!leaving) {
          written = new URL(params, location.href).search;
          goto(params, { shallow: true, replace: true });
        }
      }
      render(result.data, body, more);
    } catch {
      if (!mine.signal.aborted) showError(NETWORK_ERROR, more);
    } finally {
      if (controller === mine) loading = loadingMore = false;
    }
  }

  function showError(sentence, more) {
    if (more) {
      moreError = sentence;
      tick().then(() => moreRetry?.focus());
      return;
    }
    open = null;
    rows = [];
    cursor = null;
    paged = false;
    moreError = "";
    error = sentence;
    status = "The search did not work.";
    tick().then(() => errorHeading?.focus());
  }

  function render(data, body, more) {
    const added = data.logs.map(toRow);
    const hadFocus = document.activeElement === loadButton;
    if (!more) open = null;
    rows = more ? [...rows, ...added] : added;
    paged = more;
    cursor = data.next_cursor;
    services = [...names].sort();
    moreError = "";
    if (hadFocus && !hasMore) tick().then(() => endNote?.focus());

    if (!added.length && cursor !== null) {
      status = "No more matches in this stretch. Older logs may still match.";
    } else if (rows.length) {
      status = `Showing ${rows.length} ${rows.length === 1 ? "log" : "logs"}, newest first. Times are in ${TZ}.`;
    } else {
      const range = between(body.start_unix_nano, body.end_unix_nano);
      empty = `Nothing matches these filters between ${range}. Try a wider time range or remove a filter.`;
      status = "No logs found.";
    }
  }

  function changeRange(value) {
    if (value !== "custom" || form.from) return;
    const [from, to] = accepted?.window ?? [Date.now() - 3600 * 1000, Date.now()];
    form.from = local(from);
    form.to = local(to);
  }
</script>

<svelte:head><title>Logs · tinyobserve</title></svelte:head>

<form
  class="logs"
  novalidate
  onsubmit={(event) => {
    event.preventDefault();
    begin(form);
  }}
>
  <div class="page-head">
    <h1 tabindex="-1">Logs</h1>
    <div class="field-inline field-text">
      <label for="text">Message contains</label>
      <input
        type="search"
        id="text"
        name="text"
        autocomplete="off"
        spellcheck="false"
        aria-describedby="text-hint"
        bind:value={form.text}
      />
      <p class="hint visually-hidden" id="text-hint">Ignores case. Only matches text messages.</p>
    </div>
    <div class="field-inline">
      <label for="range">Time range</label>
      <select
        id="range"
        name="range"
        aria-describedby={form.range === "custom" ? "range-hint" : undefined}
        bind:value={form.range}
        onchange={(event) => changeRange(event.currentTarget.value)}
      >
        <option value="15m">Last 15 minutes</option>
        <option value="1h">Last 1 hour</option>
        <option value="6h">Last 6 hours</option>
        <option value="24h">Last 24 hours</option>
        <option value="7d">Last 7 days</option>
        <option value="31d">Last 31 days</option>
        <option value="custom">Custom</option>
      </select>
    </div>
    {#if form.range === "custom"}
      <p class="hint" id="range-hint">{RANGE_HINT}</p>
      <div class="field-inline">
        <label for="from">From</label>
        <input
          type="datetime-local"
          id="from"
          name="from"
          step="1"
          aria-invalid={errors.from ? "true" : undefined}
          aria-describedby={errors.from ? "from-error" : undefined}
          bind:value={form.from}
          bind:this={fromInput}
        />
      </div>
      <p class="field-error" id="from-error" role="alert">{errors.from ?? ""}</p>
      <div class="field-inline">
        <label for="to">To</label>
        <input
          type="datetime-local"
          id="to"
          name="to"
          step="1"
          aria-invalid={errors.to ? "true" : undefined}
          aria-describedby={errors.to ? "to-error" : undefined}
          bind:value={form.to}
          bind:this={toInput}
        />
      </div>
      <p class="field-error" id="to-error" role="alert">{errors.to ?? ""}</p>
    {/if}
    <button type="submit" class="button-primary" aria-busy={loading && !loadingMore ? "true" : undefined}>Search</button>
  </div>

  <div class="panes">
    <aside class="panel filters" aria-label="Filters">
      <details
        open={wide.current || phoneOpen}
        ontoggle={(event) => {
          if (!wide.current) phoneOpen = event.currentTarget.open;
        }}
      >
        <summary>{active ? `Filters (${active} active)` : "Filters"}</summary>
        <div class="filter-fields">
          <div class="field">
            <label for="service">Service</label>
            <input
              type="text"
              id="service"
              name="service"
              list="services"
              autocomplete="off"
              autocapitalize="off"
              spellcheck="false"
              aria-describedby="service-hint"
              bind:value={form.service}
            />
            <datalist id="services">
              {#each services as name}
                <option value={name}></option>
              {/each}
            </datalist>
            <p class="hint" id="service-hint">Exact service.name. Leave empty for all services.</p>
          </div>
          <div class="field">
            <label for="severity">Min. severity</label>
            <select id="severity" name="severity" bind:value={form.severity}>
              <option value="">Any</option>
              <option value="trace">Trace and above</option>
              <option value="debug">Debug and above</option>
              <option value="info">Info and above</option>
              <option value="warn">Warn and above</option>
              <option value="error">Error and above</option>
              <option value="fatal">Fatal only</option>
            </select>
          </div>
          <div class="field">
            <label for="attributes">Attributes</label>
            <textarea
              id="attributes"
              name="attributes"
              rows="3"
              autocapitalize="off"
              spellcheck="false"
              aria-invalid={errors.attributes ? "true" : undefined}
              aria-describedby={errors.attributes ? "attributes-hint attributes-error" : "attributes-hint"}
              bind:value={form.attributes}
              bind:this={attributesInput}
            ></textarea>
            <p class="hint" id="attributes-hint">{ATTRIBUTES_HINT}</p>
            <p class="field-error" id="attributes-error" role="alert">{errors.attributes ?? ""}</p>
          </div>
        </div>
      </details>
    </aside>

    <section class="panel rows-panel" aria-label="Results">
      <p class="status" role="status">{status}</p>
      <div class="rows-scroll">
        {#if rows.length}
          <div class="rows-head" aria-hidden="true">
            <span class="label">Time</span><span class="label">Level</span><span class="label">Service</span>
            <span class="label">Message</span>
          </div>
          <ol
            class="logs"
            aria-label="Logs, newest first"
            aria-busy={loading && !loadingMore ? "true" : "false"}
            onkeydown={(event) => event.key === "Escape" && open && close()}
          >
            {#each rows as row}
              <li>
                <button
                  type="button"
                  class="log-row"
                  aria-controls="log-detail"
                  aria-expanded={open === row}
                  onclick={(event) => toggle(row, event.currentTarget)}
                >
                  <time datetime={row.date.toISOString()}>{rowTime(row.date, wide.current)}</time>
                  <span class="sev sev-{row.cls}"><span>{row.word}</span></span>
                  <span class="svc" class:muted={row.noService}>{row.service}</span>
                  <span class="msg" class:muted={row.noMessage}>{row.msg}</span>
                </button>
              </li>
            {/each}
          </ol>
        {/if}
        {#if empty}
          <div class="notice">
            <h2>No logs found</h2>
            <p>{empty}</p>
          </div>
        {/if}
        {#if error}
          <div class="error-panel" role="alert">
            <h2 tabindex="-1" bind:this={errorHeading}>The search did not work</h2>
            <p>{error}</p>
            <button type="button" class="button" onclick={() => begin(form)}>Try again</button>
          </div>
        {/if}
        {#if rows.length || cursor !== null || paged}
          <div class="list-footer">
            {#if moreError}
              <div class="error-panel" role="alert">
                <h2>The search did not work</h2>
                <p>{moreError}</p>
                <button type="button" class="button" bind:this={moreRetry} onclick={loadOlder}>Try again</button>
              </div>
            {:else if hasMore}
              <button type="button" class="button" bind:this={loadButton} onclick={loadOlder}>
                {loadingMore ? "Loading…" : "Load older logs"}
              </button>
            {:else}
              <p class="end-note" tabindex="-1" bind:this={endNote}>
                {cursor !== null
                  ? "5,000 logs loaded. Narrow the time range or filters to see older ones."
                  : "No older logs in this range."}
              </p>
            {/if}
          </div>
        {/if}
      </div>
    </section>
    {#if open}
      <LogDetail row={open} range={rangeParams(form)} onclose={close} />
    {/if}
  </div>
</form>

<style>
  form.logs {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .page-head h1 {
    margin-inline-end: var(--space-2);
  }

  .field-inline {
    min-width: 0;
    max-width: 100%;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
  }

  .field-inline label {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }

  .field-inline input,
  .field-inline select {
    width: auto;
    min-width: 0;
    max-width: 100%;
  }

  .page-head > .hint,
  .page-head > .field-error {
    flex-basis: 100%;
  }

  .page-head > .field-error:empty {
    position: absolute;
  }

  .field-text {
    flex: 1 1 100%;
  }

  .field-text input {
    flex: 1 1 100%;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  .panes {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  summary {
    min-height: var(--control-h);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }

  .filter-fields {
    display: grid;
    gap: var(--space-3);
    padding-block-start: var(--space-3);
  }

  textarea {
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    resize: vertical;
  }

  .rows-panel {
    min-width: 0;
    padding: 0 var(--space-2);
  }

  .status {
    padding-block: var(--space-1);
  }

  .rows-head {
    display: none;
  }

  ol.logs {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  ol.logs[aria-busy="true"] {
    opacity: var(--opacity-stale);
  }

  .rows-head,
  .log-row {
    column-gap: var(--space-2);
    font: var(--weight-regular) var(--text-sm) / var(--leading-tight) var(--font-mono);
  }

  .log-row {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: flex-start;
    row-gap: var(--space-1);
    width: 100%;
    height: auto;
    min-height: var(--row-h);
    padding: var(--space-1) var(--space-2);
    border: 0;
    border-bottom: var(--border-width) solid var(--color-divider);
    border-radius: 0;
    background: transparent;
    color: var(--color-text);
    text-align: left;
  }

  .log-row:hover {
    background: var(--color-surface);
  }

  .log-row[aria-expanded="true"] {
    background: var(--color-accent-subtle);
  }

  .log-row:focus-visible {
    outline-offset: calc(-1 * var(--focus-width));
  }

  .log-row time {
    max-width: 100%;
    overflow-wrap: anywhere;
  }

  .log-row .sev {
    flex: none;
    font-family: var(--font-sans);
  }

  .svc,
  .msg {
    min-width: 0;
    font-family: var(--font-sans);
    font-size: var(--text-md);
  }

  .svc {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .msg {
    display: -webkit-box;
    flex: 1 1 100%;
    overflow: hidden;
    overflow-wrap: anywhere;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    line-clamp: 3;
  }

  .muted {
    color: var(--color-text-muted);
  }

  .rows-scroll > .notice,
  .rows-scroll > .error-panel {
    margin-block: var(--space-2);
  }

  .list-footer {
    display: grid;
    justify-items: start;
    gap: var(--space-2);
    padding-block: var(--space-3);
  }

  .end-note {
    color: var(--color-text-muted);
  }

  @media (min-width: 60rem) {
    .page-head > .hint,
    .page-head > .field-error {
      order: 1;
    }

    form.logs {
      height: calc(100dvh - 2 * var(--space-3));
      min-height: var(--panes-min-h);
    }

    .field-text {
      flex: 1;
      flex-wrap: nowrap;
      min-width: 12rem;
    }

    .field-text input {
      flex: 1 1 0;
      min-width: 4rem;
    }

    .panes {
      flex: 1 1 0;
      flex-direction: row;
      position: relative;
      min-height: 0;
    }

    .filters {
      flex: none;
      width: var(--facets-w);
      min-height: 0;
      overflow: auto;
    }

    .filters summary {
      display: none;
    }

    .filter-fields {
      padding-block-start: 0;
    }

    .rows-panel {
      display: flex;
      flex: 1;
      flex-direction: column;
      min-height: 0;
    }

    .status {
      flex: none;
    }

    .rows-scroll {
      flex: 1 1 0;
      min-height: 0;
      overflow: auto;
      scroll-padding-block-start: var(--row-h);
    }

    .rows-head,
    .log-row {
      display: grid;
      grid-template-columns: var(--rows-columns);
      align-items: center;
      padding: 0 var(--space-2);
    }

    .rows-head .label {
      font-family: var(--font-sans);
    }

    .rows-head {
      position: sticky;
      top: 0;
      z-index: var(--z-sticky);
      height: var(--row-h);
      border-bottom: var(--border-width) solid var(--color-divider);
      background: var(--color-panel);
    }

    .log-row time,
    .svc,
    .msg {
      display: block;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      -webkit-line-clamp: none;
      line-clamp: none;
    }
  }
</style>
