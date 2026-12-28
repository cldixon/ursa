// End-to-end test of the Console's core (web/console/core.js, design/console.md
// §6.1), the page at /console/, in headless Chromium.
//
//   bun tests/console-core.ts [port] [ursa binary] [shots dir]    over `ursa serve`
//   bun tests/console-core.ts URL [shots dir]                     the hosted page
//
// The URL is the hosted page's: /console/ on scripts/preview.ts (after `bun run
// build`) or a preview, or https://console.ursagraph.dev/. It checks:
//
// - every dataset in the menu around it (console/demos.js): it opens on its
//   graph, its tables and graphs are listed as the catalog has them, each of
//   them pressed is queried, and nothing in the Console says what the data is;
// - a query a person wrote is not lost when something in the list is pressed;
// - one selection: a node picked in the graph is marked in the table, and a
//   row picked in the table is ringed in the graph, with its values beside it;
// - the layout: the result has the window; the query minimizes and widens, the
//   panels open and close, one button clears all of it and brings it back,
//   and what is open is kept; the drawing rests in the middle of the window, and
//   none of that moves it;
// - the history: what ran is listed, and one pressed goes back in the query
//   without running;
// - a query that is wrong says so and leaves the last result where it was;
// - on a phone nothing is wider than the screen; and light is light;
// - over `ursa serve`: with no example the page is the shared session, its
//   tables listed and its query kept; an example is in a session of its own,
//   and leaves the database file served as it was; Stop; and connecting again;
// - and on every page: no error, no refused request, none to another origin.
import { chromium, type Page } from "playwright";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DATASETS } from "../demo/datasets";
import { cargoTargetDir, REPO, WEB } from "../scripts/common";

const hosted = /^https?:/.test(Bun.argv[2] ?? "");
const shots = Bun.argv[hosted ? 3 : 4];
if (shots) mkdirSync(shots, { recursive: true });
/** Rows that are nodes, with a number and a category: what sizes and colours them. */
const PAGERANK = "SELECT id, club, pagerank FROM members JOIN pagerank(karate, direction => 'both') USING (id) ORDER BY pagerank DESC";
/** A long statement: a sum over 10^11 rows, which runs until it is stopped. */
const FOREVER = "SELECT sum(value) AS s FROM range(0, 100000000000)";
let failed = 0;
const check = (ok: boolean, label: string, detail: unknown = "") => {
  if (!ok) failed++;
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail === "" ? "" : `: ${typeof detail === "string" ? detail : JSON.stringify(detail)}`}`);
};

// ---------------------------------------------------------------- the server

const root = mkdtempSync(join(tmpdir(), "ursa-core-"));
const club = join(root, "club.ursa");
let base = Bun.argv[2] ?? "";
let link = base;
let server: ReturnType<typeof Bun.spawn> | undefined;
async function serve() {
  const port = Number(Bun.argv[2] ?? 8987);
  const bin = resolve(Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa"));
  for (const f of ["karate_nodes.csv", "karate_edges.csv"]) copyFileSync(join(REPO, "datasets", f), join(root, f));
  const define = Bun.spawnSync([bin, club, "-c", "CREATE VIEW members AS SELECT id, 'mine' AS club FROM 'karate_nodes.csv'"], { cwd: root });
  if (define.exitCode) throw new Error(define.stderr.toString());
  const child = Bun.spawn([bin, "serve", club, "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
  server = child;
  const reader = child.stdout.getReader();
  let printed = "";
  let found: string | undefined;
  while (!found) {
    const { value, done } = await reader.read();
    if (done) throw new Error(`ursa serve stopped:\n${printed}`);
    printed += new TextDecoder().decode(value);
    found = printed.match(/http:\/\/127\.0\.0\.1:\d+\/console\/\?token=[A-Za-z0-9_-]+(?=\s)/)?.[0];
  }
  link = found;
  base = new URL("/console/", found).href;
}

// ---------------------------------------------------------------- the page

const browser = await chromium.launch();
type Options = Parameters<typeof browser.newContext>[0];

/** Open the page at `query`, run `drive` on it, and check that nothing went wrong on it. */
async function visit(name: string, query: string, drive: (page: Page) => Promise<void>, options: Options = {}, allowed: RegExp | null = null) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: shots ? 2 : 1, colorScheme: "dark", ...options });
  const page = await context.newPage();
  const wrong: string[] = [];
  page.on("pageerror", (e) => wrong.push(`page error: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && wrong.push(`console error: ${m.text()}`));
  page.on("request", (r) => /^https?:/.test(r.url()) && new URL(r.url()).origin !== new URL(base).origin && wrong.push(`left the origin: ${r.url()}`));
  try {
    // (The link's token becomes a cookie, which the address then does without.)
    if (!hosted) await page.goto(link);
    await page.goto(new URL(query, base).href);
    await page.waitForFunction(() => document.documentElement.dataset.console, null, { timeout: 60_000 });
    await drive(page);
    if (shots) {
      await page.waitForTimeout(800);
      await page.screenshot({ path: join(shots, `${name}.png`) });
    }
  } catch (e: any) {
    wrong.push(`stopped: ${e.message.split("\n")[0]}`);
    if (shots) await page.screenshot({ path: join(shots, `${name}-failed.png`) }).catch(() => {});
  }
  const left = wrong.filter((w) => !allowed?.test(w));
  check(!left.length, `${name}: nothing went wrong on the page`, left.join("; "));
  await context.close();
}

const state = (page: Page): Promise<any> => page.evaluate(() => (window as any).ursaConsole.state());
const said = (page: Page) => page.locator("#said").textContent();
/** The result shown is the one asked for: drawn, or in the table. */
const settled = (page: Page) =>
  page.waitForFunction(
    () => {
      const s = (window as any).ursaConsole.state();
      if (document.body.dataset.running) return false;
      if (s.view === "table") return !!document.querySelector("#table [role=row], #table tr");
      const g = (window as any).ursaConsole.pane.view()?.info();
      return s.graph === "drawn" && g?.frames > 0 && g.layoutDone;
    },
    null,
    { timeout: 60_000, polling: 100 },
  );
/** Type `sql` in place of the query, and press Run. */
async function ask(page: Page, sql: string) {
  await page.evaluate((sql) => (window as any).ursaConsole.editor.setText(sql), sql);
  await page.locator("#run").click();
}

if (!hosted) await serve();
try {
  // ---------------------------------------------------------------- the datasets
  for (const d of DATASETS)
    await visit(d.id, `?dataset=${d.id}`, async (page) => {
      await settled(page);
      const first = await state(page);
      check(first.view === "graph" && first.graph === "drawn", `${d.id}: opens drawn`, `${first.legend?.nodes} nodes, ${first.legend?.edges} edges`);
      const key = (await page.locator("#key").textContent()) ?? "";
      check(key.includes(`${first.legend.nodes.toLocaleString("en-US")} node`), `${d.id}: says what is drawn`, key);
      check(!/\bmeans\b|\beach colou?r\b/i.test(key), `${d.id}: and does not explain how to read it`, key);
      check(await page.locator("#data").isHidden(), `${d.id}: the data is not in the way`);
      await page.locator("#open-data").click();
      const names = await page.locator("#data b").allTextContents();
      const catalog: string[] = await page.evaluate(async () => {
        const c = await (window as any).ursaConsole.session.run("catalog");
        return [...c.graphs.map((g: any) => g.name), ...c.databases.flatMap((d: any) => d.schemas.filter((s: any) => s.name !== "explorer").flatMap((s: any) => s.tables.map((t: any) => t.name)))];
      });
      check(names.length === catalog.length && names.every((n, i) => n.endsWith(catalog[i])), `${d.id}: lists what the catalog has`, names.join(", "));
      const inside = (await page.locator("main, .core-left, aside").allInnerTexts()).join("\n");
      check(!inside.includes(d.note) && !inside.includes(d.title), `${d.id}: the Console says nothing of its own about the data`);
      for (const [i, name] of names.entries()) {
        const entry = page.locator("#data button").nth(i);
        await entry.click();
        // (Its own result, not the one before it.)
        await page.waitForFunction((n) => (window as any).ursaConsole.runs > n, i + 1, { timeout: 30_000 });
        await settled(page);
        const now = await state(page);
        const errors = await page.evaluate(() => (window as any).ursaConsole.editor.errors.length);
        check(now.rows > 0 && !errors, `${d.id}: ${name}, pressed, is queried`, `${now.rows} rows, as a ${now.view}`);
      }
    });

  // ---------------------------------------------------------------- one selection
  await visit("selection", "?dataset=karate", async (page) => {
    await settled(page);
    await ask(page, PAGERANK);
    await page.waitForFunction(() => (window as any).ursaConsole.state().legend?.size === "pagerank");
    await settled(page);
    // A click on a node, where it is drawn.
    const box = (await page.locator("#graph canvas").boundingBox())!;
    const at = await page.evaluate(() => (window as any).ursaConsole.pane.view().nodePlace(33));
    await page.mouse.click(box.x + at.x, box.y + at.y);
    await page.waitForFunction(() => (window as any).ursaConsole.state().picked?.row != null);
    const { picked } = await state(page);
    check(picked.from === "graph" && picked.kind === "node", "a node picked in the graph is the selection", picked.title);
    const beside = await page.locator(".core-selected dl").textContent();
    check(/pagerank/.test(beside!) && /club/.test(beside!) && /edges shown/.test(beside!), "its row is beside it", beside!);
    if (shots) await page.screenshot({ path: join(shots, "selection-graph.png") });
    await page.locator("#show-table").click();
    const row = page.locator('#table [aria-selected="true"]');
    await row.first().waitFor({ timeout: 5_000 });
    check((await row.first().textContent())!.includes(picked.key), "and it is marked in the table", (await row.first().textContent())!);
    // Another row, picked in the table, and back.
    await page.locator("#table [role=row]").nth(3).locator("[role=gridcell]").first().click();
    await page.waitForFunction((key) => (window as any).ursaConsole.state().picked?.key !== key, picked.key, { timeout: 5_000 }).catch(() => {});
    const next = (await state(page)).picked;
    check(next.from === "table" && next.key !== picked.key, "a row picked in the table takes its place", next.title);
    await page.locator("#show-graph").click();
    await page.waitForTimeout(900);
    const places = await page.evaluate(() => [0, 16, 33].map((i) => (window as any).ursaConsole.pane.view().nodePlace(i)));
    check(Math.hypot(places[0].x - places[2].x, places[0].y - places[2].y) > 100, "the graph is as large as it was", places);
    const ringed = await page.evaluate(() => (window as any).ursaConsole.pane.view().selected().nodes.map((n: any) => n.key));
    check(ringed.length === 1 && ringed[0] === next.key, "and is ringed in the graph", ringed);
    await page.locator("#graph canvas").focus();
    await page.keyboard.press("Escape");
    check((await state(page)).picked === null && (await page.locator("#picked").isHidden()), "Escape clears it, and its panel goes");
    // And its panel's own button.
    await page.evaluate(() => (window as any).ursaConsole.pane.view().selectFound([0]));
    await page.locator("#picked").waitFor();
    await page.locator("#picked .core-close").click();
    const left = await page.evaluate(() => (window as any).ursaConsole.pane.view().selected().nodes.length);
    check((await page.locator("#picked").isHidden()) && left === 0, "Close clears it, in the graph too");
  });

  // ---------------------------------------------------------------- the layout
  await visit("layout", "?dataset=karate", async (page) => {
    await settled(page);
    const box = (id: string) => page.locator(id).boundingBox();
    const result = (await box("#result"))!;
    check(result.width === 1440 && result.height === 900, "the result has the whole window", result);
    /** Where the drawing's nodes are, in the window. */
    const drawn = () =>
      page.evaluate(() => {
        const view = (window as any).ursaConsole.pane.view();
        const at = Array.from({ length: 34 }, (_, i) => view.nodePlace(i));
        return { left: Math.min(...at.map((p) => p.x)), right: Math.max(...at.map((p) => p.x)), top: Math.min(...at.map((p) => p.y)), bottom: Math.max(...at.map((p) => p.y)) };
      });
    const query = (await box("#query"))!;
    check(query.x < 40 && query.y < 80, "the query is at the upper left", query);
    check(query.width === 648, "and as wide as a line of SQL, by the window", query.width);
    const rest = await drawn();
    const middle = (rest.left + rest.right) / 2;
    check(Math.abs(middle - 720) < 40, "the drawing rests in the middle of the window", rest);
    const still = async (after: string) => {
      await page.waitForTimeout(700);
      const now = await drawn();
      check(Object.entries(rest).every(([k, v]) => Math.abs(now[k as keyof typeof now] - v) < 0.5), `the drawing stays where it is: ${after}`, now);
    };
    await page.locator("#query-size").click();
    await still("the query collapsed");
    const small = (await box("#query"))!;
    check(small.height < 60 && small.width <= 400 && (await page.locator(".cm-editor").isHidden()) && (await page.locator("#query-line").innerText()).startsWith("SELECT"), "collapsed, it is one small line", small);
    if (shots) await page.screenshot({ path: join(shots, "layout-minimized.png") });
    const runs = await page.evaluate(() => (window as any).ursaConsole.runs);
    await page.locator("#run").click();
    await page.waitForFunction((n) => (window as any).ursaConsole.runs > n, runs);
    check(true, "and still runs");
    await page.locator("#query-line").click();
    check(await page.locator(".cm-editor").isVisible(), "its line opens it");
    await page.waitForTimeout(300);
    // The keys: collapsed and open again, with the cursor where it was.
    const cursor = () => page.evaluate(() => (window as any).ursaConsole.editor.view.state.selection.main.head);
    await page.evaluate(() => (window as any).ursaConsole.editor.view.dispatch({ selection: { anchor: 5 } }));
    await page.keyboard.press("Control+e");
    check(await page.locator(".cm-editor").isHidden(), "Ctrl+E collapses it");
    await page.keyboard.press("Control+e");
    await page.waitForTimeout(300);
    const focused = await page.evaluate(() => !!document.activeElement?.closest(".cm-editor"));
    check((await page.locator(".cm-editor").isVisible()) && focused && (await cursor()) === 5, "and opens it, with the cursor where it was");
    await page.keyboard.press("Control+\\");
    check(await page.locator("#query").isHidden(), "Ctrl+\\ clears the view");
    await page.keyboard.press("Control+\\");
    check(await page.locator("#query").isVisible(), "and brings it back");
    // Wider, by its edge.
    const edge = (await box("#width"))!;
    await page.mouse.move(edge.x + 6, edge.y + 20);
    await page.mouse.down();
    await page.mouse.move(edge.x + 126, edge.y + 20, { steps: 4 });
    await page.mouse.up();
    check(Math.abs((await box("#query"))!.width - query.width - 120) <= 2, "its edge drags it wider", (await box("#query"))!.width);
    await page.locator("#width").focus();
    for (let i = 0; i < 5; i++) await page.keyboard.press("ArrowLeft");
    check((await box("#query"))!.width === query.width, "or the arrow keys do");
    // Everything open, then cleared.
    await page.locator("#open-data").click();
    await page.locator("#open-history").click();
    const [data, history] = [(await box("#data"))!, (await box("#history"))!];
    check(data.y > query.y + query.height && history.y >= data.y + data.height && history.y + history.height < 900, "Data and History open under it, together", [data.y, history.y, history.height]);
    await settled(page);
    await still("everything open");
    const hub = await page.evaluate(() => (window as any).ursaConsole.pane.view().nodePlace(33));
    await page.mouse.click(hub.x, hub.y);
    await page.locator("#picked").waitFor();
    await still("a node picked");
    await page.waitForTimeout(900);
    if (shots) await page.screenshot({ path: join(shots, "layout-everything.png") });
    await page.locator("#clear").click();
    await page.waitForTimeout(900);
    const shows = await page.evaluate(() => ["#query", "#data", "#history", "#picked", "#key", ".core-title", "#demo-button", ".core-views", "#clear"].filter((q) => (document.querySelector(q) as HTMLElement).offsetHeight > 0));
    check(shows.join() === "#clear", "Clear leaves the graph and its own button", shows);
    await still("cleared");
    if (shots) await page.screenshot({ path: join(shots, "layout-cleared.png") });
    const at = await page.evaluate(() => (window as any).ursaConsole.pane.view().nodePlace(0));
    await page.mouse.click(at.x, at.y);
    await page.locator("#picked").waitFor({ timeout: 5_000 });
    check((await page.locator("#query").isHidden()) && (await state(page)).picked?.key === "0", "a node picked then still shows what it is");
    await page.locator("#clear").click();
    check((await page.locator("#query").isVisible()) && (await page.locator("#data").isVisible()) && (await page.locator("#history").isVisible()), "and pressed again, everything is back");
    // Kept.
    await page.locator("#open-data").click();
    await page.reload();
    await settled(page);
    check((await page.locator("#data").isHidden()) && (await page.locator("#history").isVisible()), "what is open is kept across a reload");
    // A table is beside the panels, not under them.
    await page.locator("#show-table").click();
    const table = (await box("#table"))!;
    check(table.x >= query.x + query.width, "a table is beside the panels", table);
    // The panels change while the drawing is behind the table: it is as large as it was, and beside them, when it is back.
    await page.locator("#show-graph").click();
    await page.waitForTimeout(900);
    const was = await drawn();
    await page.locator("#show-table").click();
    await page.locator("#table [role=gridcell]").first().click();
    await page.locator("#picked .core-close").click();
    await page.locator("#query-size").click();
    await page.locator("#open-history").click();
    await page.waitForTimeout(500);
    await page.locator("#query-size").click();
    await page.locator("#show-graph").click();
    await page.waitForTimeout(900);
    const again = await drawn();
    check(Math.abs(again.right - again.left - (was.right - was.left)) < 40 && Math.abs(again.left - was.left) < 40, "the drawing is as it was after the table", [was, again]);
  });

  // ---------------------------------------------------------------- the history
  await visit("history", "?dataset=karate", async (page) => {
    await settled(page);
    await page.locator("#open-history").click();
    const rows = page.locator("#history button");
    check((await rows.count()) === 1 && /78 rows · on screen/.test(await rows.first().innerText()), "it has what ran, and not what loaded the data", await rows.allInnerTexts());
    await ask(page, "SELECT club, count(*) AS n\nFROM members\nGROUP BY club");
    await page.waitForFunction(() => (window as any).ursaConsole.state().rows === 2);
    await ask(page, "SELECT nothing FROM members");
    await page.waitForFunction(() => document.querySelectorAll("#history button").length === 3 && /did not run/.test(document.querySelector("#history button")!.textContent!));
    check(true, "the newest is first, and one that failed says so");
    const runs = await page.evaluate(() => (window as any).ursaConsole.runs);
    await rows.nth(1).click();
    await page.waitForTimeout(500);
    const now = await page.evaluate(() => [(window as any).ursaConsole.editor.text, (window as any).ursaConsole.runs]);
    check(now[0].startsWith("SELECT club, count(*)") && now[0].includes("GROUP BY club") && now[1] === runs, "one pressed goes back whole, and does not run", now);
    check(/^Ran at .* · 2 rows$/.test((await said(page))!) && (await rows.nth(1).getAttribute("aria-current")) === "true", "it says when it ran", (await said(page))!);
    await page.locator("#run").click();
    await page.waitForFunction((n) => (window as any).ursaConsole.runs > n, runs);
    await page.waitForFunction(() => /2 rows · on screen/.test(document.querySelector("#history button")!.textContent!));
    check((await rows.count()) === 4, "Run runs it again");
    await page.locator("#run").click();
    await page.waitForFunction((n) => (window as any).ursaConsole.runs > n, runs + 1);
    await page.waitForTimeout(300);
    check((await rows.count()) === 4, "the same again at once is one entry");
  });

  // ---------------------------------------------------------------- a wrong query
  await visit("wrong", "?dataset=karate", async (page) => {
    await settled(page);
    await ask(page, "SELECT nothing FROM members");
    await page.waitForFunction(() => (window as any).ursaConsole.editor.errors.length > 0);
    const now = await state(page);
    check((await said(page)) === "That did not run", "a wrong query says so", (await said(page))!);
    check(now.rows === 78 && now.view === "graph", "and the last result stays");
    await ask(page, "SELECT 1 AS one");
    await page.waitForFunction(() => (window as any).ursaConsole.state().rows === 1);
    check((await state(page)).view === "table" && (await page.locator("#show-graph").isDisabled()), "a result that is no graph is a table");
    // A query of one's own stays when something in the list is pressed.
    await page.locator("#open-data").click();
    await page.locator("#data button").last().click();
    await page.waitForFunction(() => (window as any).ursaConsole.state().rows === 34);
    const text = await page.evaluate(() => (window as any).ursaConsole.editor.text);
    check(text.startsWith("SELECT 1 AS one") && /LIMIT 100/.test(text), "a query of one's own is kept when a table is pressed", text);
  });

  // ---------------------------------------------------------------- a phone, and light
  await visit(
    "phone",
    "?dataset=karate",
    async (page) => {
      await settled(page);
      const wide = await page.evaluate(() => [document.documentElement.scrollWidth, innerWidth]);
      check(wide[0] <= wide[1], "phone: nothing is wider than the screen", wide);
      await page.locator("#demo-button").tap();
      const menu = (await page.locator("#demo-menu").boundingBox())!;
      check(menu.x >= 0 && menu.x + menu.width <= 390, "phone: the menu fits", menu);
      if (shots) await page.screenshot({ path: join(shots, "phone-menu.png") });
      await page.keyboard.press("Escape");
      check((await page.locator("#query").boundingBox())!.height <= 60, "phone: the query is one line");
      check(await page.locator(".cm-editor").isHidden(), "phone: and only that");
      await page.locator("#open-history").tap();
      await page.locator("#open-data").tap();
      check(await page.locator("#history").isHidden(), "phone: one panel at a time");
      await page.locator("#data button").nth(1).tap();
      await page.waitForFunction(() => (window as any).ursaConsole.runs > 1);
      await settled(page);
      check(await page.locator("#data").isHidden(), "phone: a table pressed puts the list away");
      await page.locator("#show-graph").tap();
      await settled(page);
      await page.evaluate(() => (window as any).ursaConsole.pane.view().selectFound([0]));
      const sheet = (await page.locator("#picked").boundingBox())!;
      check(sheet.y > 400 && sheet.x >= 0 && sheet.x + sheet.width <= 390, "phone: the selection is at the foot", sheet);
      if (shots) await page.screenshot({ path: join(shots, "phone-whole.png"), fullPage: true });
    },
    { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true },
  );
  await visit(
    "light",
    "?dataset=karate",
    async (page) => {
      await settled(page);
      const ground = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
      const name = (await page.locator(".core-title").innerText()).replace(/\s+/g, " ").replace(" (opens in a new tab)", "");
      check(name.trim() === "Ursa Console", "it is named as the docs and the shell are", name);
      check(/rgba?\(2[2-5]\d, 2[2-5]\d, 2[2-5]\d/.test(ground), "light: the page is light", ground);
    },
    { colorScheme: "light" },
  );

  // ---------------------------------------------------------------- the server's own
  if (hosted)
    await visit("first", "", async (page) => {
      await settled(page);
      check((await page.locator("#demo-button span").textContent()) === DATASETS[0].title, "the hosted page opens the first dataset");
    });
  else {
    const before = readFileSync(club);
    await visit("yours", "", async (page) => {
      check((await page.locator("#demo-button span").textContent()) === "Your data", "with no example, the page is your data");
      check((await page.locator("#data b").allTextContents()).join() === "members", "and lists what the database has");
      check((await page.locator("#empty").innerText()).trim() === "No result yet", "with nothing run");
      if (shots) await page.screenshot({ path: join(shots, "yours-empty.png") });
      await ask(page, "SELECT * FROM 'karate_edges.csv'");
      await settled(page);
      const now = await state(page);
      check(now.view === "graph" && now.legend.nodes === 34, "a file in the folder is drawn", now.legend);
      // An example, in another tab: its own session.
      const other = await page.context().newPage();
      await other.goto(new URL("?dataset=karate", base).href);
      await settled(other);
      check((await state(other)).legend.nodes === 34, "an example opens while the database is in use");
      const clubs = await page.evaluate(async () => {
        const { tableFromIPC } = await import("/console/vendor/arrow.mjs" as any);
        const r = await (window as any).ursaConsole.run("SELECT DISTINCT club FROM members");
        return tableFromIPC(r.arrow).toArray().map((x: any) => x.club);
      });
      check(clubs.join() === "mine", "and your table of the same name is still yours", clubs);
      await other.close();
      check(readFileSync(club).equals(before), "the database file is as it was");
      // Stop.
      await ask(page, FOREVER);
      await page.waitForFunction(() => document.querySelector("#run-word")!.textContent === "Stop" && /Running/.test(document.querySelector("#said")!.textContent!));
      await page.locator("#run").click();
      await page.waitForFunction(() => document.querySelector("#said")!.textContent === "Stopped", null, { timeout: 15_000 });
      check((await page.locator("#run-word").textContent()) === "Run", "Stop stops a query");
      // The query typed is there after a reload.
      await page.evaluate(() => (window as any).ursaConsole.editor.setText("SELECT 'kept'"));
      await page.waitForTimeout(700);
      await page.reload();
      await page.waitForFunction(() => document.documentElement.dataset.console === "ready");
      const text = await page.evaluate(() => (window as any).ursaConsole.editor.text);
      check(text.trim() === "SELECT 'kept'", "the query is kept across a reload", text);
    });
    // The connection goes, and comes back: an example's session is a new one, with its data loaded again.
    await visit("reconnect", "?dataset=karate", async (page) => {
      await settled(page);
      await page.evaluate(() => (window as any).ursaConsole.session.client.close());
      await page.evaluate(() => (window as any).ursaConsole.session.lost((window as any).ursaConsole.session.client, "the connection closed"));
      await page.waitForFunction(() => (window as any).ursaConsole.session.state !== "connected");
      await page.waitForFunction(() => (window as any).ursaConsole.session.state === "connected", null, { timeout: 20_000 });
      await page.waitForTimeout(500);
      await ask(page, "SELECT id FROM members LIMIT 5");
      await page.waitForFunction(() => (window as any).ursaConsole.state().rows === 5, null, { timeout: 15_000 });
      check(true, "after a lost connection, the example runs again");
      // (Asking the server why it went, session.js's explain(), is answered 404.)
    }, {}, /status of 404/);
  }
} finally {
  await browser.close();
  server?.kill();
  rmSync(root, { recursive: true, force: true });
}
console.log(failed ? `\n${failed} failed` : "\nall passed");
process.exit(failed ? 1 : 0);
