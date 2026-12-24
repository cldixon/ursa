// The names, arrowheads and weights on the graph view (URSA-26, URSA-27), in
// the console over `ursa serve`:
//
// - karate, at the zoom it is fitted to: a name on each of its 34 nodes, none
//   over another, and an arrowhead on each edge;
// - the hovered and the selected node's names say so, and are always there;
// - the names follow a pan, and are chosen again after a zoom;
// - rows with a weight are drawn by it, and the legend says so.
//
//   bun tests/graph-names.ts [port] [ursa binary]
//
// Build dist/ and dist-console/ first (bun scripts/build.ts --no-engine).
import { chromium } from "playwright";
import { join } from "node:path";
import { cargoTargetDir, REPO, WEB } from "../scripts/common";

const port = Number(Bun.argv[2] ?? 8984);
const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
let failed = 0;
const check = (ok: boolean, label: string, detail: unknown = "") => {
  if (!ok) failed++;
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail === "" ? "" : `: ${typeof detail === "string" ? detail : JSON.stringify(detail)}`}`);
};

const args = ["serve", join(REPO, "datasets"), "--port", String(port), "--no-open"];
const server = Bun.spawn([bin, ...args, "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
const reader = server.stdout.getReader();
let printed = "";
let link: string | undefined;
while (!link) {
  const { value, done } = await reader.read();
  if (done) throw new Error(`ursa serve stopped:\n${printed}`);
  printed += new TextDecoder().decode(value);
  link = printed.match(/http:\/\/127\.0\.0\.1:\d+\/\S*\?token=[A-Za-z0-9_-]+(?=\s)/)?.[0];
}

type Name = { node: number; text: string; mark: string | null; x: number; y: number; width: number; height: number };
const browser = await chromium.launch();
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(link);
  const connected = () => page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected", null, { timeout: 30_000 });
  await connected();
  await page.evaluate(() => localStorage.setItem("ursa-console-layout", JSON.stringify({ rows: { main: 0.15 } })));
  await page.reload();
  await connected();
  const run = (sql: string) => page.evaluate((sql) => (window as any).ursaConsole.run(sql).then((r: any) => r.error?.message ?? null), sql);
  const info = () => page.evaluate(() => (window as any).ursaConsole.results.pane().view().info());
  const names = async (): Promise<Name[]> => (await info()).names;
  const settled = async () => {
    await page.waitForFunction(
      () => {
        const g = (window as any).ursaConsole.results.pane()?.view()?.info();
        return g && g.frames > 0 && g.layoutDone && !g.pending && !g.frame.partial && g.names.length > 0;
      },
      null,
      { timeout: 60_000, polling: 100 },
    );
    // A frame more, for what came with the last.
    await page.waitForTimeout(300);
  };
  const draw = async (sql: string) => {
    const error = await run(sql);
    if (error) throw new Error(error);
    await page.locator(".rs-panel:not([hidden]) .rs-view-tab[data-view=graph]").click();
    await settled();
  };
  const overlaps = (list: Name[]) =>
    list.flatMap((a, i) =>
      list
        .slice(i + 1)
        .filter((b) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height - 1 && b.y < a.y + a.height - 1)
        .map((b) => `${a.text}/${b.text}`),
    );

  for (const sql of [
    "CREATE VIEW members AS SELECT * FROM 'karate_nodes.csv'",
    "CREATE VIEW ties AS SELECT * FROM 'karate_edges.csv'",
    "CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id))",
  ]) {
    const error = await run(sql);
    if (error) throw new Error(error);
  }

  await draw("SELECT * FROM pagerank(karate)");
  const g = await info();
  check(g.names.length === 34 && new Set(g.names.map((n: Name) => n.text)).size === 34, "karate: every node has its name", g.names.length);
  check(overlaps(g.names).length === 0, "karate: no name is over another", overlaps(g.names));
  check(g.marks.arrows === 78 && g.marks.weighted === 0, "karate: an arrowhead on each edge, and no weights", g.marks);
  const canvas = page.locator("#results-graph-stage canvas");
  check((await canvas.count()) === 1, "the names are elements, not a second canvas");
  check((await page.locator(".graph-names").getAttribute("aria-hidden")) === "true", "and hidden from assistive technology, which has the header");

  const box = (await canvas.boundingBox())!;
  const place = () => page.evaluate(() => (window as any).ursaConsole.results.pane().view().nodePlace(33));
  const at = await place();
  await page.mouse.move(box.x + at.x, box.y + at.y);
  await page.waitForFunction(() => (window as any).ursaConsole.results.pane().view().info().names.some((n: any) => n.mark === "hovered"), null, { timeout: 5000 }).catch(() => {});
  check((await names()).find((n) => n.mark === "hovered")?.text === "33", "the hovered node's name says so");
  await page.mouse.click(box.x + at.x, box.y + at.y);
  await page.waitForTimeout(900);
  const picked = await info();
  check(picked.names[0]?.text === "33" && picked.names[0]?.mark === "selected", "the selected node's name comes first and says so", picked.names[0]);
  check(picked.marks.highlighted === 17, "its edges have arrowheads of their own", picked.marks);

  const before = await names();
  await canvas.focus();
  await page.keyboard.press("ArrowUp");
  await page.waitForTimeout(400);
  const moved = (await names()).find((n) => n.text === "33")!;
  check(Math.abs(moved.y - before[0].y - 40) < 1.5 && Math.abs(moved.x - before[0].x) < 1.5, "a pan takes the names with it", { from: before[0].y, to: moved.y });
  for (let i = 0; i < 8; i++) await page.keyboard.press("+");
  await page.waitForTimeout(500);
  const near = await names();
  check(near.length > 0 && near.length < 34 && overlaps(near).length === 0, "zoomed in, the nodes in view alone are named", near.length);

  await draw("SELECT src, dst, src + 1 AS weight FROM 'karate_edges.csv'");
  const weighed = await info();
  check(weighed.marks.weighted === 78, "a weight column draws every edge by it", weighed.marks);
  const legend = await page.locator("#results-graph-pane .graph-legend .weight").innerText().catch(() => "");
  check(/width:\s*weight\s+1–33/.test(legend), "and the legend names it and its range", legend);
  check(errors.length === 0, "no page errors", errors);
} catch (e) {
  check(false, "the checks ran to the end", String(e));
} finally {
  await browser.close();
  server.kill("SIGINT");
  await Promise.race([server.exited, Bun.sleep(8000)]);
}
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
