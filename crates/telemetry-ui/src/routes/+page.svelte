<script>
  import { onDestroy, tick, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { beforeNavigate } from "$app/navigation";
  import { page } from "$app/state";
  import RangeFields from "../lib/RangeFields.svelte";
  import { request, takeResume } from "../lib/session.svelte.js";
  import { entry, go, isObsolete, replaceUrl } from "../lib/url.js";
  import {
    DEFAULTS,
    NETWORK_ERROR,
    ROW_CAP,
    SEVERITY_VALUES,
    TZ,
    activeCount,
    barSpan,
    between,
    check,
    encode,
    failure,
    logRow,
    millis,
    rangeParams,
    readUrl,
    reviveLogs,
    rowTime,
    snapshot,
    zoomed,
  } from "../lib/logs.js";

  const wide = new MediaQuery("(min-width: 60rem)");

  let form = $state({ ...DEFAULTS });
  let errors = $state({});
  let phoneOpen = $state(false);
  let rows = $state.raw([]);
  let services = $state.raw([]);
  let cursor = $state(null);
  let status = $state("Searching…");
  let empty = $state("");
  let missing = $state(null);
  let error = $state("");
  let moreError = $state("");
  let loading = $state(false);
  let loadingMore = $state(false);
  let paged = $state(false);
  let open = $state.raw(null);
  let opener;
  let Detail = $state.raw(null);
  let detailLoad;
  let errorHeading = $state();
  let moreRetry = $state();
  let loadButton = $state();
  let endNote = $state();

  let counts = $state.raw(null);
  let countsFailed = $state(false);

  const PARTIAL = "Counts stop after 50,000 logs or 32 MiB read, so they are minimums.";
  const active = $derived(activeCount(form));
  const hasMore = $derived(cursor !== null && rows.length < ROW_CAP);
  const hint = $derived(
    countsFailed
      ? "Counts are not available. The filter still works."
      : counts?.partial
        ? PARTIAL
        : "",
  );
  let controller;
  let counting;
  let accepted = null;
  let written;

  const show = (n) => (n == null ? "" : (counts.partial ? "≥ " : "") + n.toLocaleString("en-US"));
  const word = (n, w) => `${show(n)} ${w}${n === 1 ? "" : "s"}`;
  const summary = $derived(
    countsFailed
      ? "Counts are not available."
      : counts
        ? `${word(counts.histogram.total, "log")} · ${word(counts.histogram.errors, "error")} · ${counts.span}${counts.partial ? ". " + PARTIAL : ""}`
        : "Counting…",
  );
  let shown = $state(null);
  let at = $state(null);
  const steps = $derived(counts?.histogram.steps ?? []);
  const last = $derived(steps.length - 1);
  // A selection runs from `anchor` to `shown`. `dragging` is true while the main button holds it.
  let anchor = $state(null);
  let dragging = $state(false);
  let area;
  const within = (i, a, b) => (i - a) * (i - b) <= 0;
  const label = (i, j) => {
    const counted = steps.filter((b, k) => b && within(k, i, j ?? i));
    const sum = (k) => counted.reduce((n, b) => n + b[k], 0);
    return `${barSpan(counts.range, i, j ?? i)} · ${counted.length ? `${word(sum(0), "log")} · ${word(sum(1), "error")}` : "not counted"}`;
  };
  const hide = () => {
    shown = anchor = null;
    dragging = false;
  };
  const column = (e) => {
    const { left, width } = area.getBoundingClientRect();
    return Math.max(0, Math.min(last, Math.floor(((e.clientX - left) / width) * steps.length)));
  };
  function press(e) {
    if (e.button || last < 0) return;
    anchor = shown = column(e);
    dragging = true;
    if (e.target !== tip) return;
    // This press replaces the tooltip, and Firefox moves the focus to the page when the pressed element is gone.
    e.preventDefault();
    area.focus({ preventScroll: true, focusVisible: false });
  }
  function drag(e) {
    if (!dragging) return;
    if (e.buttons & 1) shown = column(e);
    else hide();
  }
  function release(e) {
    if (!dragging || e.button) return;
    dragging = false;
    // The browser can merge or skip the last move, and target the pressed element for a release outside the window.
    shown = column(e);
    if (anchor !== shown && zoom()) return;
    anchor = null;
    if (!area.contains(document.elementFromPoint(e.clientX, e.clientY))) shown = null;
  }
  function zoom() {
    const search = zoomed(counts.sent, counts.range, anchor, shown);
    if (!search) return;
    hide();
    // After a failed search the URL can already hold this range, and the page must still load it.
    written = null;
    go(search, { reset: false });
    return true;
  }
  let tip;
  // A detached tooltip is harmless to measure, so nothing clears `tip`.
  const place = () => {
    if (!tip) return;
    tip.classList.remove("below");
    tip.classList.toggle("below", tip.getBoundingClientRect().top < 0);
  };
  const move = (i) => (at = shown = Math.max(0, Math.min(last, i)));
  function key(e) {
    if (last < 0 || dragging || e.ctrlKey || e.altKey || e.metaKey) return;
    if (e.key === "Enter" && anchor !== null) return zoom();
    const here = shown ?? at ?? last;
    const to = { ArrowLeft: here - 1, ArrowRight: here + 1, Home: 0, End: last }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    anchor = e.shiftKey ? (anchor ?? here) : null;
    move(to);
  }
  const max = $derived(Math.max(1, ...steps.map((b) => b?.[0] ?? 0)));
  const height = (n = 0) => "h" + Math.ceil((16 * n) / max);
  const submit = (e) => e.currentTarget.form.requestSubmit();
  const stop = () => {
    controller?.abort();
    counting?.abort();
  };

  onDestroy(stop);

  // A link, Back or Forward aborts the search and its counts in flight. One to the URL already shown
  // changes nothing the effect sees, so it reloads here.
  beforeNavigate((navigation) => {
    const { to, type } = navigation;
    if (!to) return;
    if (to.route.id !== page.route.id) stop();
    else if (type !== "goto") {
      stop();
      if (to.url.search === written) load(written, navigation);
    }
  });

  // One effect covers mount, the Logs link, Back and Forward: the URL differs from what the page last wrote.
  $effect(() => {
    const search = (page.shallow?.url ?? page.url).search;
    if (search === written) return;
    untrack(() => load(search));
  });

  function load(search, navigation) {
    written = search;
    missing = new URLSearchParams(search).get("missing");
    form = takeResume() ?? readUrl(search);
    phoneOpen = activeCount(form) > 0;
    begin(form, navigation);
  }

  async function reject(found) {
    errors = {};
    await tick();
    errors = found;
    if (found.attributes) phoneOpen = true;
    await tick();
    document.getElementById(Object.keys(found)[0])?.focus();
  }

  function begin(filters, navigation) {
    const sent = $state.snapshot(filters);
    const found = check(sent, Date.now());
    if (found.errors) return reject(found.errors);
    errors = {};
    return run(false, found.body, found.window, sent, navigation);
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
    loadDetail()
      .then(tick)
      .then(
        () => open === row && document.getElementById("detail-title")?.focus(),
        () => open === row && close(),
      );
  }

  // The detail panel is a separate chunk, fetched once rows show. A failed fetch is retried by the next click.
  function loadDetail() {
    detailLoad ??= import("../lib/LogDetail.svelte").then(
      (m) => (Detail = m.default),
      (e) => {
        detailLoad = undefined;
        throw e;
      },
    );
    return detailLoad;
  }

  function close() {
    open = null;
    opener?.focus();
  }

  async function run(more, body, window, sent, navigation) {
    controller?.abort();
    const mine = (controller = new AbortController());
    const from = entry(navigation);
    let handled = false;
    loading = true;
    if (more) {
      moreError = "";
      loadingMore = true;
    } else {
      loadingMore = false;
      open = null;
      empty = error = "";
      status = "Searching…";
      counting?.abort();
      counts = null;
      hide();
      at = null;
      countsFailed = false;
    }
    try {
      const result = await request("/api/logs/search", encode(body), mine.signal, () => $state.snapshot(form), () => isObsolete(from));
      if (!result || mine.signal.aborted) return;
      handled = true;
      if (result.data) reviveLogs(result.data);
      if (result.error) showError(failure(result.error), more);
      else {
        if (!more) {
          accepted = { body, window };
          const s = replaceUrl("?" + snapshot(sent), from);
          if (s !== undefined) written = s;
        }
        render(result.data, body, more);
      }
    } catch {
      if (!mine.signal.aborted) {
        handled = true;
        showError(NETWORK_ERROR, more);
      }
    } finally {
      if (controller === mine) loading = loadingMore = false;
    }
    if (handled && !more && controller === mine && !mine.signal.aborted && !isObsolete(from)) count(body, from, sent);
  }

  // Runs after the search settles, so it never holds up the rows or Load older. A failure only shows the hint.
  async function count(body, from, sent) {
    const mine = (counting = new AbortController());
    const fresh = () => counting === mine && !mine.signal.aborted && !isObsolete(from);
    try {
      const result = await request("/api/logs/counts", encode(body), mine.signal, () => $state.snapshot(form), () => isObsolete(from));
      if (!result || !fresh()) return;
      if (result.error) countsFailed = true;
      else {
        const [a, b] = [body.start_unix_nano, body.end_unix_nano].map((n) => new Date(millis(n)));
        const s = rowTime(a).slice(0, -7);
        const d = s.length > 5;
        result.data.span = s + "–" + rowTime(b, d).slice(d ? 5 : 0, -7);
        result.data.range = [a, b];
        result.data.sent = sent;
        counts = result.data;
        services = counts.services.top;
      }
    } catch {
      if (fresh()) countsFailed = true;
    }
  }

  function showError(sentence, more) {
    if (more) {
      moreError = sentence;
      // Moving the focus off the chart would drop an open selection.
      tick().then(() => anchor === null && moreRetry?.focus());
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
    const added = data.logs.map(logRow);
    const hadFocus = document.activeElement === loadButton;
    if (!more) open = null;
    rows = more ? [...rows, ...added] : added;
    paged = more;
    cursor = data.next_cursor;
    moreError = "";
    if (rows.length) loadDetail().catch(() => {});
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
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && hide()} onmousemove={drag} onmouseup={release} onscroll={place} onresize={place} />

<svelte:head><title>Logs · tinyobserve</title></svelte:head>

<form
  class="logs"
  novalidate
  onsubmit={(event) => {
    event.preventDefault();
    missing = null;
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
    <RangeFields bind:form {errors} fill={() => accepted?.window ?? [Date.now() - 3600e3, Date.now()]} />
    <button type="submit" class="button-primary" aria-busy={loading && !loadingMore ? "true" : undefined}>Search</button>
  </div>

  <section class="panel strip" aria-labelledby="strip-summary">
    <p id="strip-summary">{summary}</p>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
    <div class="bars" bind:this={area} role={last < 0 ? undefined : "slider"} tabindex={last < 0 ? -1 : 0}
      aria-label={last < 0 ? undefined : "Logs over time"} aria-valuemax={last < 0 ? undefined : last}
      aria-valuenow={last < 0 ? undefined : (at ?? last)} aria-valuetext={last < 0 ? undefined : anchor === null || dragging ? label(at ?? last) : "Selected " + label(at, anchor)}
      onfocus={() => last >= 0 && move(shown ?? at ?? last)} onblur={hide} onmouseleave={() => anchor === null && hide()} onmousedown={press} onkeydown={key}>
      {#each steps as b, i}<span class:on={shown === i} class:sel={anchor !== null && !(dragging && anchor === shown) && within(i, anchor, shown)}
        onmouseenter={() => anchor === null && (shown = i)}
        ><i class={b ? height(b[0]) : "uncounted"}><i class={height(b?.[1])}></i></i>{#if shown === i}<span
          class="tip {3 * i < steps.length ? "" : 3 * (i + 1) > 2 * steps.length ? "end" : "mid"}" aria-hidden="true"
          {@attach (el) => { tip = el; place(); }}>{label(i, anchor)}</span>{/if}</span>{/each}
    </div>
  </section>

  <div class="panes">
    <aside class="panel filters" aria-label="Filters">
      <!-- Only a click is the reader's choice: a toggle event from the wide layout's open can land after the viewport is phone again.
           The click flips what is shown, which Find in page may have opened. -->
      <details open={wide.current || phoneOpen}>
        <summary
          onclick={(event) => {
            event.preventDefault();
            const details = event.currentTarget.parentElement;
            phoneOpen = details.open = !details.open;
          }}>{active ? `Filters (${active} active)` : "Filters"}</summary
        >
        <div class="filter-fields">
          <div class="field">
            <label for="service">Service</label>
            <input
              type="text"
              id="service"
              name="service"
              autocomplete="off"
              autocapitalize="off"
              spellcheck="false"
              aria-describedby="service-hint"
              bind:value={form.service}
            />
            <p class="hint" id="service-hint">Exact service.name. Leave empty for all services.</p>
          </div>
          <fieldset
            class="services"
            aria-describedby={[counts?.services.more && "services-more", hint && "services-hint"].filter(Boolean).join(" ") || undefined}
            onchange={submit}
          >
            <legend>Services found</legend>
            <label class="check"
              ><input type="radio" name="services" value="" bind:group={form.service} /> Any service
              <span class="count">{show(counts?.services.total)}</span></label
            >
            <div class="service-list">
              {#each services as s (s.name)}
                <label class="check"
                  ><input type="radio" name="services" value={s.name} bind:group={form.service} /> {s.name}
                  <span class="count">{show(counts && s.count)}</span></label
                >
              {/each}
            </div>
            {#if counts?.services.more}<p class="hint" id="services-more">More services sent logs than this list holds. Type a name above to filter by one.</p>{/if}
            {#if hint}<p class="hint" id="services-hint">{hint}</p>{/if}
          </fieldset>
          <fieldset
            class="severity"
            aria-describedby={hint ? "severity-hint" : undefined}
            onchange={submit}
          >
            <legend>Min. severity</legend>
            <label class="check"
              ><input type="radio" name="severity" value="" bind:group={form.severity} /> Any
              <span class="count">{show(counts?.total)}</span></label
            >
            {#each SEVERITY_VALUES as v}
              <label class="check"
                ><input type="radio" name="severity" value={v} bind:group={form.severity} /> {v}
                <span class="count">{show(counts?.severity[v])}</span></label
              >
            {/each}
            {#if hint}<p class="hint" id="severity-hint">{hint}</p>{/if}
          </fieldset>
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
              One key=value per line, for example http.status_code=500. Put a value in quotes to match it as text.
              Quote a key that contains =, for example "flag=checkout.v2"=on.
            </p>
            <p class="field-error" id="attributes-error" role="alert">{errors.attributes ?? ""}</p>
          </div>
        </div>
      </details>
    </aside>

    <section class="panel rows-panel" aria-label="Results">
      <p class="status" role="status" aria-atomic="true">{status}{#if missing && !loading}<span class="visually-hidden">{" "}Opened from an Alert. This page cannot show: {missing}.</span>{/if}</p>
      {#if missing}
        <p class="notice">Opened from an Alert. This page cannot show: {missing}.</p>
      {/if}
      <div class="rows-scroll">
        {#if rows.length}
          <div class="rows-head" aria-hidden="true">
            <span class="label">Time</span><span class="label">Level</span><span class="label">Service</span>
            <span class="label">Message</span>
          </div>
          <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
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
                  <span class="msg" class:muted={row.log.body === null}>{row.msg}</span>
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
    {#if open && Detail}
      <Detail row={open} range={rangeParams(form)} onclose={close} />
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

  .field-text {
    flex: 1 1 100%;
  }

  .field-text input {
    flex: 1 1 100%;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  .strip p {
    margin-block-end: var(--space-2);
    color: var(--color-text-muted);
  }

  .bars {
    position: relative;
    z-index: var(--z-overlay);
    display: flex;
    height: var(--histogram-h);
    container-type: inline-size;
    user-select: none;
  }

  .bars > span {
    position: relative;
    display: flex;
    flex: 1;
    align-items: flex-end;
    cursor: crosshair;
  }

  .on {
    outline: var(--border-width) solid var(--color-text);
    outline-offset: calc(-1 * var(--border-width));
  }

  .sel {
    border-block-end: var(--chart-line) solid var(--color-text);
    margin-block-end: calc(-1 * var(--chart-line));
  }

  .tip {
    position: absolute;
    z-index: var(--z-sticky);
    bottom: 100%;
    left: 0;
    width: max-content;
    max-width: 66cqi;
    padding: var(--space-1) var(--space-2);
    border: var(--border-width) solid var(--color-border);
    border-radius: var(--radius);
    background: var(--color-panel);
    box-shadow: var(--shadow-overlay);
    font-size: var(--text-sm);
    line-height: var(--leading-tight);
  }

  .end {
    right: 0;
    left: auto;
  }

  .mid {
    left: 50%;
    translate: -50%;
  }

  @container (max-width: 10rem) {
    .bars > span {
      position: static;
    }

    .tip {
      inset-inline: 0;
      width: auto;
      max-width: none;
      translate: none;
    }
  }

  /* A pointer at rest must not take the tooltip from the keys. */
  .bars:focus-visible .tip {
    pointer-events: none;
  }

  .bars :global(.below) {
    top: 100%;
    bottom: auto;
  }

  .sel :global(.below) {
    top: calc(100% + var(--chart-line));
  }

  .bars > span > i {
    flex: 1;
    margin-inline: 1px;
    overflow: hidden;
    background: var(--color-bar);
    border-radius: var(--radius-sm) var(--radius-sm) 0 0;
  }

  .bars i i {
    display: block;
    background: var(--color-sev-error);
  }

  .bars :global(.uncounted) {
    height: 100%;
    background: var(--color-surface-strong);
  }
  .bars :global(.h1) { height: calc(1 * var(--histogram-h) / 16); }
  .bars :global(.h2) { height: calc(2 * var(--histogram-h) / 16); }
  .bars :global(.h3) { height: calc(3 * var(--histogram-h) / 16); }
  .bars :global(.h4) { height: calc(4 * var(--histogram-h) / 16); }
  .bars :global(.h5) { height: calc(5 * var(--histogram-h) / 16); }
  .bars :global(.h6) { height: calc(6 * var(--histogram-h) / 16); }
  .bars :global(.h7) { height: calc(7 * var(--histogram-h) / 16); }
  .bars :global(.h8) { height: calc(8 * var(--histogram-h) / 16); }
  .bars :global(.h9) { height: calc(9 * var(--histogram-h) / 16); }
  .bars :global(.h10) { height: calc(10 * var(--histogram-h) / 16); }
  .bars :global(.h11) { height: calc(11 * var(--histogram-h) / 16); }
  .bars :global(.h12) { height: calc(12 * var(--histogram-h) / 16); }
  .bars :global(.h13) { height: calc(13 * var(--histogram-h) / 16); }
  .bars :global(.h14) { height: calc(14 * var(--histogram-h) / 16); }
  .bars :global(.h15) { height: calc(15 * var(--histogram-h) / 16); }
  .bars :global(.h16) { height: calc(16 * var(--histogram-h) / 16); }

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

  fieldset {
    display: grid;
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }

  .severity label {
    text-transform: capitalize;
  }

  .services label {
    overflow-wrap: anywhere;
  }

  .service-list {
    max-height: calc(10.5 * var(--control-h));
    overflow-y: auto;
    padding-inline-start: var(--space-1);
    margin-inline-start: calc(-1 * var(--space-1));
  }

  legend {
    padding: 0;
    margin-block-end: var(--space-1);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }

  .count {
    flex: none;
    margin-inline-start: auto;
    color: var(--color-text-muted);
    font: var(--text-sm) var(--font-mono);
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

  .rows-head {
    column-gap: var(--space-2);
    font: var(--weight-regular) var(--text-sm) / var(--leading-tight) var(--font-mono);
  }

  .rows-panel > .notice {
    margin-block: var(--space-2) 0;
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

    .rows-head {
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
  }
</style>
