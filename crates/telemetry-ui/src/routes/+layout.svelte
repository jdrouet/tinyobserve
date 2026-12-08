<script>
  import "../app.css";
  import { onMount, tick } from "svelte";
  import { afterNavigate } from "$app/navigation";
  import { page } from "$app/state";
  import { attentionText, check, countAlerts, nav, session, signIn, signOut } from "../lib/session.svelte.js";
  import { followOldLink, navigated } from "../lib/url.js";

  let { children } = $props();

  const pages = [
    ["/", "Logs"],
    ["/metrics", "Metrics"],
    ["/traces", "Traces"],
    ["/dashboards", "Dashboards"],
    ["/alerts", "Alerts"],
  ];
  const FAILURES = {
    network: ["Can't reach tinyobserve", "Check your connection, then try again."],
    server: [
      "Can't check your session",
      "tinyobserve answered with an error. Check the tinyobserve logs, then try again.",
    ],
  };
  const UNREACHABLE = "Error: Can't reach tinyobserve. Check your connection, then try again.";

  let token = $state("");
  let error = $state("");
  let signingIn = $state(false);
  let signingOut = $state(false);
  let retrying = $state(false);
  let alert = $state("");
  let input = $state();
  let heading = $state();
  let content = $state();
  let previous;

  afterNavigate((navigation) => {
    navigated(navigation);
    followOldLink();
    if (session.view === "signin" && document.activeElement === document.body) input?.focus();
  });

  onMount(() => {
    check();
  });

  $effect(() => {
    const view = session.view;
    const was = previous;
    previous = view;
    tick().then(() => {
      if (view === "signin") input?.focus();
      else if (view === "failed") heading?.focus();
      else if (view === "shell" && was === "signin") document.querySelector("#content h1")?.focus();
    });
  });

  $effect(() => {
    page.url.pathname;
    alert = "";
  });

  // Dashboards are told apart by ?name=, so each counts as a page; Logs searches rewrite the URL and do not.
  const where = $derived(page.url.pathname === "/dashboards" ? page.url.pathname + page.url.search : page.url.pathname);

  // The Alerts page sets the count from its own load.
  $effect(() => {
    if (session.view !== "shell") {
      nav.attention = 0;
      return;
    }
    if (where === "/alerts") return;
    const controller = new AbortController();
    countAlerts(controller.signal);
    return () => controller.abort();
  });

  async function fail(message) {
    error = "";
    await tick();
    error = message;
    input.focus();
    input.select();
  }

  async function submit(event) {
    event.preventDefault();
    if (signingIn) return;
    if (!token) return fail("Error: Enter a token.");
    signingIn = true;
    error = "";
    const outcome = await signIn(token);
    signingIn = false;
    if (outcome === null) token = "";
    else
      await fail(
        outcome === "rejected"
          ? "Error: That token was not accepted. Check it against api.tokens in the tinyobserve config."
          : UNREACHABLE,
      );
  }

  async function retry() {
    if (retrying) return;
    retrying = true;
    await check();
    retrying = false;
  }

  async function leave() {
    if (signingOut) return;
    signingOut = true;
    alert = "";
    if (!(await signOut())) alert = "Can't sign out. Check your connection, then try again.";
    signingOut = false;
  }

  function skip(event) {
    event.preventDefault();
    content.focus();
  }
</script>

<svelte:window onhashchange={followOldLink} />

<svelte:head>
  {#if session.view === "signin"}
    <title>Sign in · tinyobserve</title>
  {:else if session.view !== "shell"}
    <title>tinyobserve</title>
  {/if}
</svelte:head>

{#if session.view === "shell"}
  <a class="skip-link" href="#content" onclick={skip}>Skip to content</a>
{/if}
<header class="shell-header">
  <span class="wordmark">tinyobserve</span>
  {#if session.view === "shell"}
    <nav class="shell-nav" aria-label="Pages">
      {#each pages as [href, label]}
        {@const here = page.url.pathname === href || (href === "/traces" && page.url.pathname.startsWith("/traces/"))}
        <a
          href={nav.range && !here && href !== "/dashboards" && href !== "/alerts" ? `${href}?${nav.range}` : href}
          aria-current={here ? "page" : undefined}
          >{label}{#if href === "/alerts" && nav.attention}<span class="nav-count" aria-hidden="true">{nav.attention}</span
            ><span class="visually-hidden"> {attentionText(nav.attention)}</span>{/if}</a
        >
      {/each}
    </nav>
    <button type="button" class="button-chrome" aria-busy={signingOut ? "true" : undefined} onclick={leave}>
      {signingOut ? "Signing out…" : "Sign out"}
    </button>
  {/if}
</header>
{#if session.view === "shell"}
  <div class="shell-alert" role="alert" hidden={!alert}>{alert}</div>
  <main id="content" class="page" tabindex="-1" bind:this={content}>
    {@render children()}
  </main>
{:else if session.view === "checking"}
  <main id="content" aria-busy="true">
    <p class="boot-status">Checking your session…</p>
  </main>
{:else if session.view === "failed"}
  <main id="content">
    <div class="signin-card">
      <h1 class="visually-hidden">tinyobserve</h1>
      <div class="error-panel" role="alert">
        <h2 tabindex="-1" bind:this={heading}>{FAILURES[session.failure][0]}</h2>
        <p>{FAILURES[session.failure][1]}</p>
        <button type="button" class="button-primary" aria-busy={retrying ? "true" : undefined} onclick={retry}>
          {retrying ? "Checking…" : "Try again"}
        </button>
      </div>
    </div>
  </main>
{:else}
  <main id="content">
    <div class="signin-card">
      <h1>Sign in</h1>
      {#if session.notice}
        <div class="notice" id="signin-notice">{session.notice}</div>
      {/if}
      <p>
        Enter an API token from the tinyobserve config. This browser remembers it for 30 days, so you only enter it
        once.
      </p>
      <form novalidate onsubmit={submit}>
        <div class="field">
          <label for="token">API token</label>
          <input
            type="password"
            id="token"
            name="token"
            autocomplete="current-password"
            autocapitalize="off"
            spellcheck="false"
            required
            bind:this={input}
            bind:value={token}
            aria-invalid={error ? "true" : undefined}
            aria-describedby={[session.notice && "signin-notice", error && "token-error"].filter(Boolean).join(" ") || undefined}
          />
          <p class="field-error" id="token-error" role="alert">{error}</p>
        </div>
        <button type="submit" class="button-primary" aria-busy={signingIn ? "true" : undefined}>
          {signingIn ? "Signing in…" : "Sign in"}
        </button>
      </form>
    </div>
  </main>
{/if}
