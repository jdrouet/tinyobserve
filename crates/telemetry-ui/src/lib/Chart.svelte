<script>
  import uPlot from "uplot";

  let { xs, groups, unit, label, describedby, partial, multiDay, onlimit } = $props();

  const DASHES = [[], [8, 4], [2, 4]];
  const pad = (n) => String(n).padStart(2, "0");

  function fmt(value, suffix) {
    if (value === null || value === undefined) return "no value";
    const r = Number(value.toPrecision(3));
    const a = Math.abs(r);
    const [div, prefix] = a >= 1e9 ? [1e9, "G"] : a >= 1e6 ? [1e6, "M"] : a >= 1e4 ? [1e3, "k"] : [1, ""];
    return [Number((r / div).toPrecision(3)), prefix, suffix].filter((part) => part !== "").join(" ");
  }

  function when(seconds, inProgress) {
    const date = new Date(seconds * 1000);
    const day = multiDay ? `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` : "";
    return `${day}${pad(date.getHours())}:${pad(date.getMinutes())}${inProgress ? " (in progress)" : ""}`;
  }

  const isolated = (values) => {
    const empty = (i) => values[i] === null || values[i] === undefined;
    return values.flatMap((_, i) => (!empty(i) && empty(i - 1) && empty(i + 1) ? [i] : []));
  };
  const inProgress = (i) => partial && i === xs.length - 1;

  const ranked = $derived(
    groups
      .map((group) => ({ ...group, max: group.values.reduce((a, v) => (v !== null && v > a ? v : a), -Infinity) }))
      .sort((a, b) => (b.max > a.max) - (b.max < a.max)),
  );
  let chosen = $state.raw();
  const slots = $derived(chosen ?? ranked.map((_, i) => (i < 8 ? i : -1)));
  const rows = $derived(ranked.map((group, i) => ({ ...group, i, slot: slots[i] })));
  const drawn = $derived(rows.filter((row) => row.slot >= 0).sort((a, b) => a.slot - b.slot));
  const more = $derived(rows.slice(8));
  const described = $derived(`${label}, ${drawn.length} ${drawn.length === 1 ? "line" : "lines"}.`);

  let cursor = $state(null);
  let tableOpen = $state(false);
  let scheme = $state(0);
  let box;
  let host;
  let plot;
  let release;

  const readout = $derived(cursor === null ? "Latest values" : "At " + when(xs[cursor], inProgress(cursor)));
  const valueOf = (row) => fmt(cursor === null ? (row.values.findLast((v) => v !== null) ?? null) : row.values[cursor], unit);

  function toggle(row, check) {
    if (!check.checked) {
      chosen = slots.map((slot, i) => (i === row.i ? -1 : slot));
      return;
    }
    const free = [0, 1, 2, 3, 4, 5, 6, 7].find((slot) => !slots.includes(slot));
    if (free === undefined) {
      check.checked = false;
      onlimit();
      return;
    }
    chosen = slots.map((slot, i) => (i === row.i ? free : slot));
  }

  function build() {
    const style = getComputedStyle(box);
    const token = (name) => style.getPropertyValue(name).trim();
    const rootPx = parseFloat(getComputedStyle(document.documentElement).fontSize);
    const font = `${parseFloat(token("--text-xs")) * rootPx}px ${token("--font-sans")}`;
    const axis = {
      stroke: token("--color-text-muted"),
      font,
      grid: { stroke: token("--color-grid"), width: 1 },
      ticks: { stroke: token("--color-border"), width: 1 },
    };
    const range = (u, min, max) => {
      if (min === null) return [0, 1];
      const space = (max - min) * 0.1 || 1;
      return min >= 0 ? [0, max > 0 ? max * 1.1 : 1] : [min - space, max + space];
    };
    cursor = null;
    plot = new uPlot(
      {
        width: host.clientWidth,
        height: host.clientHeight,
        legend: { show: false },
        // uPlot leaves its document mouseup listener behind when destroyed mid-press (#264); keep it so teardown can remove it.
        cursor: {
          y: false,
          drag: { x: false, y: false },
          points: { size: 6 },
          bind: { mouseup: (u, target, handler) => (release ??= (e) => e.button === 0 && handler(e)) },
        },
        hooks: { setCursor: [(u) => (cursor = u.cursor.idx ?? null)] },
        scales: { y: { range } },
        axes: [
          { ...axis, space: 90, values: (u, splits) => splits.map((t) => when(t)) },
          { ...axis, values: (u, splits) => splits.map((v) => fmt(v, "")) },
        ],
        series: [
          {},
          ...drawn.map((row) => {
            const stroke = token(`--color-series-${row.slot + 1}`);
            const points = { show: false, filter: () => isolated(row.values), size: 5, fill: stroke };
            return { label: row.name, stroke, width: parseFloat(token("--chart-line")), dash: DASHES[row.slot % 3], spanGaps: false, points };
          }),
        ],
      },
      [xs, ...drawn.map((row) => row.values)],
      host,
    );
    for (const canvas of host.querySelectorAll("canvas")) canvas.setAttribute("aria-hidden", "true");
  }

  function drop() {
    document.removeEventListener("mouseup", release);
    release = undefined;
    plot?.destroy();
    plot = undefined;
  }

  $effect(() => {
    void [drawn, tableOpen, scheme];
    build();
    return drop;
  });

  $effect(() => {
    const resize = new ResizeObserver(() => host.clientWidth && plot?.setSize({ width: host.clientWidth, height: host.clientHeight }));
    resize.observe(host);
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const redraw = () => scheme++;
    dark.addEventListener("change", redraw);
    return () => {
      resize.disconnect();
      dark.removeEventListener("change", redraw);
    };
  });
</script>

{#snippet legend(list)}
  <ul class="legend">
    {#each list as row (row.i)}
      <li>
        <label class="legend-row">
          <input type="checkbox" checked={row.slot >= 0} onchange={(event) => toggle(row, event.currentTarget)} />
          <span class={["sample", row.slot >= 0 && `slot-${row.slot + 1}`]} aria-hidden="true"></span>
          <span class="gname">{row.name}</span> <span class="gval">{valueOf(row)}</span>
        </label>
      </li>
    {/each}
  </ul>
{/snippet}

<div class="chart-box" bind:this={box}>
  <div
    class="chart"
    role="img"
    aria-label="{described} Values are in the data table below."
    aria-describedby={describedby}
    bind:this={host}
  ></div>
  <p class="hint readout">{readout}</p>
  {@render legend(rows.slice(0, 8))}
  {#if more.length}
    <details class="more-lines">
      <summary>{more.length} more {more.length === 1 ? "line" : "lines"}</summary>
      {@render legend(more)}
    </details>
  {/if}
  <details class="data-table" bind:open={tableOpen}>
    <summary>Show data as a table</summary>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="table-scroll" role="region" aria-label="Data table" tabindex="0">
      {#if tableOpen}
        <table>
          <caption class="visually-hidden">{described}</caption>
          <thead>
            <tr>
              <th scope="col" class="label">Time</th>
              {#each drawn as row (row.i)}
                <th scope="col" class="series">{row.name}</th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each xs as x, i}
              <tr>
                <th scope="row">{when(x, inProgress(i))}</th>
                {#each drawn as row (row.i)}
                  <td class={row.values[i] === null ? "muted" : undefined}>{fmt(row.values[i], unit)}</td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </div>
  </details>
</div>

<style>
  .chart-box {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
  }

  .chart {
    height: var(--chart-height);
    overflow: hidden;
  }

  .chart-box :global(.uplot) {
    width: min-content;
  }

  .chart-box :global(.u-wrap) {
    position: relative;
    user-select: none;
  }

  .chart-box :global(.u-over),
  .chart-box :global(.u-under),
  .chart-box :global(.u-axis),
  .chart-box :global(.u-select),
  .chart-box :global(.u-cursor-x),
  .chart-box :global(.u-cursor-pt) {
    position: absolute;
  }

  .chart-box :global(.u-under) {
    overflow: hidden;
  }

  .chart-box :global(.uplot canvas) {
    display: block;
    position: relative;
    width: 100%;
    height: 100%;
  }

  .chart-box :global(.u-cursor-x) {
    top: 0;
    left: 0;
    height: 100%;
    border-right: var(--border-width) solid var(--color-border);
    pointer-events: none;
  }

  .chart-box :global(.u-cursor-pt) {
    top: 0;
    left: 0;
    border: 0 solid;
    border-radius: 50%;
    background-clip: padding-box !important;
    pointer-events: none;
  }

  .chart-box :global(.u-off) {
    display: none;
  }

  .readout {
    margin: 0;
  }

  .legend {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .legend-row {
    display: grid;
    grid-template-columns: auto var(--chart-sample-w) minmax(0, 1fr) auto;
    column-gap: var(--space-2);
    align-items: center;
    min-height: var(--row-h);
    padding: 0 var(--space-2);
    border-bottom: var(--border-width) solid var(--color-divider);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .legend-row:hover {
    background: var(--color-surface);
  }

  .legend-row:has(input:focus-visible) {
    outline: var(--focus-width) solid var(--color-focus);
    outline-offset: calc(-1 * var(--focus-width));
  }

  .legend-row input {
    margin: 0;
    outline: none;
  }

  .sample {
    width: var(--chart-sample-w);
    border-top: var(--chart-line) solid transparent;
  }

  .slot-1 { border-top-color: var(--color-series-1); }
  .slot-2 { border-top-color: var(--color-series-2); }
  .slot-3 { border-top-color: var(--color-series-3); }
  .slot-4 { border-top-color: var(--color-series-4); }
  .slot-5 { border-top-color: var(--color-series-5); }
  .slot-6 { border-top-color: var(--color-series-6); }
  .slot-7 { border-top-color: var(--color-series-7); }
  .slot-8 { border-top-color: var(--color-series-8); }
  .slot-2, .slot-5, .slot-8 { border-top-style: dashed; }
  .slot-3, .slot-6 { border-top-style: dotted; }

  .gname {
    overflow-wrap: anywhere;
  }

  .gval {
    color: var(--color-text-muted);
    text-align: right;
    overflow-wrap: anywhere;
  }

  summary {
    display: list-item;
    align-content: center;
    min-height: var(--control-h);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }

  .table-scroll {
    overflow-x: auto;
  }

  table {
    border-collapse: collapse;
  }

  th,
  td {
    height: var(--row-h);
    padding: 0 var(--space-2);
    border-bottom: var(--border-width) solid var(--color-divider);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    text-align: right;
    white-space: nowrap;
  }

  th.series {
    font-weight: var(--weight-bold);
  }

  th[scope="row"],
  th.label {
    text-align: left;
  }

  th.label {
    font-family: var(--font-sans);
  }

  td.muted {
    color: var(--color-text-muted);
  }
</style>
