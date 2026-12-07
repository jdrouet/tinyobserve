<script>
  import { onDestroy, tick, untrack } from "svelte";
  import { afterNavigate, beforeNavigate } from "$app/navigation";
  import { navigating, page } from "$app/state";
  import DashboardPanel from "../../lib/DashboardPanel.svelte";
  import RangeFields from "../../lib/RangeFields.svelte";
  import {
    DEFAULTS,
    NETWORK_ERROR,
    TZ,
    between,
    check,
    encode,
    exactKeys,
    failure,
    millis,
    rangeParams,
    reviveLogs,
  } from "../../lib/logs.js";
  import { alignStart, autoStep, describeUnits, groupName, reviveGroups, unitLabel } from "../../lib/metrics.js";
  import {
    LAST,
    UNITS_WAIT_MS,
    aggName,
    dashboardParams,
    filtered,
    heading as titleOf,
    levelOf,
    logRow,
    logsHref,
    nanos,
    plural,
    readDashboardUrl,
    tileText,
  } from "../../lib/dashboards.js";
  import { request } from "../../lib/session.svelte.js";
  import { entry, isObsolete, ready, replaceUrl } from "../../lib/url.js";

  const LIMIT = "Up to 8 lines at once. Uncheck one first.";
  const NO_UNITS = { metrics: [], truncated: false, start: "0", end: "0" };
  const ids = (...list) => list.filter(Boolean).join(" ") || undefined;

  let status = $state("");
  let defs = $state.raw();
  let failed = $state("");
  let name = $state(null);
  let dash = $state.raw();
  let form = $state({ ...DEFAULTS });
  let index = $state(0);
  let errors = $state({});
  let cards = $state.raw([]);
  let errorHeading = $state();
  let formEl;
  let heading;
  let controller;
  let written;
  let handled;
  let retry;
  let owner;
  let current;

  const rows = $derived.by(() => {
    const out = [];
    for (const [i, { kind }] of (dash?.panels ?? []).entries()) {
      const last = out.at(-1);
      if (kind === "value" && last?.value) last.ids.push(i);
      else out.push({ value: kind === "value", ids: [i] });
    }
    return out;
  });

  onDestroy(() => controller?.abort());

  // A write of the URL is a shallow goto that would cancel a navigation pending here, so abort first.
  // A link, Back or Forward to the URL already shown changes nothing the effect sees, so it loads here.
  beforeNavigate((navigation) => {
    const { to, type } = navigation;
    if (!to) return;
    if (to.route.id !== page.route.id) controller?.abort();
    else if (type !== "goto") {
      controller?.abort();
      if (to.url.search === written) load(written, navigation);
    }
  });

  afterNavigate((navigation) => {
    const { from, to, type } = navigation;
    if (!from || !to || from.route.id !== to.route.id || (type !== "link" && type !== "popstate")) return;
    if (from.url.search !== to.url.search) {
      heading.focus();
      scrollTo(0, 0);
    }
    // Overlapping navigations skip beforeNavigate, and the effect sees the URL it already wrote.
    if (navigation.complete !== handled) load(location.search);
    if (navigation.complete === retry) {
      const mine = owner;
      retry = undefined;
      setTimeout(() => controller === mine && !mine.signal.aborted && reload(), 0);
    }
  });

  $effect(() => {
    const search = (page.shallow?.url ?? page.url).search;
    if (search === written || search !== location.search) return;
    untrack(() => load(search));
  });

  function fatal(sentence) {
    failed = sentence;
    status = "The dashboards did not load.";
    tick().then(() => errorHeading?.focus());
  }

  async function load(search, navigation) {
    written = search;
    handled = navigation?.complete ?? navigating.complete;
    controller?.abort();
    const mine = (controller = new AbortController());
    const from = entry(navigation);
    name = new URLSearchParams(search).get("name");
    status = "Loading dashboards…";
    failed = "";
    defs = dash = undefined;
    cards = [];
    let result;
    try {
      result = await request("/api/dashboards", "{}", mine.signal, undefined, () => isObsolete(from));
    } catch {
      if (!mine.signal.aborted) fatal(NETWORK_ERROR);
      return;
    }
    if (!result || mine.signal.aborted) return;
    if (result.error) return fatal(failure(result.error, "request"));
    const list = result.data.dashboards.map((d) => ({ ...d, range: d.range ?? "1h", panels: d.panels ?? [] }));
    for (const d of list) exactKeys(d.variable?.values, ...d.panels.map((p) => p.query.attributes));
    defs = list;
    dash = name === null ? undefined : list.find((d) => d.name === name);
    if (!dash) {
      status = name === null && list.length ? plural(list.length, "dashboard") + "." : "";
      return;
    }
    ({ form, index } = readDashboardUrl(search, dash));
    cards = dash.panels.map((panel) => ({ panel, busy: false }));
    reload(navigation);
  }

  function reload(navigation) {
    const found = check({ ...form, attributes: "" }, Date.now());
    errors = found.errors ?? {};
    if (found.errors) return tick().then(() => formEl.querySelector('[aria-invalid="true"]')?.focus());
    return run(found, navigation);
  }

  // Writes the applied state to the URL, if it differs. False means nothing may be sent: a navigation took over.
  function claim(target, from, signal) {
    if (signal.aborted) return false;
    if (target === location.search) return true;
    const s = replaceUrl(target, from);
    if (s !== undefined) {
      written = s;
      return ready(s, from, signal);
    }
    if (from.event) [retry, owner] = [from.complete, controller];
    return false;
  }

  async function run(found, navigation) {
    controller?.abort();
    const mine = (controller = new AbortController());
    const applied = $state.snapshot({ name: dash.name, form, index });
    const [start, end] = found.window;
    const step = autoStep((end - start) / 1000);
    const { start_unix_nano: startN, end_unix_nano: endN } = found.body;
    const ctx = (current = {
      signal: mine.signal,
      from: entry(navigation),
      win: { start, end, step, aligned: alignStart(start, end, step * 1000), when: applied.form.range === "custom" ? `between ${between(startN, endN)}` : LAST[applied.form.range] },
      startN,
      endN,
      variable: dash.variable,
      index: applied.index,
      range: rangeParams(applied.form).toString(),
      target: "?" + dashboardParams(applied, dash.variable),
    });
    status = cards.length ? `Loading ${plural(cards.length, "panel")}…` : "";
    cards = cards.map((card) => ({
      ...card,
      busy: true,
      href: card.panel.kind === "logs" ? logsHref(applied.form, filtered(card.panel.query, dash.variable, applied.index)) : "",
    }));
    if (!(await claim(ctx.target, ctx.from, ctx.signal))) return;
    if (!cards.length) return;
    if (cards.some(({ panel }) => panel.kind !== "logs")) ctx.names = units(ctx);
    let next = 0;
    const worker = async () => {
      while (!ctx.signal.aborted && next < cards.length) await panel(next++, ctx);
    };
    await Promise.all([worker(), worker()]);
    if (!ctx.signal.aborted) summarize(ctx);
  }

  async function units(ctx) {
    const body = JSON.stringify({ start_unix_nano: ctx.startN, end_unix_nano: ctx.endN });
    try {
      const result = await request("/api/metrics/names", body, ctx.signal, undefined, () => isObsolete(ctx.from));
      return { metrics: result?.data?.metrics ?? [], truncated: result?.data?.truncated ?? false, start: ctx.startN, end: ctx.endN };
    } catch {
      return NO_UNITS;
    }
  }

  // The units may arrive late or never, so a chart waits for them only this long.
  function waitUnits({ names, signal }) {
    return new Promise((done) => {
      const settle = (value) => (clearTimeout(timer), signal.removeEventListener("abort", stop), done(value));
      const stop = () => settle(NO_UNITS);
      const timer = setTimeout(stop, UNITS_WAIT_MS);
      signal.addEventListener("abort", stop);
      names.then(settle);
    });
  }

  const set = (i, patch) => (cards = cards.with(i, { ...cards[i], ...patch }));

  async function panel(i, ctx) {
    let out;
    try {
      out = await KINDS[cards[i].panel.kind](cards[i].panel, i, ctx);
    } catch {
      out = ctx.signal.aborted ? undefined : { outcome: "failed", text: NETWORK_ERROR };
    }
    if (out && !ctx.signal.aborted) set(i, { busy: false, text: undefined, view: undefined, ...out });
  }

  // Resolves to {data}, to a failed outcome, or to undefined when the reply is stale.
  async function ask(path, body, noun, ctx) {
    const result = await request(path, encode(body), ctx.signal, undefined, () => isObsolete(ctx.from));
    if (!result) return;
    if (!result.error) return { data: result.data };
    const { status, message } = result.error;
    const text = status === 400 ? `The server refused the ${noun}: ${message}. Fix this Panel in the config file.` : failure(result.error, noun);
    return { outcome: "failed", text };
  }

  async function metric(p, ctx, startMs, stepMs) {
    const q = filtered(p.query, ctx.variable, ctx.index);
    const body = { name: q.metric, start_unix_nano: nanos(startMs), end_unix_nano: ctx.endN, step_nanos: nanos(stepMs), aggregation: q.aggregation };
    if (Object.keys(q.attributes ?? {}).length) body.attributes = q.attributes;
    if (q.by?.length) body.by = q.by;
    const got = await ask("/api/metrics/query", body, "query", ctx);
    if (!got?.data) return got;
    reviveGroups(got.data);
    const names = await waitUnits(ctx);
    if (ctx.signal.aborted) return;
    if (!got.data.groups.length) {
      return { outcome: "empty", text: `Nothing recorded for ${q.metric} between ${between(ctx.startN, ctx.endN)}. Try a wider time range.` };
    }
    const found = describeUnits(names, q.metric, [ctx.startN, ctx.endN]);
    const agg = typeof q.aggregation === "object" ? "quantile" : q.aggregation;
    const unit = found.unit === undefined ? "" : unitLabel(found.unit, agg, found.kind);
    return { q, data: got.data, unit, note: found.note };
  }

  const KINDS = {
    async timeseries(p, i, ctx) {
      const got = await metric(p, ctx, ctx.win.aligned, ctx.win.step * 1000);
      if (!got?.data) return got;
      const { q, unit, note, data: { groups, timestamps_unix_nano: stamps } } = got;
      const [from, to] = [millis(ctx.startN), millis(ctx.endN)];
      const by = q.by?.length ? ", by " + q.by.join(", ") : "";
      const chart = {
        xs: stamps.map((t) => Number(t) / 1e9),
        groups: groups.map((group) => ({ name: groupName(group.labels, q.metric), values: group.values })),
        unit,
        label: `${titleOf(p)}. Chart of ${q.metric}, ${aggName(q.aggregation)}${by}, ${ctx.win.when}`,
        describedby: ids(unit && `panel-${i}-unit`, note && `panel-${i}-note`),
        partial: Number(stamps.at(-1)) / 1e6 + ctx.win.step * 1000 > to,
        multiDay: to - from > 86400000,
      };
      return { outcome: "ok", view: { unit, note, chart } };
    },
    async value(p, i, ctx) {
      const got = await metric(p, ctx, ctx.win.start, ctx.win.end - ctx.win.start);
      if (!got?.data) return got;
      const { q, unit } = got;
      const rank = ["critical", "warn", "ok", ""];
      const tiles = got.data.groups
        .map(({ labels, values: [v] }) => ({
          label: q.by?.length ? groupName(labels, q.metric) : "",
          level: levelOf(v, p.thresholds),
          text: v === null ? "No data" : tileText(v),
          unit: v === null ? "" : unit,
        }))
        .sort((a, b) => rank.indexOf(a.level) - rank.indexOf(b.level));
      return { outcome: "ok", view: { tiles } };
    },
    async logs(p, i, ctx) {
      const q = filtered(p.query, ctx.variable, ctx.index);
      const body = { start_unix_nano: ctx.startN, end_unix_nano: ctx.endN, limit: 20 };
      for (const [key, value] of [["service", q.service], ["min_severity", q.min_severity], ["text", q.text]]) if (value) body[key] = value;
      if (Object.keys(q.attributes ?? {}).length) body.attributes = q.attributes;
      const got = await ask("/api/logs/search", body, "search", ctx);
      if (!got?.data) return got;
      reviveLogs(got.data);
      const { logs, next_cursor: more } = got.data;
      if (!logs.length) return { outcome: "empty", text: `Nothing matches between ${between(ctx.startN, ctx.endN)}. Try a wider time range.` };
      return { outcome: "ok", view: { rows: logs.map(logRow), more: (more ?? null) !== null, range: ctx.range } };
    },
  };

  // Only the last Panel to settle publishes: a busy card means a run or a retry is still pending.
  function summarize({ win }) {
    if (cards.some(({ busy }) => busy)) return;
    const count = (level) => cards.reduce((n, { view }) => n + (view?.tiles?.filter((tile) => tile.level === level).length ?? 0), 0);
    const levels = [[count("critical"), "critical"], [count("warn"), "warning"]]
      .filter(([n]) => n)
      .map(([n, word]) => `${n} ${word}`)
      .join(", ");
    const tail = levels ? ` ${levels}.` : "";
    const bad = cards.filter(({ outcome }) => outcome === "failed").length;
    status = bad
      ? `${cards.length - bad} of ${plural(cards.length, "panel")} loaded. ${bad} did not load.${tail}`
      : `${plural(cards.length, "panel")}, ${win.when}.${tail} Times are in ${TZ}.`;
  }

  async function again(i) {
    if (cards[i].busy || !current) return;
    const ctx = { ...current, from: entry() };
    status = "Loading 1 panel…";
    set(i, { busy: true });
    if (!(await claim(ctx.target, ctx.from, ctx.signal))) return;
    await panel(i, ctx);
    if (ctx.signal.aborted) return;
    await tick();
    if (ctx.signal.aborted) return;
    document.getElementById(`panel-${i}-title`)?.focus();
    summarize(ctx);
  }
</script>

<svelte:head><title>{dash ? `${dash.title} · Dashboards · tinyobserve` : "Dashboards · tinyobserve"}</title></svelte:head>

<form
  novalidate
  bind:this={formEl}
  onsubmit={(event) => {
    event.preventDefault();
    reload();
  }}
  oninput={({ target }) => delete errors[target.id]}
>
  <div class="page-head">
    {#if name !== null}
      <a class="back" href="/dashboards">All dashboards</a>
    {/if}
    <h1 tabindex="-1" bind:this={heading}>{dash?.title ?? "Dashboards"}</h1>
    {#if dash?.panels.length}
      {#if dash.variable}
        <div class="field-inline">
          <label for="dashboard-var">{dash.variable.attribute}</label>
          <select id="dashboard-var" bind:value={index} onchange={() => reload()}>
            {#each dash.variable.values as value, i}
              <option value={i}>{String(value)}</option>
            {/each}
          </select>
        </div>
      {/if}
      <RangeFields bind:form {errors} onchange={() => form.range !== "custom" && reload()} />
      <button type="submit" class="button">Update charts</button>
    {/if}
  </div>
</form>

<p class="status" class:panels={dash?.panels.length} role="status">{status}</p>

{#if failed}
  <div class="error-panel" role="alert">
    <h2 tabindex="-1" bind:this={errorHeading}>Can't load the dashboards</h2>
    <p>{failed}</p>
    <button type="button" class="button" onclick={() => load(written)}>Try again</button>
  </div>
{:else if defs}
  {#if name === null}
    {#if defs.length}
      <section class="panel">
        <ul class="dashboard-list">
          {#each defs as d}
            <li>
              <a href="/dashboards?name={encodeURIComponent(d.name)}">
                <span class="title">{d.title}</span>
                <span class="muted">{plural(d.panels.length, "panel")}</span>
              </a>
            </li>
          {/each}
        </ul>
      </section>
    {:else}
      <div class="notice">
        <h2>No dashboards yet</h2>
        <p>
          Dashboards are defined in the tinyobserve config file. See the commented example in
          deploy/config.example.toml, then reload tinyobserve.
        </p>
      </div>
    {/if}
  {:else if !dash}
    <div class="notice">
      <h2>Dashboard not found</h2>
      <p>No dashboard is named "{name}" in the config. It may have been renamed.</p>
    </div>
  {:else if !dash.panels.length}
    <div class="notice">
      <h2>No panels</h2>
      <p>This dashboard has no panels yet. Add one in the config file.</p>
    </div>
  {:else}
    {#snippet panelCard(i)}
      <DashboardPanel {i} card={cards[i]} onretry={() => again(i)} onlimit={() => (status = LIMIT)} />
    {/snippet}
    <div class="grid">
      {#each rows as { value, ids: list }}
        {#if value}
          <div class="tile-row">
            {#each list as i}
              {@render panelCard(i)}
            {/each}
          </div>
        {:else}
          {@render panelCard(list[0])}
        {/if}
      {/each}
    </div>
  {/if}
{/if}

<style>
  .back {
    display: inline-flex;
    flex-basis: 100%;
    align-items: center;
    min-height: var(--control-h);
    font-size: var(--text-sm);
  }

  .page-head h1 {
    margin-inline-end: var(--space-2);
  }

  .status {
    overflow-wrap: anywhere;
  }

  @media (max-width: 59.99rem) {
    .status.panels {
      min-height: calc(2 * var(--text-sm) * var(--leading));
    }
  }

  .dashboard-list {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .dashboard-list li + li {
    border-top: var(--border-width) solid var(--color-divider);
  }

  .dashboard-list a {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-3);
    align-items: center;
    justify-content: space-between;
    min-height: var(--row-h);
    padding: var(--space-1) var(--space-2);
    overflow-wrap: anywhere;
    text-decoration: none;
  }

  .dashboard-list a:hover .title {
    text-decoration: underline;
  }

  .grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
  }

  .tile-row {
    display: flex;
    flex-wrap: wrap;
    grid-column: 1 / -1;
    gap: var(--space-3);
  }

  @media (min-width: 60rem) {
    .grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: var(--space-4);
    }

    .tile-row {
      gap: var(--space-4);
    }
  }
</style>
