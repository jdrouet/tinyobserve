<script>
  import { MediaQuery } from "svelte/reactivity";
  import { fmtDuration, visible } from "./traces.js";

  let { built, t0, total, open, selected, onselect, ontoggle, onexpand, ontitle } = $props();

  const wide = new MediaQuery("(min-width: 60rem)");
  let tree = $state();

  const shown = $derived(visible(built.tops, open));
  const collapsed = $derived(built.rows.some((n) => n.children.length && !open.has(n.i)));
  const ticks = $derived(Array.from({ length: total ? 5 : 1 }, (_, k) => fmtDuration((total * BigInt(k)) / 4n)));
  const fraction = (value) => (total ? Number((value * 1000000n) / total) / 1e6 : 0);
  const service = (n) => n.span.resource_attributes?.["service.name"];
  const after = (nanos, from) => {
    const gap = BigInt(nanos) - from;
    return gap > 0n ? gap : 0n;
  };

  export const row = (i) => tree?.querySelector(`[data-i="${i}"]`);

  // The CSSOM sets the geometry: the CSP blocks style attributes.
  function css(node, vars) {
    const set = (v) => Object.entries(v).forEach(([name, value]) => node.style.setProperty(name, value));
    set(vars);
    return { update: set };
  }

  function click(event, n) {
    if (event.target.closest(".twisty") && n.children.length) return ontoggle(n);
    onselect(n);
    if (!wide.current) ontitle();
  }

  function keydown(event, n) {
    const at = shown.indexOf(n);
    let to = null;
    if (event.key === "ArrowDown") to = shown[at + 1];
    else if (event.key === "ArrowUp") to = shown[at - 1];
    else if (event.key === "Home") to = shown[0];
    else if (event.key === "End") to = shown[shown.length - 1];
    else if (event.key === "ArrowRight" && n.children.length) {
      if (open.has(n.i)) to = n.children[0];
      else ontoggle(n);
    } else if (event.key === "ArrowLeft") {
      if (open.has(n.i)) ontoggle(n);
      else to = n.parent;
    } else if (event.key === "Enter" || event.key === " ") ontitle();
    else return;
    event.preventDefault();
    if (to) {
      onselect(to);
      row(to.i)?.focus();
    }
  }
</script>

<div class="panel waterfall">
  <button type="button" class="button" hidden={!collapsed} onclick={onexpand}>Expand all</button>
  <div class="axis" aria-hidden="true">
    {#each ticks as label, k}
      <span class="tick tick-{k}">{label}</span>
    {/each}
  </div>
  <ul role="tree" aria-labelledby="trace-title" bind:this={tree}>
    {#each shown as n (n.i)}
      {@const s = n.span}
      {@const begin = n.start - t0}
      {@const length = after(s.end_time_unix_nano, n.start)}
      {@const start = fraction(begin)}
      {@const shownService = service(n) !== undefined && (!n.parent || service(n) !== service(n.parent)) ? String(service(n)) : ""}
      {@const label = [s.status_code === 2 && "ERROR", n.orphan && "(parent missing)", s.name, shownService, fmtDuration(length)].filter(Boolean).join(" ")}
      <li
        role="treeitem"
        data-i={n.i}
        aria-level={n.depth + 1}
        aria-setsize={n.size}
        aria-posinset={n.pos}
        aria-selected={selected === n.i}
        aria-expanded={n.children.length ? open.has(n.i) : undefined}
        aria-label="{label}, starts at {fmtDuration(begin)}"
        tabindex={selected === n.i ? 0 : -1}
        use:css={{ "--depth": n.depth }}
        onclick={(event) => click(event, n)}
        onkeydown={(event) => keydown(event, n)}
      >
        <div class="line">
          <span class="twisty" aria-hidden="true"></span>
          {#if n.depth > 4}
            <span class="lvl" class:deep={n.depth > 16} aria-hidden="true">L{n.depth + 1}</span>
          {/if}
          {#if s.status_code === 2}<span class="sev sev-error">ERROR</span>{/if}
          {#if n.orphan}<span class="orph">(parent missing)</span>{/if}
          <span class="sname">
            <span class="sn">{s.name}</span>
            {#if shownService}<span class="rsvc">{shownService}</span>{/if}
          </span>
          <span class="dur">{fmtDuration(length)}</span>
        </div>
        <div class="track" aria-hidden="true">
          <div
            class="bar"
            class:bar-error={s.status_code === 2}
            use:css={{ "--start": start, "--width": Math.min(fraction(length), 1 - start) }}
          ></div>
        </div>
      </li>
    {/each}
  </ul>
</div>

<style>
  .waterfall {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
    padding-inline: 0;
  }

  .waterfall > .button {
    align-self: flex-end;
    margin-inline-end: var(--space-2);
  }

  .axis {
    position: relative;
    height: var(--row-h);
    margin-inline: var(--space-2);
    border-bottom: var(--border-width) solid var(--color-divider);
    color: var(--color-text-muted);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  .tick {
    position: absolute;
    white-space: nowrap;
    transform: translateX(-50%);
  }

  .tick-0 {
    left: 0;
    transform: none;
  }

  .tick-1 {
    left: 25%;
  }

  .tick-2 {
    left: 50%;
  }

  .tick-3 {
    left: 75%;
  }

  .tick-4 {
    left: 100%;
    transform: translateX(-100%);
  }

  [role="tree"] {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-1);
    min-height: var(--row-h);
    padding: var(--space-1) var(--space-2);
    line-height: var(--leading-tight);
  }

  li:hover {
    background: var(--color-surface);
  }

  li[aria-selected="true"] {
    background: var(--color-accent-subtle);
  }

  li:focus-visible {
    outline-offset: calc(-1 * var(--focus-width));
  }

  .line {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    padding-inline-start: calc(min(var(--depth), var(--indent-cap)) * var(--indent));
    font-size: var(--text-sm);
  }

  .twisty {
    flex: none;
    align-self: stretch;
    width: var(--row-h);
    min-height: var(--row-h);
    color: var(--color-text-muted);
    text-align: center;
    cursor: pointer;
  }

  [aria-expanded] > .line .twisty::before {
    content: "\25B8";
  }

  [aria-expanded="true"] > .line .twisty::before {
    content: "\25BE";
  }

  .lvl,
  .orph,
  .rsvc {
    color: var(--color-text-muted);
  }

  .lvl,
  .orph {
    flex: none;
  }

  .lvl {
    font-family: var(--font-mono);
  }

  .sname {
    flex: 0 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sn {
    color: var(--color-text);
    font-family: var(--font-mono);
  }

  .dur {
    flex: none;
    margin-inline-start: auto;
    font-family: var(--font-mono);
    white-space: nowrap;
  }

  .track {
    height: var(--bar-height);
    overflow: hidden;
    background: linear-gradient(to right, var(--color-grid) 1px, transparent 1px) 0 0 / 25% 100%;
  }

  .bar {
    height: var(--bar-height);
    margin-inline-start: calc(var(--start) * 100%);
    width: max(var(--bar-min), calc(var(--width) * 100%));
    border-radius: var(--radius-sm);
    background: var(--color-series-1);
  }

  .bar-error {
    background: var(--color-sev-error);
  }

  @media (max-width: 59.99rem) {
    .tick-1,
    .tick-3 {
      display: none;
    }
  }

  @media (min-width: 60rem) {
    .lvl:not(.deep) {
      display: none;
    }
  }
</style>
