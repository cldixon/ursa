// Acting on the nodes of a Graph view (URSA-28) in the Console, over `ursa
// serve`: what tests/graph-actions.ts checks in the Web Shell is not repeated;
// here is what the Console adds. A drag, the menu and the keys go to the
// Record as commands, the session has the pins, the camera stays, and the
// menu's Inspect opens the log layout's Inspector.
//
//   bun tests/console-graph-actions.ts [port] [ursa binary] [shots dir]
//
// Build dist/ and dist-console/ first (bun scripts/build.ts --no-engine).
import { chromium } from "playwright";
import { join } from "node:path";
import { cargoTargetDir, REPO, WEB } from "../scripts/common";

const port = Number(Bun.argv[2] ?? 8986);
const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
const shots = Bun.argv[4];
let failed = 0;
const check = (ok: boolean, label: string, detail: unknown = "") => {
  if (!ok) failed++;
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail === "" ? "" : `: ${typeof detail === "string" ? detail : JSON.stringify(detail)}`}`);
};

const server = Bun.spawn([bin, "serve", join(REPO, "datasets"), "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
const reader = server.stdout.getReader();
let printed = "";
let link: string | undefined;
while (!link) {
  const { value, done } = await reader.read();
  if (done) throw new Error(`ursa serve stopped:\n${printed}`);
  printed += new TextDecoder().decode(value);
  link = printed.match(/http:\/\/127\.0\.0\.1:\d+\/\S*\?token=[A-Za-z0-9_-]+(?=\s)/)?.[0];
}

const browser = await chromium.launch();
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2 });
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(link);
  const connected = () => page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected", null, { timeout: 30_000 });
  await connected();
  const run = async (sql: string): Promise<void> => {
    const r = await page.evaluate((sql) => (window as any).ursaConsole.run(sql).then((r: any) => ({ error: r.error?.message ?? null })), sql);
    if (r.error) throw new Error(`${sql}: ${r.error}`);
  };
  const info = (): Promise<any> => page.evaluate(() => (window as any).ursaConsole.results.pane()?.view()?.info());
  const settled = async () => {
    await page.waitForFunction(
      () => {
        const g = (window as any).ursaConsole.results.pane()?.view()?.info();
        return g && g.frames > 0 && g.layoutDone && !g.pending && !g.frame.partial && !g.room.waits;
      },
      null,
      { timeout: 60_000, polling: 100 },
    );
    await page.waitForTimeout(400);
  };
  const until = (n: { pinned?: number; nodes?: number }) =>
    page
      .waitForFunction(
        (n) => {
          const g = (window as any).ursaConsole.results.pane()?.view()?.info();
          return g && (n.pinned === undefined || g.pinned.length === n.pinned) && (n.nodes === undefined || g.nodes === n.nodes);
        },
        n,
        { timeout: 10_000, polling: 50 },
      )
      .then(settled)
      .catch(() => {});
  for (const sql of [
    "CREATE VIEW members AS SELECT * FROM 'karate_nodes.csv'",
    "CREATE VIEW ties AS SELECT * FROM 'karate_edges.csv'",
    "CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id))",
    "SELECT * FROM pagerank(karate)",
  ])
    await run(sql);
  await page.locator(".rs-panel:not([hidden]) .rs-view-tab[data-view=graph]").click();
  await settled();

  const canvas = page.locator("#results-graph-stage canvas");
  const at = async (id: number) => {
    const box = (await canvas.boundingBox())!;
    const p = await page.evaluate((id) => (window as any).ursaConsole.results.pane().view().nodePlace(id), id);
    return { x: box.x + p.x, y: box.y + p.y };
  };
  const shot = async (name: string) => shots && (await page.screenshot({ path: `${shots}/round3-pane-${name}.png` }));
  const record = () => page.locator("#history").innerText();
  const press = async (key: string) => {
    await page.keyboard.press(key);
    await settled();
  };

  // A drag.
  const camera = (await info()).camera.join();
  const from = await at(33);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x - 90, from.y - 50, { steps: 8 });
  await page.mouse.up();
  await until({ pinned: 1 });
  const to = await at(33);
  const off = Math.hypot(to.x - from.x + 90, to.y - from.y + 50);
  check((await info()).pinned.join() === "33" && off < 1 && (await info()).camera.join() === camera, "a drag pins the node where it is dropped, and the camera stays", `off by ${off.toFixed(2)} px`);
  check((await record()).includes(".pin 33 AT"), "the Record has the pin");
  await shot("pinned");
  const pins = await page.evaluate(() => (window as any).ursaConsole.session.run("query", { sql: "SELECT CASE WHEN count(*) = 1 AND min(id) = '33' THEN 1 ELSE 1 / 0 END FROM explorer.nodes WHERE pinned" }).then((r: any) => "33 alone", (e: Error) => e.message));
  check(pins === "33 alone", "explorer.nodes has it pinned", pins);

  // The menu.
  const other = await at(0);
  await page.mouse.click(other.x, other.y, { button: "right" });
  const menu = page.locator(".graph-menu");
  check((await menu.getAttribute("aria-label")) === "node 0" && (await info()).selection[0]?.id == 0, "a right click opens the node's menu", (await info()).selection);
  check((await info()).selection[0]?.label === "members" && "name" in (await info()).selection[0], "info().selection has the node's name and label");
  await page.waitForTimeout(300);
  await shot("menu");
  await page.keyboard.press("Escape");
  check((await menu.count()) === 0 && (await page.evaluate(() => document.activeElement?.tagName)) === "CANVAS", "Esc closes it, back on the canvas");

  // Hide others: node 0 and its neighbours, by the keys.
  for (const id of [1, 2, 33]) {
    const p = await at(id);
    await page.keyboard.down("Shift");
    await page.mouse.click(p.x, p.y);
    await page.keyboard.up("Shift");
  }
  await settled();
  const seen = (await info()).camera.join();
  await canvas.focus();
  await page.keyboard.press("Shift+H");
  await until({ nodes: 4 });
  check((await info()).nodes === 4 && (await record()).includes(".hide others 0 1 2 33") && (await info()).camera.join() === seen, "H keeps the selection, named in the Record, and the camera stays", (await info()).nodes);
  await shot("hide-others");
  await page.keyboard.press("u");
  await until({ nodes: 34 });
  check((await info()).nodes === 34 && (await info()).pinned.join() === "33", "u brings them back, the pin kept");

  // A drawing that names its nodes: the selection has the name.
  await page.evaluate(() => (window as any).ursaConsole.editor.insert(".graph karate LABEL BY club", { statement: true, run: true }));
  await page.waitForFunction(() => (window as any).ursaConsole.results.pane()?.view()?.info()?.pinned.length === 0, null, { timeout: 15_000 });
  await settled();
  const p7 = await at(7);
  await page.mouse.click(p7.x, p7.y);
  await settled();
  check((await info()).selection[0]?.name === "Mr. Hi", "info().selection has the name the drawing gives the node", (await info()).selection);

  // The log layout.
  await page.evaluate(() => (window as any).ursaConsole.layout.setLayout("log"));
  await settled();
  const p5 = await at(5);
  await page.mouse.click(p5.x, p5.y, { button: "right" });
  await page.locator(".graph-menu [data-action=inspect]").click();
  await page.waitForTimeout(200);
  check(await page.evaluate(() => document.querySelector("#inspector")!.classList.contains("open") && !!document.activeElement?.closest("#inspector")), "in the log layout the menu's Inspect opens the Inspector and goes to it");
  await press("Escape");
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
