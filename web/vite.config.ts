// The Ursa Web Shell's page (shell/: Svelte 5), built by Vite into dist/:
// dist/index.html, its script and styles hashed under dist/assets/, and
// public/ copied beside them as is (the engine's and the layout's workers,
// the graph pane, the theme, the styles), which the Console and `ursa serve`
// load at the same URLs. scripts/build.ts runs this, then adds the engine,
// the graph view, the fonts and the design system's tokens.
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));

// The shared plain modules in public/: imported by the page from their own
// URLs at run time, never bundled, so there is one copy of each (graph-pane.js
// imports graph.js beside it on the first `.graph`), and the Console and the
// e2e test's second pane host get the same files.
const SHARED = ["/engine-client.js", "/graph-pane.js", "/datasets.js"];

export default defineConfig({
  root: here("shell"),
  publicDir: here("public"),
  plugins: [svelte()],
  logLevel: "warn",
  build: {
    outDir: here("dist"),
    emptyOutDir: true,
    rollupOptions: { external: SHARED },
  },
});
