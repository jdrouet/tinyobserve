<script>
  import { page } from "$app/state";
  import EmptyPage from "../../lib/EmptyPage.svelte";
  import { post } from "../../lib/session.svelte.js";

  let title = $state("Dashboards");

  async function titleOf(name) {
    try {
      const response = await post("/api/dashboards", {});
      if (!response?.ok) return null;
      const { dashboards } = await response.json();
      return dashboards.find((dashboard) => dashboard.name === name)?.title ?? null;
    } catch {
      return null;
    }
  }

  $effect(() => {
    const name = page.url.searchParams.get("name");
    let current = true;
    title = "Dashboards";
    if (name) {
      titleOf(name).then((found) => {
        if (current && found) title = found;
      });
    }
    return () => {
      current = false;
    };
  });
</script>

<EmptyPage name={title} />
