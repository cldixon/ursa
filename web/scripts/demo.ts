// Build the hosted Console (console.ursagraph.dev) into dist/console/, which
// the Worker serves (src/index.ts): the Console as scripts/console.ts built it
// for `ursa serve`, with the demo's stories (demo/) added. `bun run build`
// calls it, after the rest of dist/ and dist-console/.
//
//   dist/console/                       dist-console/console/, copied
//   dist/console/index.html             the same page, which loads the demo too
//   dist/console/demo.js, demo.css      demo/
//   dist/usecases/airlines-year/        the stories' data, and its licence
import { cpSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { REPO, WEB } from "./common";
import { CONSOLE_DIST } from "./console";

const DEMO = join(WEB, "demo");
const DATA = join(REPO, "usecases", "airlines", "console-demo", "year");

/** `html`, the Console's page, as the hosted one: its own words in the head, out of search engines (the site does not link it yet), and the demo before the Console's script. */
export function hostedPage(html: string): string {
  const swaps: [string | RegExp, string][] = [
    [/<title>.*?<\/title>/, "<title>Ursa Console: graph analytics in SQL, in your browser</title>"],
    [
      /<meta name="description"[^>]*>/,
      `<meta name="description" content="Try Ursa's console in your browser: ask what breaks when an airport closes, on a year of US air traffic, in SQL.">\n  <meta name="robots" content="noindex">`,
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
  const data = join(WEB, "dist", "usecases", "airlines-year");
  mkdirSync(data, { recursive: true });
  for (const file of readdirSync(DATA)) cpSync(join(DATA, file), join(data, file));
  console.log("built dist/console/, the hosted Console");
}

if (import.meta.main) await buildDemo();
