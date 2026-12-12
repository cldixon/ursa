// Assemble dist/, the static assets: the page (shell/, Svelte, built by Vite:
// vite.config.ts; dist/index.html and dist/assets/), public/ (copied by Vite
// as is), and the engine's JS glue and engine.json from .engine/ (run `bun run engine` first), the graph view
// (ursa-viz, built here by scripts/viz.ts into dist/viz/) and its reader of
// the engine's graphs (ursa-viz/ui/ugr.js, as dist/ugr.js), the design
// system's tokens and fonts (ursa-design: tokens.css, fonts.css and Geist and
// Geist Mono, SIL OFL 1.1) and the console's font, IBM Plex Mono (SIL OFL
// 1.1). xterm.js (MIT), the terminal, is in the page's bundle. Then the
// console, `ursa serve`'s page, into dist-console/ (scripts/console.ts).
//
//   bun scripts/build.ts [--no-engine]
//
// --no-engine leaves the wasm engine out (no `bun run engine` needed): the
// page `ursa serve` embeds (`ursa-cli`'s `serve-embed`), which talks to the
// native engine and never loads the wasm one. The release builds use it.
import { cpSync, existsSync, mkdirSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { build } from "vite";
import { ENGINE_DIR, REPO, VIZ_DIR, WEB } from "./common";
import { buildConsole } from "./console";
import { buildViz } from "./viz";

const dist = join(WEB, "dist");
const withEngine = !process.argv.includes("--no-engine");
if (withEngine && !existsSync(join(ENGINE_DIR, "engine.json"))) {
  console.error("no engine build: run `bun run engine` first (or build for `ursa serve` only, with --no-engine)");
  process.exit(1);
}
// The graph view: a few MB the page loads only on the first `.graph`.
buildViz();
// The page, and public/ beside it (Vite empties dist/ first).
await build({ configFile: join(WEB, "vite.config.ts") });
if (withEngine) {
  mkdirSync(join(dist, "engine"), { recursive: true });
  cpSync(join(ENGINE_DIR, "pkg", "ursa_wasm.js"), join(dist, "engine", "ursa_wasm.js"));
  cpSync(join(ENGINE_DIR, "engine.json"), join(dist, "engine", "engine.json"));
}
cpSync(VIZ_DIR, join(dist, "viz"), { recursive: true });
// The reader of UGR, the format the engine sends a graph in: ursa-viz's own,
// so the page and every other front end read it with the same code.
cpSync(join(REPO, "ursa-viz", "ui", "ugr.js"), join(dist, "ugr.js"));

// The design system (ursa-design): its tokens, and Geist and Geist Mono, the
// bar's and the terminal's fonts. fonts.css points at ./fonts/ beside itself,
// so the faces go into dist/fonts/ with the others.
const DESIGN = join(REPO, "ursa-design");
mkdirSync(join(dist, "fonts"), { recursive: true });
cpSync(join(DESIGN, "tokens.css"), join(dist, "tokens.css"));
cpSync(join(DESIGN, "fonts.css"), join(dist, "fonts.css"));
for (const file of readdirSync(join(DESIGN, "fonts")))
  if (file.endsWith(".woff2")) cpSync(join(DESIGN, "fonts", file), join(dist, "fonts", file));
cpSync(join(DESIGN, "fonts", "LICENSE-OFL.txt"), join(dist, "fonts", "LICENSE-geist.txt"));

// The console's monospace font (its editor, results and panels: style.css
// declares it), in the weights and styles it uses, Latin and Latin Extended.
const FONT = join(WEB, "node_modules", "@fontsource", "ibm-plex-mono");
for (const subset of ["latin", "latin-ext"])
  for (const face of ["400-normal", "500-normal", "600-normal", "400-italic"]) {
    const file = `ibm-plex-mono-${subset}-${face}.woff2`;
    cpSync(join(FONT, "files", file), join(dist, "fonts", file));
  }
cpSync(join(FONT, "LICENSE"), join(dist, "fonts", "LICENSE.txt"));

// The licences of what the page's bundle holds (the minifier drops their
// comments): xterm.js and its fit addon, Svelte, the bar's Lucide icons
// (ISC) and the GitHub mark's path from Simple Icons (CC0).
mkdirSync(join(dist, "vendor"), { recursive: true });
cpSync(join(WEB, "node_modules", "@xterm", "xterm", "LICENSE"), join(dist, "vendor", "LICENSE-xterm.txt"));
cpSync(join(WEB, "node_modules", "svelte", "LICENSE.md"), join(dist, "vendor", "LICENSE-svelte.txt"));
cpSync(join(WEB, "node_modules", "@lucide", "svelte", "LICENSE"), join(dist, "vendor", "LICENSE-lucide.txt"));
cpSync(join(WEB, "node_modules", "simple-icons", "LICENSE.md"), join(dist, "vendor", "LICENSE-simple-icons.txt"));
console.log(withEngine ? "built dist/" : "built dist/, without the wasm engine (for ursa serve)");

// The console (`ursa serve`'s page), in dist-console/: never in dist/, which
// is deployed.
await buildConsole();
