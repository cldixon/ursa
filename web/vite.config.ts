// The Ursa Web Shell's page (shell/: Svelte 5), built by Vite into dist/:
// dist/index.html, its script and styles hashed under dist/assets/, and
// public/ copied beside them as is (the engine's and the layout's workers,
// the graph pane, the theme, the styles), which the Console and `ursa serve`
// load at the same URLs. scripts/build.ts runs this, then adds the engine,
// the graph view, the fonts and the design system's tokens.
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));

// The shared plain modules in public/: imported by the page from their own
// URLs at run time, never bundled, so there is one copy of each (graph-pane.js
// imports graph.js beside it on the first `.graph`), and the Console and the
// e2e test's second pane host get the same files.
const SHARED = ["/engine-client.js", "/graph-pane.js", "/examples.js"];

// The version the shell names (its banner, `.version`): the latest release,
// the first dated heading of CHANGELOG.md, as the landing page shows. The
// engine is built from main, whose version is a development one (0.15.0-dev),
// and the public shell names only releases.
const release = readFileSync(here("../CHANGELOG.md"), "utf8").match(/^## \[(\d+\.\d+\.\d+)\]/m)?.[1];
if (!release) throw new Error("no released version in CHANGELOG.md");

export default defineConfig({
  root: here("shell"),
  define: { __URSA_RELEASE__: JSON.stringify(release) },
  publicDir: here("public"),
  plugins: [svelte()],
  logLevel: "warn",
  build: {
    outDir: here("dist"),
    emptyOutDir: true,
    rollupOptions: { external: SHARED },
  },
});
