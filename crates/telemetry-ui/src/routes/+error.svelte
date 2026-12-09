<script>
  import { onMount } from "svelte";
  import { page } from "$app/state";

  const NAMES = { "/": "Logs", "/metrics": "Metrics", "/traces": "Traces", "/dashboards": "Dashboards" };

  let status;
  const name = $derived(NAMES[page.url.pathname.replace(/^\/traces\/[^/]+$/, "/traces")]);

  onMount(() => status.focus());
</script>

<svelte:head><title>{name ?? "tinyobserve"} · tinyobserve</title></svelte:head>

<div class="page-head"><h1>{name ?? "tinyobserve"}</h1></div>
<div class="panel">
  <p class="status" role="status" aria-atomic="true" tabindex="-1" bind:this={status}>
    {name ? `The ${name} page` : "This page"} did not load. Reload the page, then try again.
  </p>
</div>
