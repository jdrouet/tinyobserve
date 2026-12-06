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

export default defineConfig({
  plugins: [announcerWithoutStyle, sveltekit({ adapter: adapter({ fallback: "index.html" }) })],
  // The CSP allows no data: URLs, so no asset may be inlined.
  build: { assetsInlineLimit: 0 },
});
