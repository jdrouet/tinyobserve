<script>
  import { onDestroy, tick, untrack } from "svelte";
  import { afterNavigate, beforeNavigate } from "$app/navigation";
  import { page } from "$app/state";
  import Chart from "../../lib/Chart.svelte";
  import MetricTags from "../../lib/MetricTags.svelte";
  import { activeCount, between, check, encode, exact, failure, local, millis, NETWORK_ERROR, parseAttrs, rangeParams, TZ } from "../../lib/logs.js";
  import {
    AGG,
    STEP_OPTIONS,
    aggregationsFor,
    autoStep,
    buildQuery,
    describeUnits,
    fieldError,
    groupName,
    readMetricsUrl,
    reviveGroups,
    stepLabel,
    unitLabel,
  } from "../../lib/metrics.js";
  import { nav, request, takeResume } from "../../lib/session.svelte.js";
  import { entry, isObsolete, replaceUrl } from "../../lib/url.js";

  const PICK = "Choose a metric and select Show chart.";
  const NONE = "No metrics were stored in this time range. Check that the collector sends metrics, or pick a wider range.";
  const LIMIT = "Up to 8 lines at once. Uncheck one first.";
  const STEP_HINT = "Use a step at least as long as the collection interval, often 1 minute.";
  const SENT = ["name", "agg", "quantile", "step", "by", "attributes", "range", "from", "to"];
  const ids = (...list) => list.filter(Boolean).join(" ") || undefined;

  let form = $state(readMetricsUrl(""));
  let errors = $state({});
  let names = $state.raw({ metrics: [], truncated: false, failed: false, loading: true, start: "", end: "" });
  let notice = $state("");
  let empty = $state("");
  let failed = $state("");
  let status = $state("");
  let busy = $state(false);
  let view = $state.raw();
  let tags = $state.raw();
  let errorHeading = $state();
  let sort = $state("name");
  let moreOpen = $state(false);
  let formEl;
  let heading;
  let controller;
  let chartController;
  let tagsController;
  let tagsBody;
  let written;
  let token;

  const counts = $derived.by(() => {
    const total = new Map();
    for (const { name, series } of names.metrics) total.set(name, (total.get(name) ?? 0) + series);
    return total;
  });
  const listed = $derived.by(() => {
    const params = rangeParams(form);
    const rows = [...counts].map(([name, count]) => {
      params.set("name", name);
      return { name, count, href: `/metrics?${params}` };
    });
    const byName = (a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
    return rows.sort((a, b) => (sort === "series" && b.count - a.count) || byName(a, b));
  });
  const summary = $derived(
    names.loading
      ? "Loading metrics…"
      : names.truncated
        ? "First 1,000 metrics in this time range"
        : `${counts.size.toLocaleString("en-US")} ${counts.size === 1 ? "metric" : "metrics"} in this time range`,
  );
  const nameHint = $derived(
    names.failed
      ? "Suggestions are not available right now. You can still type a metric name."
      : names.truncated
        ? "Showing the first 1,000 names. Type the full name if yours is missing."
        : "",
  );
  // The cap cuts in name order, so only the last listed name can be partial. One descriptor of it is untrusted; two or more are not.
  const kind = $derived.by(() => {
    const hits = names.metrics.filter((metric) => metric.name === form.name.trim());
    const one = hits.length && new Set(hits.map((metric) => metric.kind)).size === 1;
    const cut = hits.length === 1 && names.truncated && names.metrics.at(-1).name === hits[0].name;
    return one && !cut ? hits[0].kind : undefined;
  });
  // Offer every aggregation while names load, so a value from the URL never shows blank.
  const aggregations = $derived(aggregationsFor(names.loading ? undefined : kind));
  const auto = $derived.by(() => {
    const { window } = check({ ...form, attributes: "" }, Date.now());
    return window ? `Auto (${stepLabel(autoStep((window[1] - window[0]) / 1000))})` : "Auto";
  });
  const active = $derived(activeCount(form));

  $effect(() => {
    if (!aggregations.includes(form.agg)) form.agg = aggregations[0];
  });

  $effect(() => {
    nav.range = rangeParams(form).toString();
  });

  onDestroy(() => (controller?.abort(), chartController?.abort(), tagsController?.abort()));

  // A chart reply writes the URL with a shallow goto, which would cancel a navigation pending here, so abort it first.
  // A link, Back or Forward to the URL already shown changes nothing the effect sees, so it loads here.
  beforeNavigate((navigation) => {
    const { to, type } = navigation;
    if (!to) return;
    if (to.route.id !== page.route.id) {
      controller?.abort();
      chartController?.abort();
      tagsController?.abort();
    } else if (type !== "goto") {
      chartController?.abort();
      tagsController?.abort();
      if (to.url.search === written) load(written, navigation);
    }
  });

  afterNavigate(({ from, to, type }) => {
    const same = from && to && from.route.id === to.route.id && from.url.search !== to.url.search;
    if (same && (type === "link" || type === "popstate")) {
      heading.focus();
      scrollTo(0, 0);
    }
  });

  $effect(() => {
    const search = (page.shallow?.url ?? page.url).search;
    if (search === written) return;
    untrack(() => load(search));
  });

  function load(search, navigation) {
    written = search;
    form = takeResume() ?? readMetricsUrl(search);
    moreOpen = activeCount(form) > 0;
    errors = {};
    notice = empty = failed = status = "";
    view = tags = undefined;
    busy = false;
    chartController?.abort();
    tagsController?.abort();
    const mine = (token = {});
    const named = form.name.trim() !== "";
    loadNames().then((applied) => applied && named && token === mine && start(true, navigation));
  }

  // Resolves true only when its reply was applied, even as a failure. A stale reply or an invalid range gives false.
  async function loadNames() {
    const found = check({ ...form, attributes: "" }, Date.now());
    controller?.abort();
    if (found.errors) {
      names = { ...names, metrics: [], truncated: false, failed: false, loading: false };
      return false;
    }
    const mine = (controller = new AbortController());
    names = { ...names, loading: true };
    let reply;
    try {
      const result = await request("/api/metrics/names", encode(found.body), mine.signal, () => $state.snapshot(form));
      if (!result) return false;
      reply = result.error ? undefined : result.data;
    } catch {
      reply = undefined;
    }
    names = {
      metrics: reply?.metrics ?? [],
      truncated: reply?.truncated ?? false,
      failed: !reply,
      loading: false,
      start: found.body.start_unix_nano,
      end: found.body.end_unix_nano,
    };
    if (!form.name.trim()) notice = !reply || names.metrics.length ? PICK : NONE;
    return true;
  }

  const mark = () => SENT.map((key) => form[key]).join("\n");

  async function start(withTags = true, navigation) {
    const query = buildQuery(form, Date.now());
    errors = {};
    if (!query.errors) return run({ ...query, shown: describe(query) }, { tags: withTags, navigation });
    await tick();
    errors = query.errors;
    if (errors.attributes) moreOpen = true;
    await tick();
    formEl.querySelector('[aria-invalid="true"]')?.focus();
  }

  // Read at submit, so a later edit of the form or a new names reply changes nothing in this chart.
  function describe({ body, bounds }) {
    const found = describeUnits(names, body.name, [body.start_unix_nano, body.end_unix_nano]);
    const unit = found.unit === undefined ? "" : unitLabel(found.unit, form.agg, found.kind);
    const agg = typeof body.aggregation === "object" ? `quantile ${body.aggregation.quantile}` : AGG[body.aggregation];
    const when = form.range === "custom" ? `between ${between(...bounds)}` : formEl.querySelector("#range").selectedOptions[0].textContent.toLowerCase();
    return { unit, note: found.note, agg, when };
  }

  async function run(query, { tags: withTags, navigation }) {
    if (withTags) loadTags(query.body);
    chartController?.abort();
    const mine = (chartController = new AbortController());
    const sent = mark();
    const from = entry(navigation);
    notice = empty = failed = "";
    busy = true;
    status = "Loading chart…";
    try {
      const result = await request("/api/metrics/query", encode(query.body), mine.signal, () => $state.snapshot(form), () => isObsolete(from));
      if (!result || mine.signal.aborted) return;
      if (result.error) return fail(result.error, sent);
      reviveGroups(result.data);
      const s = replaceUrl("?" + query.params, from);
      if (s !== undefined) written = s;
      show(result.data, query);
    } catch {
      if (!mine.signal.aborted) fail({ message: NETWORK_ERROR });
    } finally {
      if (chartController === mine) busy = false;
    }
  }

  async function loadTags(body = tagsBody) {
    tagsBody = body;
    tagsController?.abort();
    const mine = (tagsController = new AbortController());
    const { name, start_unix_nano: start, end_unix_nano: end } = body;
    tags = { ...tags, name, loading: true, error: undefined };
    let next;
    try {
      const result = await request("/api/metrics/tags", encode({ name, start_unix_nano: start, end_unix_nano: end }), mine.signal, () => $state.snapshot(form));
      if (!result || mine.signal.aborted) return;
      if (result.error) {
        const many = result.error.status === 400 && result.error.message.includes("too many series");
        next = { error: many ? "This metric has too many Series or tag values to list over this range. Pick a shorter range." : failure(result.error, "query") };
      } else {
        for (const tag of result.data.tags) for (const entry of tag.values) exact(entry, "value");
        next = { data: result.data };
      }
    } catch {
      if (mine.signal.aborted) return;
      next = { error: NETWORK_ERROR };
    }
    tags = { name, loading: false, ...next };
  }

  // A click replaces every line for the key, and clicking the pressed value clears it.
  function pick(key, line) {
    const rows = form.attributes.split("\n").filter((row) => row.trim() && !Object.hasOwn(parseAttrs(row).attrs ?? {}, key));
    if (parseAttrs(form.attributes).attrs?.[key] !== parseAttrs(line).attrs[key]) rows.push(line);
    form.attributes = rows.join("\n");
    moreOpen = true;
    token = undefined;
    start(false);
  }

  function fail(error, sent) {
    status = "The chart did not load.";
    const hit = fieldError(error);
    if (!hit) {
      view = undefined;
      failed = error.status ? failure(error, "query") : error.message;
      tick().then(() => errorHeading?.focus());
    } else if (mark() === sent) {
      errors = { [hit[0]]: hit[1] };
      tick().then(() => document.getElementById(hit[0])?.focus());
    }
  }

  function show({ groups, timestamps_unix_nano: stamps }, query) {
    if (!groups.length) {
      view = undefined;
      const range = between(...query.bounds);
      empty = `Nothing recorded for ${query.body.name} between ${range}. Try a wider time range or remove a filter.`;
      status = "No data found.";
      return;
    }
    const lines = groups.length > 8 ? `Showing 8 of ${groups.length} lines` : `${groups.length} ${groups.length === 1 ? "line" : "lines"}`;
    status = `${lines}, ${stamps.length} ${stamps.length === 1 ? "step" : "steps"} of ${stepLabel(query.step)}. Times are in ${TZ}.`;
    const { name, by = [] } = query.body;
    const { unit, note, agg, when } = query.shown;
    const label = `Chart of ${name}, ${agg}${by.length ? ", by " + by.join(", ") : ""}, ${when}`;
    const [from, to] = query.bounds.map(millis);
    view = {
      line: unit,
      note,
      chart: {
        xs: stamps.map((t) => Number(t) / 1e9),
        groups: groups.map((group) => ({ name: groupName(group.labels, name), values: group.values })),
        unit,
        label,
        describedby: ids(unit && "unit-line", note && "unit-note"),
        partial: Number(stamps.at(-1)) / 1e6 + query.step * 1000 > to,
        multiDay: to - from > 86400000,
      },
    };
  }

  function ask() {
    token = undefined;
    start();
  }

  function edited({ target }) {
    token = undefined;
    for (const id of target.id === "name" || target.id === "quantile" ? [target.id, "agg"] : [target.id]) {
      delete errors[id];
    }
  }
</script>

<svelte:head><title>Metrics · tinyobserve</title></svelte:head>

<form
  class="metrics"
  novalidate
  bind:this={formEl}
  onsubmit={(event) => {
    event.preventDefault();
    ask();
  }}
  oninput={edited}
>
  <div class="page-head">
    <h1 tabindex="-1" bind:this={heading}>Metrics</h1>
    <div class="field-inline field-name">
      <label for="name">Metric</label>
      <input
        type="text"
        id="name"
        name="name"
        list="metric-names"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        aria-invalid={errors.name ? "true" : undefined}
        aria-describedby={ids(nameHint && "name-hint", errors.name && "name-error")}
        bind:value={form.name}
      />
      <datalist id="metric-names">
        {#each counts.keys() as name}
          <option value={name}></option>
        {/each}
      </datalist>
    </div>
    {#if nameHint}
      <p class="hint" id="name-hint">{nameHint}</p>
    {/if}
    <p class="field-error" id="name-error" role="alert">{errors.name ?? ""}</p>
    <div class="field-inline">
      <label for="agg">Aggregation</label>
      <select
        id="agg"
        name="agg"
        aria-invalid={errors.agg ? "true" : undefined}
        aria-describedby={errors.agg ? "agg-error" : undefined}
        bind:value={form.agg}
      >
        {#each aggregations as value}
          <option {value}>{AGG[value]}</option>
        {/each}
      </select>
    </div>
    <p class="field-error" id="agg-error" role="alert">{errors.agg ?? ""}</p>
    {#if form.agg === "quantile"}
      <div class="field-inline field-quantile">
        <label for="quantile">Quantile</label>
        <input
          type="number"
          id="quantile"
          name="quantile"
          min="0"
          max="1"
          step="any"
          inputmode="decimal"
          aria-invalid={errors.quantile ? "true" : undefined}
          aria-describedby={errors.quantile ? "quantile-error" : undefined}
          value={form.quantile}
          oninput={(event) => (form.quantile = event.currentTarget.value)}
        />
      </div>
      <p class="field-error" id="quantile-error" role="alert">{errors.quantile ?? ""}</p>
    {/if}
    <div class="field-inline">
      <label for="range">Time range</label>
      <select
        id="range"
        name="range"
        aria-describedby={form.range === "custom" ? "range-hint" : undefined}
        bind:value={form.range}
        onchange={(event) => {
          if (event.currentTarget.value === "custom" && !form.from) {
            form.from = local(Date.now() - 3600 * 1000);
            form.to = local(Date.now());
          }
          loadNames();
        }}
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
      <p class="hint" id="range-hint">In your local time zone, {TZ}.</p>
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
          onchange={loadNames}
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
          onchange={loadNames}
        />
      </div>
      <p class="field-error" id="to-error" role="alert">{errors.to ?? ""}</p>
    {/if}
    <button type="submit" class="button-primary" aria-busy={busy ? "true" : undefined}>Show chart</button>
  </div>

  <div class="panel options">
    <div class="field field-step">
      <label for="step">Step</label>
      <select
        id="step"
        name="step"
        aria-invalid={errors.step ? "true" : undefined}
        aria-describedby={ids(form.agg === "rate" && "step-hint", errors.step && "step-error")}
        bind:value={form.step}
      >
        <option value="0">{auto}</option>
        {#each STEP_OPTIONS as [seconds, label]}
          <option value={String(seconds)}>{label}</option>
        {/each}
      </select>
      {#if form.agg === "rate"}
        <p class="hint" id="step-hint">{STEP_HINT}</p>
      {/if}
      <p class="field-error" id="step-error" role="alert">{errors.step ?? ""}</p>
    </div>
    <div class="field field-by">
      <label for="by">Group by</label>
      <input
        type="text"
        id="by"
        name="by"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        aria-invalid={errors.by ? "true" : undefined}
        aria-describedby={ids("by-hint", errors.by && "by-error")}
        bind:value={form.by}
      />
      <p class="hint" id="by-hint">
        Attribute keys separated by commas, for example http.route, service.name. The chart draws one line per
        combination of values.
      </p>
      <p class="field-error" id="by-error" role="alert">{errors.by ?? ""}</p>
    </div>
    <details class="more" bind:open={moreOpen}>
      <summary>{active ? `More filters (${active} active)` : "More filters"}</summary>
      <div class="field">
        <label for="attributes">Attributes</label>
        <textarea
          id="attributes"
          name="attributes"
          rows="3"
          autocapitalize="off"
          spellcheck="false"
          aria-invalid={errors.attributes ? "true" : undefined}
          aria-describedby={ids("attributes-hint", errors.attributes && "attributes-error")}
          bind:value={form.attributes}
        ></textarea>
        <p class="hint" id="attributes-hint">
          One key=value per line, for example service.name=api. Put a value in quotes to match it as text. Quote a key
          that contains =, for example "flag=checkout.v2"=on.
        </p>
        <p class="field-error" id="attributes-error" role="alert">{errors.attributes ?? ""}</p>
      </div>
    </details>
  </div>
</form>

{#if names.loading || counts.size}
  <section class="panel">
    <details id="metric-list">
      <summary>{summary}</summary>
      {#if !names.loading}
        <div class="field field-sort">
          <label for="metric-sort">Sort by</label>
          <select id="metric-sort" bind:value={sort}>
            <option value="name">Name</option>
            <option value="series">Series, most first</option>
          </select>
        </div>
        {#if names.truncated}
          <p class="hint">
            Only the first 1,000 names in name order are listed, so the biggest metric may be missing. Pick a shorter
            time range to see them all.
          </p>
        {/if}
        <table class="counts">
          <caption class="visually-hidden">Metrics in this time range and their Series</caption>
          <thead>
            <tr>
              <th scope="col" aria-sort={sort === "name" ? "ascending" : undefined}>Metric</th>
              <th scope="col" aria-sort={sort === "series" ? "descending" : undefined}>Series</th>
            </tr>
          </thead>
          <tbody>
            {#each listed as { name, count, href }}
              <tr>
                <td><a {href}>{name}</a></td>
                <td>{count.toLocaleString("en-US")}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </details>
  </section>
{/if}

<section class="panel chart-panel" aria-label="Chart">
  <p class="status" role="status">{status}</p>
  {#if view?.line}
    <p class="hint" id="unit-line">{view.line}</p>
  {/if}
  {#if view?.note}
    <p class="hint" id="unit-note">{view.note}</p>
  {/if}
  {#if notice}
    <div class="notice">
      <h2>Pick a metric</h2>
      <p>{notice}</p>
    </div>
  {/if}
  {#if empty}
    <div class="notice">
      <h2>No data</h2>
      <p>{empty}</p>
    </div>
  {/if}
  {#if failed}
    <div class="error-panel" role="alert">
      <h2 tabindex="-1" bind:this={errorHeading}>Can't load the chart</h2>
      <p>{failed}</p>
      <button type="button" class="button" onclick={ask}>Try again</button>
    </div>
  {/if}
  <div class="chart-region" aria-busy={busy ? "true" : undefined}>
    {#key view}
      {#if view}
        <Chart {...view.chart} onlimit={() => (status = LIMIT)} />
      {/if}
    {/key}
  </div>
</section>

{#if tags}
  <MetricTags state={tags} attributes={form.attributes} onpick={pick} onretry={() => loadTags()} />
{/if}

<style>
  form.metrics {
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

  .field-quantile input {
    width: 7rem;
  }

  .page-head > .hint,
  .page-head > .field-error {
    flex-basis: 100%;
  }

  .page-head > .field-error:empty {
    position: absolute;
  }

  .field-name {
    flex: 1 1 100%;
  }

  .field-name input {
    flex: 1 1 100%;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  .options {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .field-step select {
    width: auto;
    max-width: 100%;
  }

  .field-by input {
    font-family: var(--font-mono);
    font-size: var(--text-sm);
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
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    resize: vertical;
  }

  .field-sort {
    align-items: flex-start;
    padding-block: var(--space-2);
  }

  .field-sort select {
    width: auto;
  }

  .chart-panel:has(> .status:empty):has(> .chart-region:empty):not(:has(> :not(.status, .chart-region))) {
    padding: 0;
    border: 0;
    background: none;
    box-shadow: none;
  }

  .notice,
  .status,
  .chart-panel .hint {
    overflow-wrap: anywhere;
  }

  .chart-region[aria-busy="true"] {
    opacity: var(--opacity-stale);
  }

  .counts {
    width: 100%;
    border-collapse: collapse;
  }

  .counts th {
    padding: 0 var(--space-2);
    color: var(--color-text-muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-bold);
    text-align: left;
  }

  .counts td {
    padding: 0;
    border-top: var(--border-width) solid var(--color-divider);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  .counts th:last-child,
  .counts td:last-child {
    padding-inline: var(--space-2);
    text-align: right;
  }

  .counts a {
    display: flex;
    align-items: center;
    min-height: var(--row-h);
    padding-inline: var(--space-2);
    overflow-wrap: anywhere;
  }

  @media (min-width: 60rem) {
    .page-head > .hint,
    .page-head > .field-error {
      order: 1;
    }

    .field-name {
      flex: 1;
      flex-wrap: nowrap;
      min-width: 12rem;
    }

    .field-name input {
      flex: 1 1 0;
      min-width: 4rem;
    }

    .options {
      flex-flow: row wrap;
      align-items: flex-start;
    }

    .field-by {
      flex: 1 1 16rem;
    }

    .more {
      flex-basis: 100%;
    }
  }
</style>
