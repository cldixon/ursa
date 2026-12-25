// Build the hosted Console (console.ursagraph.dev) into dist/console/, which
// the Worker serves (src/index.ts): the Console as scripts/console.ts built it
// for `ursa serve`, with example data and its menus (demo/) added. `bun run build`
// calls it, after the rest of dist/ and dist-console/.
//
//   dist/console/                       dist-console/console/, copied
//   dist/console/index.html             the same page, which loads the demo too
//   dist/console/demo.js, demo.css      demo/
//   dist/usecases/console-<dataset>/    each dataset's files, and its licence
import { cpSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { REPO, WEB } from "./common";
import { CONSOLE_DIST } from "./console";

const DEMO = join(WEB, "demo");
const CLASSICS = join(REPO, "datasets");
const USECASES = join(REPO, "usecases");
/** Each dataset's files (demo/datasets.ts), from the repository; its source and licence go with it. */
export const FILES: Record<string, string[]> = {
  karate: ["karate_nodes.csv", "karate_edges.csv", "LICENSES.md"].map((f) => join(CLASSICS, f)),
  lesmis: ["lesmis_edges.csv", "LICENSES.md"].map((f) => join(CLASSICS, f)),
  florentine: ["florentine_edges.csv", "LICENSES.md"].map((f) => join(CLASSICS, f)),
  airlines: ["airports", "routes", "routes_monthly", "airports_monthly", "places"].map((f) => join(USECASES, "airlines", "console-demo", "year", `${f}.parquet`)).concat(join(USECASES, "airlines", "console-demo", "year", "PROVENANCE.md")),
  ownership: ["nodes.parquet", "edges.parquet", "PROVENANCE.md"].map((f) => join(USECASES, "ownership", "sample", "gleif", f)),
  crates: ["nodes.parquet", "edges.parquet", "PROVENANCE.md"].map((f) => join(USECASES, "crates", "sample", f)),
};

/** `html`, the Console's page, as the hosted one: its own words in the head, out of search engines (the site does not link it yet), and the demo before the Console's script. */
export function hostedPage(html: string): string {
  const swaps: [string | RegExp, string][] = [
    [/<title>.*?<\/title>/, "<title>Ursa Console: graph analytics in SQL, in your browser</title>"],
    [
      /<meta name="description"[^>]*>/,
      `<meta name="description" content="Try Ursa's console in your browser: SQL and graphs on example data, or your own queries. Nothing leaves the page.">\n  <meta name="robots" content="noindex">`,
    ],
    ['<link rel="modulepreload"', '<link rel="stylesheet" href="/console/demo.css">\n  <link rel="modulepreload"'],
    ['<script type="module" src="/console/console.js">', '<script type="module" src="/console/demo.js"></script>\n  <script type="module" src="/console/console.js">'],
  ];
  for (const [from, to] of swaps) {
    const next = html.replace(from, () => to);
    if (next === html) throw new Error(`console.html has no ${from}: the hosted page (scripts/demo.ts) needs it`);
    html = next;
  }
  return html;
}

export async function buildDemo(): Promise<void> {
  const out = join(WEB, "dist", "console");
  cpSync(join(CONSOLE_DIST, "console"), out, { recursive: true });
  const built = await Bun.build({
    entrypoints: [join(DEMO, "demo.ts")],
    target: "browser",
    format: "esm",
    minify: true,
    plugins: [
      {
        // The page's own modules are one copy, the Console's: loaded, not bundled.
        name: "the-pages-modules",
        setup(build) {
          build.onResolve({ filter: /^\/.*\.js$/ }, ({ path }) => (path.startsWith(WEB) ? undefined : { path, external: true }));
          build.onResolve({ filter: /^apache-arrow$/ }, () => ({ path: "/console/vendor/arrow.mjs", external: true }));
        },
      },
    ],
  });
  if (!built.success) {
    console.error(built.logs.join("\n"));
    process.exit(1);
  }
  await Bun.write(join(out, "demo.js"), built.outputs[0]);
  cpSync(join(DEMO, "demo.css"), join(out, "demo.css"));
  writeFileSync(join(out, "index.html"), hostedPage(readFileSync(join(out, "index.html"), "utf8")));
  for (const [id, files] of Object.entries(FILES)) {
    const data = join(WEB, "dist", "usecases", `console-${id}`);
    mkdirSync(data, { recursive: true });
    for (const file of files) cpSync(file, join(data, basename(file)));
  }
  console.log("built dist/console/, the hosted Console");
}

if (import.meta.main) await buildDemo();
