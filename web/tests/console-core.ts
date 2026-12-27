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
      const names = await page.locator(".core-here b").allTextContents();
      const catalog: string[] = await page.evaluate(async () => {
        const c = await (window as any).ursaConsole.session.run("catalog");
        return [...c.graphs.map((g: any) => g.name), ...c.databases.flatMap((d: any) => d.schemas.filter((s: any) => s.name !== "explorer").flatMap((s: any) => s.tables.map((t: any) => t.name)))];
      });
      check(names.length === catalog.length && names.every((n, i) => n.endsWith(catalog[i])), `${d.id}: lists what the catalog has`, names.join(", "));
      const inside = (await page.locator("main, aside").allInnerTexts()).join("\n");
      check(!inside.includes(d.note) && !inside.includes(d.title), `${d.id}: the Console says nothing of its own about the data`);
      for (const [i, name] of names.entries()) {
        const entry = page.locator(".core-here button").nth(i);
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
    const ringed = await page.evaluate(() => (window as any).ursaConsole.pane.view().selected().nodes.map((n: any) => n.key));
    check(ringed.length === 1 && ringed[0] === next.key, "and is ringed in the graph", ringed);
    await page.locator("#graph canvas").focus();
    await page.keyboard.press("Escape");
    check((await state(page)).picked === null && (await page.locator(".core-selected").count()) === 0 && (await page.locator(".core-here").first().isVisible()), "Escape clears it, and the list stays");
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
    await page.locator(".core-here button").last().click();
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
      await page.locator(".core-here button").nth(1).tap();
      await page.waitForTimeout(600);
      await settled(page);
      const result = (await page.locator("#result").boundingBox())!;
      check(result.y >= -1 && result.y < 200, "phone: a table pressed brings its result into view", result);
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
      check((await page.locator(".core-here b").allTextContents()).join() === "members", "and lists what the database has");
      check((await page.locator("#empty").innerText()).includes("No result yet"), "with nothing run");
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
