import { mkdirSync, writeFileSync } from "node:fs";
import adapter from "@sveltejs/adapter-static";
import { sveltekit } from "@sveltejs/kit/vite";
import { defineConfig } from "vite";

// Drops the announcer's inline style, which the CSP blocks (ADR 0035). Fails the build if SvelteKit changes it.
const done = new Set();
const announcerWithoutStyle = {
  name: "announcer-without-style",
  enforce: "pre",
  apply: "build",
  buildStart() {
    done.delete(this.environment.name);
  },
  transform(code, id) {
    if (!id.endsWith("/@sveltejs/kit/src/runtime/components/root.svelte")) return;
    const re = /(id="svelte-announcer"[^>]*?)\s+style="[^"]*"/g;
    if ((code.match(re) ?? []).length !== 1) throw new Error("svelte-announcer style not found once");
    done.add(this.environment.name);
    return code.replace(re, "$1");
  },
  buildEnd() {
    if (!done.has(this.environment.name)) throw new Error("svelte-announcer was not transformed");
  },
};

// Lists each client JS chunk with its module ids and CSS, outside build/, for first-load.js to prove the Metrics, Traces and Dashboards code stays out of the first load.
const clientChunks = {
  name: "client-chunks",
  apply: "build",
  applyToEnvironment: (environment) => environment.name === "client",
  generateBundle(_, bundle) {
    const chunks = Object.values(bundle)
      .filter((item) => item.type === "chunk")
      .map((chunk) => ({ file: chunk.fileName, modules: chunk.moduleIds, css: [...(chunk.viteMetadata?.importedCss ?? [])] }));
    mkdirSync(".svelte-kit/output", { recursive: true });
    writeFileSync(".svelte-kit/output/client-chunks.json", JSON.stringify(chunks));
  },
};

export default defineConfig({
  plugins: [announcerWithoutStyle, clientChunks, sveltekit({ adapter: adapter({ fallback: "index.html" }) })],
  // The CSP allows no data: URLs, so no asset may be inlined.
  build: { assetsInlineLimit: 0 },
});
