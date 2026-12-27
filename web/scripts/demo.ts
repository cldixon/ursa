// Build the hosted Console (console.ursagraph.dev) into dist/console/, which
// the Worker serves (src/index.ts): the Console as scripts/console.ts built it
// for `ursa serve`, over the engine in the page. `bun run build` calls it,
// after the rest of dist/ and dist-console/.
//
//   dist/console/                       dist-console/console/, copied
//   dist/console/index.html             the core page, told it has examples only
//   dist/console/full/index.html        the full Console, which loads the demo
//                                       too: its menus and scripted agent
//   dist/console/demo.js, demo.css      demo/
//   dist/usecases/console-<dataset>/    each dataset's files, and its licence
import { cpSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { WEB } from "./common";
import { CONSOLE_DIST } from "./console";
import { copyExamples } from "./examples";

const DEMO = join(WEB, "demo");
/** `html`, one of the Console's two pages, as the hosted one: its own words in the head, and out of search engines (the site does not link it yet). The core page is told that it has the examples only; the full one loads the demo before the Console's script. */
export function hostedPage(html: string, full = false): string {
  const swaps: [string | RegExp, string][] = [
    [/<title>.*?<\/title>/, "<title>Ursa Console: graph analytics in SQL, in your browser</title>"],
    [
      /<meta name="description"[^>]*>/,
      `<meta name="description" content="Try Ursa's console in your browser: SQL and graphs on example data, or your own queries. Nothing leaves the page.">\n  <meta name="robots" content="noindex">`,
    ],
    ...((full
      ? [
          ['<link rel="modulepreload"', '<link rel="stylesheet" href="/console/demo.css">\n  <link rel="modulepreload"'],
          ['<script type="module" src="/console/console.js">', '<script type="module" src="/console/demo.js"></script>\n  <script type="module" src="/console/console.js">'],
        ]
      : [["<title>", '<meta name="ursa-examples" content="only">\n  <title>']]) as [string, string][]),
  ];
  for (const [from, to] of swaps) {
    const next = html.replace(from, () => to);
    if (next === html) throw new Error(`the Console's page has no ${from}: the hosted page (scripts/demo.ts) needs it`);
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
  for (const [page, full] of [["index.html", false], ["full/index.html", true]] as const)
    writeFileSync(join(out, page), hostedPage(readFileSync(join(out, page), "utf8"), full));
  copyExamples(join(WEB, "dist"));
  console.log("built dist/console/, the hosted Console");
}

if (import.meta.main) await buildDemo();
