import adapter from "@sveltejs/adapter-static";
import { sveltekit } from "@sveltejs/kit/vite";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [sveltekit({ adapter: adapter({ fallback: "index.html" }) })],
  // The CSP allows no data: URLs, so no asset may be inlined.
  build: { assetsInlineLimit: 0 },
});
