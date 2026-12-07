<script>
  import { onDestroy, tick, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { afterNavigate, beforeNavigate } from "$app/navigation";
  import { navigating, page } from "$app/state";
  import RangeFields from "../../lib/RangeFields.svelte";
  import { NETWORK_ERROR, TZ, between, encode, failure, millis, rowTime } from "../../lib/logs.js";
  import { request, session, takeResume } from "../../lib/session.svelte.js";
  import { fmtDuration, readTracesUrl, tracesParams, tracesQuery, trip } from "../../lib/traces.js";
  import { entry, isObsolete, oldLink, replaceUrl } from "../../lib/url.js";

  const CAP = 1000;
  const wide = new MediaQuery("(min-width: 60rem)");
  const plural = (n) => `${n.toLocaleString("en-US")} span${n === 1 ? "" : "s"}`;

  let form = $state(readTracesUrl(""));
  let errors = $state({});
  let moreOpen = $state(false);
  let rows = $state.raw([]);
  let services = $state.raw([]);
  let operations = $state.raw([]);
  let cursor = $state(null);
  let status = $state("Searching…");
  let empty = $state("");
  let error = $state("");
  let moreError = $state("");
  let loading = $state(false);
  let loadingMore = $state(false);
  let paged = $state(false);
  let heading = $state();
  let errorHeading = $state();
  let moreRetry = $state();
  let loadButton = $state();
  let endNote = $state();

  const attributeLines = $derived(form.attributes.split("\n").filter((line) => line.trim()).length);
  const hasMore = $derived(cursor !== null && rows.length < CAP);
  const names = { services: new Set(), operations: new Set() };
  let controller;
  let accepted = null;
  let acceptedParams = $state("");
  let written;
  let restored;

  const saved = navigating.type === "popstate" ? trip.lists.get(entry().index) : undefined;
  if (saved && saved.search === (page.shallow?.url ?? page.url).search && saved.generation === session.generation) {
    restored = saved;
    written = saved.search;
    form = { ...saved.form };
    moreOpen = attributeLines > 0;
    ({ rows, cursor, accepted, acceptedParams, status, empty, error, moreError, paged, services, operations } = saved);
    for (const name of services) names.services.add(name);
    for (const name of operations) names.operations.add(name);
  }

  onDestroy(() => controller?.abort());

  // A link, Back or Forward aborts the search in flight. One to the URL already shown changes nothing
  // the effect sees, so it reloads here.
  beforeNavigate((navigation) => {
    const { to, type } = navigation;
    if (!to) return;
    if (to.route.id !== page.route.id) controller?.abort();
    else if (type !== "goto") {
      controller?.abort();
      if (to.url.search === written) load(written, navigation);
    }
  });

  // One effect covers mount, the Traces link, Back and Forward: the URL differs from what the page last wrote.
  $effect(() => {
    const url = page.shallow?.url ?? page.url;
    if (oldLink(url) !== undefined || url.search === written) return;
    untrack(() => load(url.search));
  });

  afterNavigate(({ from, type, shallow }) => {
    if (type === "goto" && shallow) return;
    if (from?.route.id === "/traces/[id]") {
      const link = restored?.opener && document.querySelector(`a.trace-row[href^="/traces/${restored.opener}?"]`);
      (link || heading)?.focus();
    } else if (from?.route.id === "/traces" && (type === "link" || type === "popstate")) {
      heading?.focus({ preventScroll: type === "popstate" });
    }
  });

  function load(search, navigation) {
    written = search;
    restored = undefined;
    form = takeResume() ?? readTracesUrl(search);
    moreOpen = attributeLines > 0;
    begin(form, navigation);
  }

  function toRow(trace) {
    const root = trace.root;
    if (root?.service) names.services.add(root.service);
    if (root) names.operations.add(root.name);
    return {
      trace,
      date: new Date(millis(trace.start_unix_nano)),
      service: root?.service || "(no service)",
      noService: !root?.service,
      name: root ? root.name + (trace.incomplete ? " (incomplete)" : "") : "(root span missing)",
      noRoot: !root,
    };
  }

  async function reject(found) {
    errors = {};
    await tick();
    errors = found;
    if (found.attributes) moreOpen = true;
    await tick();
    document.getElementById(Object.keys(found)[0])?.focus();
  }

  function begin(filters, navigation) {
    const sent = $state.snapshot(filters);
    const found = tracesQuery(sent, Date.now());
    if (found.errors) return reject(found.errors);
    errors = {};
    return run(false, found.body, found.window, sent, navigation);
  }

  function loadOlder() {
    if (loading || cursor === null || !accepted) return;
    return run(true, { ...accepted.body, cursor }, accepted.window);
  }

  // The list as shown, for Back or Forward to this entry. A search in flight leaves none.
  function keep(from) {
    trip.lists.set(from.index, {
      search: written,
      generation: session.generation,
      form: $state.snapshot(form),
      rows,
      cursor,
      accepted,
      acceptedParams,
      status,
      empty,
      error,
      moreError,
      paged,
      services,
      operations,
      opener: null,
    });
  }

  function opened(id) {
    const list = trip.lists.get(entry().index);
    if (list) list.opener = id;
  }

  async function run(more, body, window, sent, navigation) {
    controller?.abort();
    const mine = (controller = new AbortController());
    const from = entry(navigation);
    loading = true;
    if (more) {
      moreError = "";
      loadingMore = true;
    } else {
      loadingMore = false;
      trip.lists.delete(from.index);
      empty = error = "";
      status = "Searching…";
    }
    try {
      const result = await request("/api/traces/search", encode(body), mine.signal, () => $state.snapshot(form), () => isObsolete(from));
      if (!result || mine.signal.aborted) return;
      if (result.error) {
        showError(failure(result.error), more);
        return keep(from);
      }
      if (!more) {
        accepted = { body, window };
        acceptedParams = tracesParams(sent).toString();
        const s = replaceUrl("?" + acceptedParams, from);
        if (s !== undefined) written = s;
      }
      render(result.data, body, more);
      keep(from);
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
    rows = [];
    cursor = null;
    paged = false;
    moreError = "";
    error = sentence;
    status = "The search did not work.";
    tick().then(() => errorHeading?.focus());
  }

  function render(data, body, more) {
    const added = data.traces.map(toRow);
    const hadFocus = document.activeElement === loadButton;
    rows = more ? [...rows, ...added] : added;
    paged = more;
    cursor = data.next_cursor;
    services = [...names.services].sort();
    operations = [...names.operations].sort();
    moreError = "";
    if (hadFocus && !hasMore) tick().then(() => endNote?.focus());

    if (!added.length && cursor !== null) {
      status = "No more matches in this stretch. Older traces may still match.";
    } else if (rows.length) {
      status = `Showing ${rows.length} ${rows.length === 1 ? "trace" : "traces"}, newest first. Times are in ${TZ}.`;
    } else {
      const range = between(body.start_unix_nano, body.end_unix_nano);
      empty = `Nothing matches these filters between ${range}. Try a wider time range or remove a filter.`;
      status = "No traces found.";
    }
  }
</script>

<svelte:head><title>Traces · tinyobserve</title></svelte:head>

<form
  class="traces"
  novalidate
  onsubmit={(event) => {
    event.preventDefault();
    begin(form);
  }}
>
  <div class="page-head">
    <h1 tabindex="-1" bind:this={heading}>Traces</h1>
    <RangeFields bind:form {errors} fill={() => accepted?.window ?? [Date.now() - 3600e3, Date.now()]} />
    <button type="submit" class="button-primary" aria-busy={loading && !loadingMore ? "true" : undefined}>Search</button>
  </div>

  <div class="panel options">
    <div class="field field-service">
      <label for="service">Service</label>
      <input
        type="text"
        id="service"
        name="service"
        list="trace-services"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        aria-describedby="service-hint"
        bind:value={form.service}
      />
      <datalist id="trace-services">
        {#each services as name}
          <option value={name}></option>
        {/each}
      </datalist>
      <p class="hint" id="service-hint">Exact service.name of a span. Leave empty for all services.</p>
    </div>
    <div class="field field-operation">
      <label for="operation">Operation</label>
      <input
        type="text"
        id="operation"
        name="operation"
        list="trace-operations"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        aria-describedby="operation-hint"
        bind:value={form.operation}
      />
      <datalist id="trace-operations">
        {#each operations as name}
          <option value={name}></option>
        {/each}
      </datalist>
      <p class="hint" id="operation-hint">Exact span name, for example GET /cart.</p>
    </div>
    <div class="field field-duration">
      <label for="min_ms">Min. duration (ms)</label>
      <input
        type="text"
        id="min_ms"
        name="min_ms"
        inputmode="decimal"
        autocomplete="off"
        aria-invalid={errors.min_ms ? "true" : undefined}
        aria-describedby={errors.min_ms ? "min_ms-hint min_ms-error" : "min_ms-hint"}
        bind:value={form.min_ms}
      />
      <p class="hint" id="min_ms-hint">Matches a span at least this long, not the whole trace.</p>
      <p class="field-error" id="min_ms-error" role="alert">{errors.min_ms ?? ""}</p>
    </div>
    <div class="field field-errors">
      <label class="check"><input type="checkbox" id="errors" name="errors" bind:checked={form.errors} />Only traces with errors</label>
    </div>
    <details class="more" bind:open={moreOpen}>
      <summary>{attributeLines ? `More filters (${attributeLines} active)` : "More filters"}</summary>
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
        ></textarea>
        <p class="hint" id="attributes-hint">
          One key=value per line, matched on one span. Put a value in quotes to match it as text. Quote a key that
          contains =, for example "flag=checkout.v2"=on.
        </p>
        <p class="field-error" id="attributes-error" role="alert">{errors.attributes ?? ""}</p>
      </div>
    </details>
  </div>

  <section class="panel rows-panel" aria-label="Results">
    <p class="status" role="status">{status}</p>
    {#if rows.length}
      <div class="rows-head" aria-hidden="true">
        <span class="label">Time</span><span class="label">Status</span><span class="label">Service</span>
        <span class="label">Root span</span><span class="label">Duration</span><span class="label">Spans</span>
      </div>
      <ol class="traces" aria-label="Traces, newest first" aria-busy={loading && !loadingMore ? "true" : "false"}>
        {#each rows as row}
          <li>
            <a class="trace-row" href="/traces/{row.trace.trace_id}?{acceptedParams}" onclick={() => opened(row.trace.trace_id)}>
              <time datetime={row.date.toISOString()}>{rowTime(row.date, wide.current)}</time>
              <span class="sev" class:sev-error={row.trace.error}>{row.trace.error ? "ERROR" : ""}</span>
              <span class="svc" class:muted={row.noService}>{row.service}</span>
              <span class="tname" class:muted={row.noRoot}>{row.name}</span>
              <span class="dur">{fmtDuration(row.trace.duration_nanos)}</span>
              <span class="spans">{plural(row.trace.span_count)}</span>
            </a>
          </li>
        {/each}
      </ol>
    {/if}
    {#if empty}
      <div class="notice">
        <h2>No traces found</h2>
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
            {loadingMore ? "Loading…" : "Load older traces"}
          </button>
        {:else}
          <p class="end-note" tabindex="-1" bind:this={endNote}>
            {cursor !== null
              ? "1,000 traces loaded. Narrow the time range or filters to see older ones."
              : "No older traces in this range."}
          </p>
        {/if}
      </div>
    {/if}
  </section>
</form>

<style>
  form.traces {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .page-head h1 {
    margin-inline-end: var(--space-2);
  }

  .options {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .field-service input,
  .field-operation input,
  textarea {
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  .check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--control-h);
    font-size: var(--text-md);
  }

  .check input {
    flex: none;
    width: 1.25rem;
    height: 1.25rem;
    margin: 0;
    padding: 0;
  }

  summary {
    display: list-item;
    align-content: center;
    min-height: var(--control-h);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }

  .more .field {
    padding-block-start: var(--space-3);
  }

  textarea {
    max-width: var(--measure);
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

  ol.traces {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  ol.traces[aria-busy="true"] {
    opacity: var(--opacity-stale);
  }

  .rows-head,
  .trace-row {
    column-gap: var(--space-2);
    font: var(--weight-regular) var(--text-sm) / var(--leading-tight) var(--font-mono);
  }

  .trace-row {
    display: grid;
    grid-template-columns: auto auto minmax(0, 1fr) auto;
    grid-template-areas:
      "time sev . dur"
      "svc name name spans";
    gap: var(--space-1) var(--space-2);
    min-height: var(--row-h);
    padding: var(--space-1) var(--space-2);
    border-bottom: var(--border-width) solid var(--color-divider);
    color: var(--color-text);
    text-decoration: none;
  }

  .trace-row:hover {
    background: var(--color-surface);
  }

  .trace-row:focus-visible {
    outline-offset: calc(-1 * var(--focus-width));
  }

  .trace-row time {
    grid-area: time;
  }

  .trace-row .sev {
    grid-area: sev;
    font-family: var(--font-sans);
  }

  .svc,
  .tname,
  .spans {
    min-width: 0;
    font-family: var(--font-sans);
    font-size: var(--text-md);
  }

  .svc {
    grid-area: svc;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tname {
    grid-area: name;
    display: -webkit-box;
    overflow: hidden;
    overflow-wrap: anywhere;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }

  .dur,
  .spans {
    text-align: right;
    white-space: nowrap;
  }

  .dur {
    grid-area: dur;
  }

  .spans {
    grid-area: spans;
  }

  .muted {
    color: var(--color-text-muted);
  }

  .rows-panel > .notice,
  .rows-panel > .error-panel {
    margin-block: var(--space-2);
  }

  .list-footer {
    display: grid;
    justify-items: stretch;
    gap: var(--space-2);
    padding-block: var(--space-3);
  }

  .end-note {
    color: var(--color-text-muted);
  }

  @media (min-width: 60rem) {
    .page-head h1 {
      margin-inline-end: auto;
    }

    .options {
      flex-flow: row wrap;
      align-items: flex-start;
    }

    .field-service {
      flex: none;
      width: 12rem;
    }

    .field-operation {
      flex: 1 1 14rem;
    }

    .field-duration {
      flex: none;
      width: 10rem;
    }

    .field-errors {
      margin-block-start: calc(var(--text-sm) * var(--leading) + var(--space-1));
    }

    .more {
      flex-basis: 100%;
    }

    .list-footer {
      justify-items: start;
    }

    .rows-head,
    .trace-row {
      display: grid;
      grid-template-columns: var(--traces-columns);
      grid-template-areas: none;
      align-items: center;
      padding: 0 var(--space-2);
    }

    .rows-head {
      height: var(--row-h);
      border-bottom: var(--border-width) solid var(--color-divider);
    }

    .rows-head .label {
      font-family: var(--font-sans);
    }

    .rows-head .label:nth-child(n + 5),
    .trace-row .dur,
    .trace-row .spans {
      text-align: right;
    }

    .trace-row time,
    .trace-row .svc,
    .trace-row .tname,
    .trace-row .dur,
    .trace-row .spans {
      grid-area: auto;
      display: block;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      -webkit-line-clamp: none;
      line-clamp: none;
    }

    .trace-row .sev {
      grid-area: auto;
    }
  }
</style>
