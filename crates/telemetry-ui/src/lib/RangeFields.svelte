<script>
  import { local, rangeParams, TZ } from "./logs.js";
  import { publishRange } from "./session.svelte.js";

  let { form = $bindable(), errors, fill = () => [Date.now() - 3600e3, Date.now()], onchange } = $props();

  $effect(() => publishRange(rangeParams(form).toString()));

  function choose(value) {
    if (value === "custom" && !form.from) {
      const [from, to] = fill();
      form.from = local(from);
      form.to = local(to);
    }
    onchange?.();
  }
</script>

<div class="field-inline">
  <label for="range">Time range</label>
  <select
    id="range"
    name="range"
    aria-describedby={form.range === "custom" ? "range-hint" : undefined}
    bind:value={form.range}
    onchange={(event) => choose(event.currentTarget.value)}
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
      {onchange}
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
      {onchange}
    />
  </div>
  <p class="field-error" id="to-error" role="alert">{errors.to ?? ""}</p>
{/if}
