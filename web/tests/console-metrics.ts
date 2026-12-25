// End-to-end test of the view's metrics (URSA-30, web/console/metrics.js):
// the summary of the graph shown, in the console's Inspector while nothing is
// selected, over `ursa serve`, in headless Chromium.
//
//   bun tests/console-metrics.ts [port] [ursa binary] [screenshot dir]
//   bun run test:console-metrics -- 9132
//
// It starts `ursa serve` on a root of its own (data/ with the karate club's
// Parquet files from web/.data) with this checkout's pages (`bun run build`
// first; the binary as tests/console.ts finds it), and checks:
//
// - with a graph shown and nothing selected, the section has its nodes,
//   edges, density, components, degrees and categories; with none, it is
//   hidden;
// - each figure is what its SQL, copied with its button and run as the editor
//   runs it, gives: after a drawing, an expand and a hide, with several graph
//   tabs open, coloured by a query's column, a table's and an algorithm;
// - none of it is in the Record, and what the graph has beyond the view is
//   counted when asked for, as the user's own query;
// - a metric of the whole graph (rank.js) runs as the user's own query, once,
//   is listed in the order its SQL gives, selects a node, sizes and colours
//   the drawing (with its legend) without drawing it again, through an
//   expand, an undo and another tab; its error and its Cancel are said;
// - it hides when a node is selected, folds, and stays folded across a
//   reload; the keyboard reaches it with `i`;
// - in the log layout, the canvas's corner line says the counts and opens to it;
// - opening it on a view of 100,000 edges takes 200 ms at most, and over
//   200,000 edges the figures wait to be asked for;
// - no page errors.
import { chromium } from "playwright";
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cargoTargetDir, DATA_DIR, WEB } from "../scripts/common";

const port = Number(Bun.argv[2] ?? 9132);
const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
const shots = Bun.argv[4];
const failures: string[] = [];
const check = (ok: boolean, label: string, detail = "") => {
  detail = detail.replace(/\s+/g, " ");
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(`${label}${detail ? `: ${detail}` : ""}`);
};

// ---------------------------------------------------------------- the server

const root = realpathSync(mkdtempSync(join(tmpdir(), "ursa-metrics-")));
mkdirSync(join(root, "data"), { recursive: true });
for (const f of ["karate_nodes.parquet", "karate_edges.parquet"]) copyFileSync(join(DATA_DIR, f), join(root, "data", f));
const server = Bun.spawn([bin, "serve", root, "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
process.on("exit", () => {
  server.kill();
  rmSync(root, { recursive: true, force: true });
});
let printed = "";
let link: string | undefined;
{
  const reader = server.stdout.getReader();
  while (!link || !/once the link has opened\.\n/.test(printed)) {
    const { value, done } = await reader.read();
    if (done) throw new Error(`ursa serve stopped:\n${printed}`);
    printed += new TextDecoder().decode(value);
    link = printed.match(/http:\/\/127\.0\.0\.1:\d+\/\S*\?token=[A-Za-z0-9_-]+/)?.[0];
  }
  reader.releaseLock();
}
console.log(printed.trim());

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, permissions: ["clipboard-read", "clipboard-write"] });
const errors: string[] = [];
const page = await context.newPage();
page.on("pageerror", (e) => errors.push(`page error: ${e.message}`));
page.on("console", (m) => {
  if (m.type() === "error" && !/WebSocket|Failed to load resource/.test(m.text())) errors.push(`console error: ${m.text()}`);
});
await page.addInitScript(() => {
  try {
    if (!sessionStorage.getItem("metrics-test")) {
      sessionStorage.setItem("metrics-test", "1");
      localStorage.setItem("ursa-console-layout", JSON.stringify({ right: 340, rows: { main: 0.24, right: 0.72 } }));
      localStorage.setItem("ursa-theme", "dark");
    }
  } catch {}
});
const connected = () => page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected", null, { timeout: 30_000 });
await page.goto(link!);
await connected();

/** Wait for `fn(arg)` to hold in the page; whether it did. */
const until = <A>(fn: (arg: A) => unknown, arg?: A, timeout = 20_000) =>
  page.waitForFunction(fn as any, arg, { timeout, polling: 50 }).then(
    () => true,
    () => false,
  );
const ev = <T, A = undefined>(fn: (arg: A) => T | Promise<T>, arg?: A): Promise<T> => page.evaluate(fn as any, arg);
/** Run SQL as the editor does, without a tab: its rows, bigints as numbers. */
const rowsOf = (sql: string): Promise<any[]> =>
  ev(async (sql) => {
    const { tableFromIPC } = await import("/console/vendor/arrow.mjs" as any);
    const r = await (window as any).ursaConsole.session.client.call("query", { sql, rows: 1000 });
    return r.arrow ? tableFromIPC(r.arrow).toArray().map((row: any) => Object.fromEntries(Object.entries(row.toJSON()).map(([k, v]) => [k, typeof v === "bigint" ? Number(v) : v]))) : [];
  }, sql);
/** How many nodes a reading has: "6 of 34" is 6. */
const nodesOf = (r: { lines: Record<string, string> }) => Number(r.lines.nodes.split(" ")[0]);
/** What a screen reader and the eye get of the section: each line's value and each bar. */
const read = () =>
  ev(() => {
    const box = document.querySelector("#inspector .mx") as HTMLElement;
    return {
      lines: Object.fromEntries([...box.querySelectorAll(".mx-line")].map((l) => [l.querySelector("dt")!.textContent, l.querySelector("dd")!.textContent])) as Record<string, string>,
      bars: Object.fromEntries([...box.querySelectorAll(".mx-group")].map((g) => [(g as HTMLElement).dataset.figure, [...g.querySelectorAll("li")].map((li) => [li.querySelector(".mx-name")!.textContent, li.querySelector(".mx-count")!.textContent, li.querySelector(".visually-hidden")!.textContent])])) as Record<string, string[][]>,
    };
  });
const figures = (): Promise<any> => ev(() => (window as any).ursaConsole.inspector.metrics.state());
const settled = () =>
  until(() => {
    const u = (window as any).ursaConsole;
    const i = u.results.pane()?.view()?.info();
    const m = u.inspector.metrics.state();
    return i?.layoutDone && !i.pending && !i.fitting && (!m.open || (m.current && m.figures));
  }, undefined, 60_000);
const draw = async (command: string) => {
  await ev((c) => (window as any).ursaConsole.results.command(c), command);
  await settled();
};
const recorded = (): Promise<string[]> => ev(() => (window as any).ursaConsole.record.entries().map((e: any) => `${e.op} ${e.summary}`));

/** The SQL of the figure called `name`, by its button. */
async function copied(name: string): Promise<string> {
  await ev(() => navigator.clipboard.writeText(""));
  await page.locator(`#inspector .mx-copy[data-figure="${name}"]`).click();
  await until(async () => (await navigator.clipboard.readText()) !== "", undefined, 5_000);
  return ev(() => navigator.clipboard.readText());
}
const sorted = (rows: unknown[]) => JSON.stringify(rows.map((r) => JSON.stringify(r)).sort());

/** Check that what the section says is what its SQL, copied and run, gives. */
async function agrees(when: string, category: string | null) {
  const shown = await read();
  const wrong: string[] = [];
  const compare = (what: string, page: unknown, sql: unknown) => JSON.stringify(page) === JSON.stringify(sql) || wrong.push(`${what}: the page says ${JSON.stringify(page)}, SQL ${JSON.stringify(sql)}`);
  for (const name of ["nodes", "edges", "components"]) {
    const [row] = await rowsOf(await copied(name));
    compare(name, shown.lines[name].split(" ")[0], row[name].toLocaleString("en-US"));
  }
  const [{ density }] = await rowsOf(await copied("density"));
  compare("density", Number(shown.lines.density), Number(density.toPrecision(3)));
  const degrees = await rowsOf(await copied("degree"));
  // (SQL has no row for an empty bin; the page shows its zero.)
  compare("degrees", shown.bars.degree.filter(([, n]) => n !== "0").map(([bin, n]) => [bin.split("–")[0], n]), degrees.map((r) => [r.degree.toLocaleString("en-US"), r.nodes.toLocaleString("en-US")]));
  if (category) {
    const sizes = await rowsOf(await copied(category));
    const ours = shown.bars[category].map(([name, n]) => [name, n]);
    const theirs = sizes.map((r) => [r.category === null ? "no value" : String(r.category), r.nodes.toLocaleString("en-US")]);
    if (sorted(ours) !== sorted(theirs)) wrong.push(`${category}: the page says ${JSON.stringify(ours)}, SQL ${JSON.stringify(theirs)}`);
  }
  check(wrong.length === 0, `the figures are their SQL's ${when}`, wrong.join("; ") || JSON.stringify({ ...shown.lines, ...(category ? { [category]: shown.bars[category].map(([n, c]) => `${n} ${c}`) } : {}) }));
}

// ---------------------------------------------------------------- karate

const section = page.locator("#inspector .mx");
check(!(await section.isVisible()), "with no graph shown, there are no metrics");
for (const sql of [
  "CREATE VIEW members AS SELECT * FROM 'data/karate_nodes.parquet'",
  "CREATE VIEW ties AS SELECT * FROM 'data/karate_edges.parquet'",
  "CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id))",
])
  await rowsOf(sql);

const before = (await recorded()).length;
await draw(".graph karate COLOR BY club");
const all = await read();
check(
  (await section.isVisible()) && all.lines.nodes === "34 of 34" && all.lines.edges === "78 of 78" && all.lines.density === "0.0695" && all.lines.components === "1",
  "a graph shown has its nodes and edges, of those in the graph, its density and its components",
  JSON.stringify(all.lines),
);
check(all.bars.degree.length === 17 && all.bars.degree[1].join() === "2,11,degree 2: 11 nodes" && all.bars.degree[6][1] === "0", "its degrees are bars, each with its count in text and a name to be read", JSON.stringify(all.bars.degree));
check(all.bars.club.map((b) => b[2]).join() === "club Mr. Hi: 17 nodes,club Officer: 17 nodes", "coloured by a category, it has each one's size", JSON.stringify(all.bars.club));
check(await page.locator("#inspector .ix-empty").isVisible(), "and what to select is still said");
const made = (await recorded()).slice(before);
check(made.length === 1 && made[0].startsWith("graph.open"), "the Record has the drawing, and nothing of the metrics", JSON.stringify(made));
await agrees("of the whole graph", "club");

const HOP = "SELECT * FROM hop(karate, seeds => [16], steps => 2, direction => 'both')";
await draw(`.graph ${HOP}`);
const hop = await read();
await agrees("of a second graph tab, coloured by a query's column", "distance");
const wide = (await recorded()).length;
await draw(".expand 0");
const expanded = await read();
const steps = (await recorded()).slice(wide);
check(nodesOf(expanded) > nodesOf(hop) && steps.length === 1, "an expand is counted, and is the only entry", `${hop.lines.nodes} → ${expanded.lines.nodes} ${JSON.stringify(steps)}`);
await agrees("after the expand", "distance");
await draw(".hide 0");
const hidden = await read();
check(nodesOf(hidden) === nodesOf(expanded) - 1 && Number(hidden.lines.components) > 1, "a hide is counted", JSON.stringify(hidden.lines));
await agrees("after the hide", "distance");
await draw(".undo");
check(JSON.stringify(await read()) === JSON.stringify(expanded), "an undo brings the figures back");
await draw(`.graph ${HOP} COLOR BY club`);
await draw(".expand 0");
await agrees("of a query's nodes coloured by a table's column, some added since", "club");
await draw(".graph SELECT * FROM louvain(karate)");
await agrees("of communities", "louvain");
await draw(".graph karate COLOR BY label_propagation");
await agrees("coloured by an algorithm", "label_propagation");
if (shots) {
  mkdirSync(shots, { recursive: true });
  await page.mouse.move(700, 890);
  await page.screenshot({ path: join(shots, "metrics-workspace-dark-1440x900.png") });
}

// The tab shown is the one described.
await ev(() => (window as any).ursaConsole.results.tabs()[0].select());
await settled();
check((await figures()).graph === "g1" && (await read()).lines.nodes === "34 of 34" && Boolean((await read()).bars.club), "with several graph tabs, the figures are of the one shown", JSON.stringify((await figures()).graph));

// ---------------------------------------------------------------- a metric of the graph, ranked

const rank = page.locator("#inspector .rk");
const ranked = (): Promise<any> => ev(() => (window as any).ursaConsole.inspector.rank.state());
const rows = () => ev(() => [...document.querySelectorAll("#inspector .rk-row")].map((r) => [(r.querySelector(".rk-key") ?? r.querySelector(".rk-name"))!.textContent, r.querySelector(".rk-value")!.textContent, r.getAttribute("aria-disabled") ?? "", r.getAttribute("aria-label")]));
const runMetric = async (id: string) => {
  await rank.locator(".rk-select").selectOption(id);
  await rank.locator(".rk-run").click();
  await until((id) => {
    const s = (window as any).ursaConsole.inspector.rank.state();
    return s && !s.running && (s.metric === id || s.error);
  }, id);
};
const legendText = () => ev(() => (document.querySelector("#results-graph-legend") as HTMLElement).innerText.replace(/\s+/g, " ").trim());
const looks = (): Promise<any> => ev(() => { const v = (window as any).ursaConsole.results.pane().view(); const s = v.snapshotState(); return { camera: [...s.camera].join(), at: [...s.positions.slice(0, 4)].join(), n: s.nodes }; });
const sizeMark = rank.locator(".rk-mark");

const unranked = (await recorded()).length;
await runMetric("pagerank");
const ranking = (await recorded()).slice(unranked);
check(ranking.length === 1 && /^query SELECT id, pagerank FROM pagerank\(karate/.test(ranking[0]), "a metric runs once, as your own query in the Record", JSON.stringify(ranking));
check(await until(() => /PageRank of karate: 34 nodes, ranked/.test(document.querySelector('#inspector [aria-live="polite"]')!.textContent!), undefined, 5_000), "and is announced politely, in the panel's one live region");
await ev(() => navigator.clipboard.writeText(""));
await rank.locator(".mx-copy").click();
await until(async () => (await navigator.clipboard.readText()) !== "", undefined, 5_000);
const sqlRows = await rowsOf(await ev(() => navigator.clipboard.readText()));
const listed = await rows();
check(listed.length === 10 && JSON.stringify(listed.map((r) => r[0])) === JSON.stringify(sqlRows.slice(0, 10).map((r) => String(r.id))) && Number(listed[0][1]) === Number(sqlRows[0].pagerank.toPrecision(3)), "its list is what its SQL gives, in order", JSON.stringify(listed.slice(0, 3)));
await rank.locator(".mx-link").click();
check((await rows()).length === 34, "and shows the rest when asked");

const beforeMark = await looks();
const marking = (await recorded()).length;
await sizeMark.click();
check((await ranked()).size === "pagerank" && /size: pagerank/.test(await legendText()) && (await sizeMark.getAttribute("aria-pressed")) === "true", "it sizes the nodes, and the legend says so", await legendText());
check(JSON.stringify(await looks()) === JSON.stringify(beforeMark) && (await recorded()).length === marking, "with nothing drawn again, nor recorded");
await runMetric("betweenness");
check(/size: betweenness/.test(await legendText()), "another metric takes its place", await legendText());
const own = await legendText();
await runMetric("community");
check(/colour: club/.test(await legendText()) && /size: betweenness/.test(await legendText()), "communities leave the colours be until asked", await legendText());
await sizeMark.click();
const groupsListed = await rows();
const louvain = await rowsOf("SELECT louvain, count(*) AS n FROM louvain(karate, seed => 1) GROUP BY louvain ORDER BY n DESC");
check(/colour: community/.test(await legendText()) && JSON.stringify(groupsListed.map((r) => r[1])) === JSON.stringify(louvain.map((r) => String(r.n))), "then colour the nodes, listed by size", `${await legendText()} ${JSON.stringify(groupsListed.map((r) => r[3]))}`);
await sizeMark.click();
check((await legendText()) === own, "and pressed again, give the drawing's own back", await legendText());
await sizeMark.click();

// Through the steps of the drawing, and another tab.
await ev(() => (window as any).ursaConsole.results.tabs()[1].select());
await settled();
check((await ranked()) === null && !/community|betweenness/.test(await legendText()) && (await rows()).length === 0, "another tab has its own metric", await legendText());
await runMetric("degree");
await sizeMark.click();
const beyond = (await rows()).filter((r) => r[2]);
const inView = nodesOf(await read());
check(/size: degree/.test(await legendText()), "which can size it too");
await draw(".hide 0");
await draw(".undo");
check(/size: degree/.test(await legendText()) && nodesOf(await read()) === inView, "its sizes stay through a step and its undo", await legendText());
check(beyond.every((r) => /not in this view$/.test(r[3]!)), "a node that is not drawn says so", JSON.stringify(beyond));
await ev(() => (window as any).ursaConsole.results.tabs()[0].select());
await settled();
await until(() => /community/.test((document.querySelector("#results-graph-legend") as HTMLElement).innerText));
check(/size: betweenness/.test(await legendText()) && /colour: community/.test(await legendText()), "and the first tab gets its own back", await legendText());

await runMetric("degree");
const [hub] = await rows();
await rank.locator(".rk-row").first().click();
check(await ev((key) => { const i = (window as any).ursaConsole.results.pane().view().info(); return i.selection.length === 1 && String(i.picked.id) === key && document.activeElement?.tagName === "CANVAS"; }, hub[0]!), "a row selects its node, and the keyboard goes to the view", JSON.stringify(hub));
const inspectorText = await page.locator("#inspector").innerText();
check(/degree/.test(inspectorText) && !(await rank.isVisible()), "whose own panel is shown");
await page.keyboard.press("Escape");
check(await until(() => (document.querySelector("#inspector .rk") as HTMLElement).checkVisibility()) && (await rows()).length === 10, "and cleared, the list is back");

// ---------------------------------------------------------------- the whole graph, counted when asked for

// (karate's are known: it was drawn whole. Another graph's are not.)
await rowsOf("CREATE PROPERTY GRAPH club VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id))");
await draw(`.graph ${HOP.replace("karate", "club")}`);
const count = page.locator("#inspector .mx-link", { hasText: "Count all of club" });
check((await read()).lines.nodes === String(nodesOf(hop)) && (await count.isVisible()), "what the graph has beyond a query's view is not known until asked", JSON.stringify((await read()).lines));
const uncounted = (await recorded()).length;
await count.click();
await until(() => /of 34/.test(document.querySelector("#inspector .mx-line dd")!.textContent!));
const counting = (await recorded()).slice(uncounted);
const counted = (await read()).lines;
check(counted.nodes === `${nodesOf(hop)} of 34` && counted.edges.endsWith(" of 78") && counting.length === 1 && /club\.nodes/.test(counting[0]), "asked, it is counted, as your own query in the Record", `${JSON.stringify(counted)} ${JSON.stringify(counting)}`);

// ---------------------------------------------------------------- a selection, folding, the keyboard

const canvas = page.locator("#results-graph-stage canvas");
await canvas.focus();
await page.keyboard.press("i");
check(await ev(() => document.activeElement?.classList.contains("rk-select") ?? false), "i in the graph goes to the metrics");
await page.keyboard.press("Escape");
check(await ev(() => document.activeElement?.tagName === "CANVAS"), "and Esc goes back");
await draw(".find 16");
check(!(await section.isVisible()) && (await ev(() => (window as any).ursaConsole.inspector.state().showing)) === "graph", "a node selected takes its place");
await canvas.focus();
await page.keyboard.press("Escape");
check((await until(() => (document.querySelector("#inspector .mx") as HTMLElement).checkVisibility())) && (await read()).lines.nodes === counted.nodes, "and cleared, gives it back");

const toggle = page.locator("#inspector .mx-toggle");
await toggle.click();
check((await toggle.getAttribute("aria-expanded")) === "false" && !(await page.locator("#metrics-body").isVisible()), "it folds");
await draw(".expand 0");
const folded = await figures();
check(!folded.current, "folded, nothing is worked out");
await page.reload();
await connected();
// (The page's last graph tab is drawn again first.)
await settled();
await draw(`.graph ${HOP}`);
check((await toggle.getAttribute("aria-expanded")) === "false", "and stays folded across a reload");
await toggle.click();
await settled();
check(nodesOf(await read()) === nodesOf(hop), "opened, it has the figures of the graph as it is");

// ---------------------------------------------------------------- the log layout

await page.locator("#to-log").click();
const about = page.locator(".canvas-about");
await until(() => /nodes/.test((document.querySelector(".canvas-about") as HTMLElement).innerText));
check((await about.isVisible()) && new RegExp(`^${nodesOf(hop)} nodes · \\d+ edges\\s*Details$`).test((await about.innerText()).replace(/\s+/g, " ")), "in the log layout, the canvas's corner line has the counts", await about.innerText());
check(!(await section.isVisible()), "with the metrics put away");
await about.click();
await settled();
check((await section.isVisible()) && nodesOf(await read()) === nodesOf(hop), "which it opens to");
if (shots) await page.screenshot({ path: join(shots, "metrics-log-dark-1440x900.png") });
await agrees("in the log layout", "distance");
await about.click();
check(!(await section.isVisible()), "and closes again");
await page.locator("#rail-graph").click();

// ---------------------------------------------------------------- large views

await rowsOf("CREATE TABLE many AS SELECT (value * 7919 + value / 3) % 30000 AS src, (value * value + value * 31) % 30000 AS dst FROM generate_series(1, 100000)");
await toggle.click(); // folded: the drawing alone
await draw(".graph SELECT src, dst FROM many");
await until(() => (window as any).ursaConsole.results.pane().view().info().layoutDone, undefined, 120_000);
const took = await ev(async () => {
  const toggle = document.querySelector("#inspector .mx-toggle") as HTMLButtonElement;
  const start = performance.now();
  toggle.click();
  while (document.querySelector("#inspector .mx-line[data-figure=edges] .mx-value")?.textContent !== "100,000") await new Promise((r) => setTimeout(r, 1));
  // Laid out, as it will be painted.
  document.body.offsetHeight;
  return performance.now() - start;
});
check(took <= 200, "opening it on a view of 100,000 edges takes 200 ms at most", `${took.toFixed(0)} ms, ${(await figures()).ms.toFixed(0)} ms of it working out and drawing the figures`);
await agrees("of 100,000 edges", null);

await rowsOf("CREATE TABLE more AS SELECT (value * 7919 + value / 3) % 30000 AS src, (value * value + value * 31) % 30000 AS dst FROM generate_series(1, 200001)");
await ev(() => (window as any).ursaConsole.results.command(".graph SELECT src, dst FROM more"));
const link2 = page.locator("#inspector .mx-link", { hasText: "Work out the rest" });
await link2.waitFor({ timeout: 60_000 });
const large = await read();
check(large.lines.edges === "200,001" && large.lines.density === undefined && !large.bars.degree, "over 200,000 edges, only the counts are there", JSON.stringify(large));
await link2.click();
check(await until(() => Boolean((window as any).ursaConsole.inspector.metrics.state()?.figures), undefined, 60_000) && Boolean((await read()).lines.components), "until the rest is asked for", JSON.stringify((await read()).lines));

check(await rank.locator(".rk-run").isDisabled() && /property graph/.test(await rank.innerText()), "a query's edges have no metric to run, and it says why", await rank.innerText());

// Cancelled, and failed: on a graph large enough to be caught at it.
await rowsOf("CREATE VIEW spots AS SELECT value AS id FROM generate_series(0, 29999)");
await rowsOf("CREATE PROPERTY GRAPH big VERTEX TABLES (spots KEY (id)) EDGE TABLES (more SOURCE KEY (src) REFERENCES spots (id) DESTINATION KEY (dst) REFERENCES spots (id))");
await ev(() => (window as any).ursaConsole.results.command(".graph SELECT * FROM hop(big, seeds => [1], steps => 1, direction => 'both')"));
await settled();
await rank.locator(".rk-select").selectOption("betweenness");
await rank.locator(".rk-run").click();
check(await until(() => document.querySelector("#inspector .rk-run")!.textContent === "Cancel"), "while it runs, Run is Cancel");
await rank.locator(".rk-run").click();
check((await until(() => (window as any).ursaConsole.inspector.rank.state()?.running === false)) && (await rows()).length === 0 && (await ranked()).error === null, "cancelled, it lists nothing", JSON.stringify(await ranked()));
await rowsOf("DROP PROPERTY GRAPH big");
await runMetric("degree");
check(/Could not run Degree: /.test(await rank.innerText()) && (await rank.locator(".rk-run").innerText()) === "Run", "one that fails says why, and can be run again", await rank.innerText());

check(errors.length === 0, "no page errors", errors.join(" | "));
await browser.close();
if (failures.length) {
  console.log(`\n${failures.length} failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("\nall passed");
process.exit(0);
