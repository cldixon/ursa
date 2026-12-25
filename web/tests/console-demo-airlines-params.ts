// End-to-end test of query parameters (web/console/params.js) and of the two
// demos on them (URSA-166; usecases/airlines/console-demo/README.md, "A year in
// a slider" and "Passengers or freight"), over `ursa serve`, in headless
// Chromium.
//
//   bun tests/console-demo-airlines-params.ts [port] [ursa binary] [screenshot dir]
//   bun run test:console-demo-airlines-params -- 9162
//
// It builds the demo's database from the in-repo sample (python3), or takes the
// one DEMO_DB names. What each month and measure should show is read from that
// database with the CLI. Build the pages first (`bun run build`). It checks:
//
// - the README's query, in the log's composer, draws the map with a slider and
//   a toggle in the canvas's head: real inputs, named, saying their values;
// - six presses of the right arrow, and a drag of the slider, are each one
//   entry in the Record, drawn in the same graph tab, and the slider keeps the
//   keyboard;
// - from January to July the Florida airports' dots shrink and the Alaskan ones'
//   grow, as the data says, and no node, nor the camera, moves;
// - with freight, Memphis and Louisville are the two largest;
// - the selection stays; Copy as SQL ends in the map as it is, in plain SQL;
// - choosing an earlier entry turns the controls back to it;
// - after a reload the controls are there, and work;
// - a plain query with a parameter, from the workspace's editor, keeps its rows,
//   its drawing's nodes and its graph tab together from value to value;
// - a wrong declaration says what is wrong; no page errors.
//
// With a screenshot dir, at twice the pixels: params-*.png.
import { chromium } from "playwright";
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { cargoTargetDir, REPO, WEB } from "../scripts/common";

const port = Number(Bun.argv[2] ?? 9162);
const bin = resolve(Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa"));
const shots = Bun.argv[4];
const failures: string[] = [];
const check = (ok: boolean, label: string, detail = "") => {
  detail = detail.replace(/\s+/g, " ");
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(`${label}${detail ? `: ${detail}` : ""}`);
};

// ---------------------------------------------------------------- the database

const DEMO = join(REPO, "usecases", "airlines", "console-demo");
const given = process.env.DEMO_DB ? resolve(process.env.DEMO_DB) : undefined;
const root = given ? dirname(given) : realpathSync(mkdtempSync(join(tmpdir(), "ursa-demo-params-")));
process.on("exit", () => {
  if (!given) rmSync(root, { recursive: true, force: true });
});
if (!given) {
  const made = Bun.spawnSync(["python3", join(DEMO, "prepare.py"), "--out", root, "--ursa", bin]);
  console.log(made.stdout.toString().trim());
  if (made.exitCode !== 0) throw new Error(`prepare.py failed:\n${made.stderr.toString()}`);
}
const database = join(root, given ? basename(given) : "airlines.ursa");
const read = (sql: string) => {
  const r = Bun.spawnSync([bin, "--readonly", database, "--no-init", "--format", "csv", `--command=${sql}`]);
  if (r.exitCode !== 0) throw new Error(r.stderr.toString());
  return r.stdout.toString().trim().split("\n").slice(1).map((line) => line.split(","));
};
/** What went through each airport, summed from the routes: `${month} ${code}` → [passengers, freight]. */
const through = new Map<string, number[]>();
for (const [month, src, dst, p, f] of read("SELECT month, src, dst, passengers, freight FROM routes_monthly"))
  for (const code of [src, dst]) {
    const at = through.get(`${month} ${code}`) ?? [0, 0];
    through.set(`${month} ${code}`, [at[0] + Number(p), at[1] + Number(f)]);
  }
const months = [...new Set([...through.keys()].map((k) => k.split(" ")[0]))].sort();
check(months.length === 15 && months[0] === "2025-07" && months[14] === "2026-09", "the database has fifteen months", `${months[0]} to ${months.at(-1)}`);

const server = Bun.spawn([bin, "serve", database, "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
process.on("exit", () => server.kill());
let printed = "";
let link = "";
{
  const reader = server.stdout.getReader();
  while (!link || !/once the link has opened\.\n/.test(printed)) {
    const { value, done } = await reader.read();
    if (done) throw new Error(`ursa serve stopped:\n${printed}`);
    printed += new TextDecoder().decode(value);
    link = printed.match(/http:\/\/127\.0\.0\.1:\d+\/\S*\?token=[A-Za-z0-9_-]+/)?.[0] ?? "";
  }
  reader.releaseLock();
}

// ---------------------------------------------------------------- the page

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: shots ? 2 : 1 });
const errors: string[] = [];
const page = await context.newPage();
page.setDefaultTimeout(20_000);
page.on("pageerror", (e) => errors.push(`page error: ${e.message}`));
page.on("console", (m) => {
  if (m.type() === "error" && !/WebSocket|Failed to load resource/.test(m.text())) errors.push(`console error: ${m.text()}`);
});
await page.addInitScript(() => localStorage.setItem("ursa-theme", "dark"));
const connected = () => page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected" && (window as any).ursaConsole?.paired.me, null, { timeout: 30_000 });
const ev = <T, A = undefined>(fn: (arg: A) => T | Promise<T>, arg?: A): Promise<T> => page.evaluate(fn as any, arg);
const until = <A>(fn: (arg: A) => unknown, arg?: A, timeout = 20_000) =>
  page.waitForFunction(fn as any, arg, { timeout, polling: 50 }).then(
    () => true,
    () => false,
  );
type Drawn = { tab: string; ids: string[]; x: number[]; y: number[]; camera: number[]; size: number[]; selection: string[] };
/** The drawing shown: its nodes, where they are, and each one's value for its size. */
const drawn = (): Promise<Drawn> =>
  ev(async () => {
    const load = (path: string) => import(path);
    const [{ readResult }, { drawingOf }] = await Promise.all([load("/ugr.js"), load("/graph-data.js")]);
    const { results } = (window as any).ursaConsole;
    const s = results.pane().snapshotState({ result: true });
    const g = drawingOf(readResult(s.result));
    const ids = Array.from({ length: g.n }, (_, i) => String(g.ids.get(i)));
    return { tab: results.drawn().graphTab, ids, x: [...s.positions.slice(0, g.n)], y: [...s.positions.slice(g.n)], camera: [...s.camera], size: [...(g.size ?? [])], selection: [...s.selection].map((i: number) => ids[i]) };
  });
/** A dot's radius, as graph.js asks for it and ursa-viz draws it: 3 to 14 pixels, its area by value. */
function radius(d: Drawn, code: string) {
  const [lo, hi] = [Math.min(...d.size), Math.max(...d.size)];
  return 3 + 11 * Math.sqrt((d.size[d.ids.indexOf(code)] - lo) / (hi - lo));
}
const entries = (): Promise<any[]> => ev(() => (window as any).ursaConsole.record.entries());
const settled = async () => {
  // (Longer than the controls wait before they ask.)
  await page.waitForTimeout(350);
  await until(() => {
    const i = (window as any).ursaConsole.results.pane()?.view()?.info();
    return document.querySelector<HTMLElement>(".params")?.dataset.state === "drawn" && i?.frames > 0 && i.layoutDone && !document.querySelector(".params-still");
  });
};
const slider = page.locator('input[data-param="month"]');
const shown = () => ev(() => ({ month: document.querySelector(".params-value")?.textContent, measure: document.querySelector(".params-toggle input:checked + span")?.textContent, title: (window as any).ursaConsole.log.state().title }));
/** How far the nodes in both drawings are from where they were, at most, and how many there are. */
function moved(a: Drawn, b: Drawn) {
  const at = new Map(a.ids.map((id, i) => [id, i]));
  let most = 0;
  let both = 0;
  b.ids.forEach((id, j) => {
    const i = at.get(id);
    if (i === undefined) return;
    both++;
    most = Math.max(most, Math.hypot(a.x[i] - b.x[j], a.y[i] - b.y[j]));
  });
  return { most, both };
}
const still = (a: Drawn, b: Drawn) => a.camera.slice(0, 3).every((v, i) => Math.abs(v - b.camera[i]) < 1e-3 * Math.max(1, Math.abs(v)));
const shot = async (name: string) => {
  if (!shots) return;
  mkdirSync(shots, { recursive: true });
  await page.mouse.move(1010, 68);
  await page.waitForTimeout(600);
  await page.screenshot({ path: join(shots, `params-${name}.png`) });
};

// ---------------------------------------------------------------- the month slider

const readme = await Bun.file(join(DEMO, "README.md")).text();
const QUERY = readme.match(/<!-- the months -->\s*```sql\n([\s\S]*?)```/)![1].trim();
await page.goto(`${link}&layout=log`);
await connected();
const composer = page.locator("#history .hx-input");
await composer.fill(QUERY);
await composer.press("Control+Enter");
await page.locator("#canvas-head .params").waitFor();
await settled();
const january = await drawn();
let log = await entries();
check(log.map((e) => e.op).join() === "query,graph.open" && !log.some((e) => e.error), "the README's query draws the map", `${january.ids.length} airports; ${log.map((e) => `${e.op} ${e.ms?.toFixed(0)} ms`)}`);
const said = await ev(() => {
  const range = document.querySelector<HTMLInputElement>('input[type="range"][data-param="month"]')!;
  const radios = [...document.querySelectorAll<HTMLInputElement>('input[type="radio"][data-param="measure"]')];
  return { label: range.labels?.[0]?.textContent, value: range.getAttribute("aria-valuetext"), radios: radios.map((r) => r.labels?.[0]?.textContent), group: radios[0].closest('[role="radiogroup"]')?.getAttribute("aria-label") };
});
check(!!said.label?.includes("month") && said.value === "2026-01" && said.radios.join() === "passengers,freight" && said.group === "measure", "its controls are a slider and radio buttons, with their names and values", JSON.stringify(said));
const truth = (d: Drawn, month: string, measure: number) => d.ids.every((id, i) => Math.abs(d.size[i] - (through.get(`${month} ${id}`)?.[measure] ?? 0)) <= 1e-6 * d.size[i]);
check(truth(january, "2026-01", 0), "each dot's value is January's passengers through the airport");
await shot("january");

// An airport selected first: it stays so.
await page.locator("#rail-search").click();
await page.keyboard.insertText("RSW");
await page.keyboard.press("Enter");
const picked = await until(() => (window as any).ursaConsole.results.pane().view().info().selection.map((n: any) => n.id).join() === "RSW", undefined, 10_000);
check(picked, "Fort Myers is selected");
await page.locator("#results-graph-stage canvas").press("0");
await page.waitForTimeout(600);
const before = await drawn();

let count = (await entries()).filter((e) => e.op === "graph.open").length;
/** The drawings since the last time this was asked. */
const drawings = async () => {
  const all = (await entries()).filter((e) => e.op === "graph.open");
  const since = all.slice(count);
  count = all.length;
  return since;
};
await slider.focus();
for (let i = 0; i < 6; i++) await page.keyboard.press("ArrowRight");
await settled();
const july = await drawn();
let since = await drawings();
check(since.length === 1 && since[0].summary.includes("month = '2026-07'") && !since[0].error, "six presses of the right arrow are one entry in the Record", since.map((e) => e.summary.slice(0, 90)).join(" | "));
check((await shown()).month === "2026-07" && (await slider.evaluate((e) => e === document.activeElement)), "the slider says July, and keeps the keyboard");
check(july.tab === january.tab, "it is drawn in the same graph tab", `${january.tab} ${july.tab}`);
const move = moved(before, july);
check(move.most < 1e-3 && move.both > 0.9 * july.ids.length && still(before, july), "no airport moved, nor the camera", `${move.both} of ${july.ids.length} were there, at most ${move.most} off`);
check(truth(july, "2026-07", 0), "each dot's value is July's");
for (const [code, way] of [["RSW", -1], ["SRQ", -1], ["ANC", 1], ["JNU", 1], ["KTN", 1]] as const) {
  const [a, b] = [radius(before, code), radius(july, code)];
  check(Math.sign(b - a) === way && Math.abs(b - a) > 0.2, `${code} ${way > 0 ? "grows" : "shrinks"} from January to July`, `${a.toFixed(1)} to ${b.toFixed(1)} px`);
}
check(july.selection.join() === "RSW", "Fort Myers is still selected", july.selection.join());
await page.locator("#results-graph-stage canvas").press("Escape");
await shot("july");

// Dragged over many months, it asks once, where it stops.
{
  const box = (await slider.boundingBox())!;
  const at = (i: number) => box.x + 7 + ((box.width - 14) * i) / 14;
  await page.mouse.move(at(12), box.y + box.height / 2);
  await page.mouse.down();
  const seen = new Set<string>();
  for (let i = 12; i >= 2; i--) {
    await page.mouse.move(at(i), box.y + box.height / 2);
    seen.add((await shown()).month!);
  }
  await page.mouse.up();
  await settled();
  since = await drawings();
  check(since.length === 1 && since[0].summary.includes("'2025-09'") && seen.size > 8, "a drag over ten months is one entry, and the label follows it", `${seen.size} months said; ${since.length} entries`);
}

// ---------------------------------------------------------------- passengers or freight

await slider.focus();
for (let i = 0; i < 4; i++) await page.keyboard.press("ArrowRight");
await settled();
await drawings();
const people = await drawn();
await page.locator(".params-toggle label", { hasText: "freight" }).click();
await settled();
const freight = await drawn();
since = await drawings();
const top = (d: Drawn, n: number) => d.ids.map((id, i) => [id, d.size[i]] as const).sort((a, b) => b[1] - a[1]).slice(0, n).map(([id]) => id);
const rank = (d: Drawn, id: string) => d.size.filter((v) => v > d.size[d.ids.indexOf(id)]).length + 1;
check(since.length === 1 && truth(freight, "2026-01", 1), "freight is one entry, and each dot is January's freight", since.map((e) => e.summary.slice(0, 60)).join(" | "));
check(top(freight, 2).sort().join() === "MEM,SDF", "Memphis and Louisville are the two largest", top(freight, 4).join(" "));
check(rank(people, "MEM") > 30 && rank(people, "SDF") > 30, "and were small", `by passengers ${rank(people, "MEM")}th and ${rank(people, "SDF")}th`);
check(moved(people, freight).most < 1e-3 && still(people, freight), "the map held still", JSON.stringify(moved(people, freight)));
{
  // What a click picks, too: the dot itself is larger. (To its left: Nashville is at its right.)
  const reach = (code: string) =>
    ev((code) => {
      const view = (window as any).ursaConsole.results.pane().view();
      const { index, x, y } = view.nodePlace(code);
      const ratio = devicePixelRatio;
      let r = 0;
      while (r < 40 && view.nodeAt((x - r) * ratio, y * ratio) === index) r += 0.5;
      return r;
    }, code);
  const large = await reach("MEM");
  await shot("freight");
  await page.locator('input[data-param="measure"]:checked').press("ArrowLeft");
  await settled();
  check((await shown()).measure === "passengers", "the arrow keys move the toggle");
  const small = await reach("MEM");
  check(large > small + 5, "Memphis's dot on the canvas is that much larger", `${small} to ${large} px`);
  await shot("passengers");
  await drawings();
}

// ---------------------------------------------------------------- the Record

const script = await ev(() => (window as any).ursaConsole.record.script().script as string);
const last = script.trim().split("\n").at(-1)!;
check(/^\.graph SELECT src, dst, passengers FROM .*month = '2026-01'.*POSITIONS/.test(last) && !script.includes("$"), "Copy as SQL ends in the map as it is, in plain SQL", last.slice(0, 90));
const inJuly = (await entries()).find((e) => e.op === "graph.open" && e.summary.includes("'2026-07'"));
await page.locator(`#history [data-id="${inJuly.id}"] > .hx-row`).click();
await until(() => document.querySelector(".params-value")?.textContent === "2026-07");
await settled();
const back = await shown();
check(back.month === "2026-07" && truth(await drawn(), "2026-07", 0) && back.title === "US air traffic", "choosing July's entry turns the map back to July", JSON.stringify(back));

await page.reload();
await connected();
const again = await until(() => document.querySelector(".params-value")?.textContent === "2026-07" && (window as any).ursaConsole.results.pane()?.isOpen());
if (again) await settled();
await drawings();
await slider.focus();
await page.keyboard.press("Home");
await settled();
since = await drawings();
check(again && since.length === 1 && truth(await drawn(), "2025-07", 0) && (await drawn()).tab === january.tab, "after a reload the controls are there, and work", JSON.stringify(await shown()));

// ---------------------------------------------------------------- a plain query, in the workspace

await page.locator("#rail-graph").click();
check(await page.locator(".rs-panel:not([hidden]) .rs-tools .params").isVisible(), "in the workspace the controls are the tab's");
await page.locator(".cm-content").click();
await page.keyboard.press("Control+a");
await page.keyboard.insertText(`SELECT 1 AS one;

-- @param month slider = '2026-03' FROM (SELECT DISTINCT month FROM routes_monthly ORDER BY month)
SELECT src, dst, passengers FROM routes_monthly
WHERE month = $month AND passengers > 60000;`);
await page.keyboard.press("Control+Enter");
await until(() => (window as any).ursaConsole.results.selected()?.params?.element.checkVisibility());
const tab = () => ev(() => {
  const { results } = (window as any).ursaConsole;
  const t = results.selected();
  return { id: t.id, rows: t.rows, graph: t.graphTab, view: t.view, tabs: results.tabs().length };
});
await page.locator(".rs-panel:not([hidden]) .rs-view-tab", { hasText: "Graph" }).click();
await until(() => (window as any).ursaConsole.results.drawn()?.id === (window as any).ursaConsole.results.selected()?.id);
await settled();
const march = { ...(await tab()), drawn: await drawn() };
await drawings();
await page.locator('.rs-panel:not([hidden]) input[data-param="month"]').focus();
await page.keyboard.press("ArrowLeft");
await page.keyboard.press("ArrowLeft");
await until((id) => (window as any).ursaConsole.results.selected()?.id !== id, march.id);
await settled();
const jan = { ...(await tab()), drawn: await drawn() };
const rows = (month: string) => Number(read(`SELECT count(*) FROM routes_monthly WHERE month = '${month}' AND passengers > 60000`)[0][0]);
check(march.rows === rows("2026-03") && jan.rows === rows("2026-01") && jan.tabs === march.tabs, "a plain query runs again in its tab's place", `${march.id} ${march.rows} rows, ${jan.id} ${jan.rows} rows`);
const held = moved(march.drawn, jan.drawn);
check(jan.view === "graph" && jan.graph === march.graph && held.both > 5 && held.most < 1e-3 && still(march.drawn, jan.drawn), "in the same graph tab, with its nodes where they were, with no POSITIONS", `${held.both} of ${jan.drawn.ids.length} held, ${march.graph} ${jan.graph}`);
check(await ev(() => document.activeElement?.matches('input[data-param="month"]') ?? false), "and the slider keeps the keyboard");
await shot("workspace");

// ---------------------------------------------------------------- what is wrong

const refusal = await ev(async () => (await (window as any).ursaConsole.results.runParams("-- @param a dial 1|2\nSELECT $a")).error?.message);
check(/'dial' is not a control/.test(refusal ?? ""), "a wrong declaration says what is wrong", refusal);
check(errors.length === 0, "no page errors", errors.join("; "));

await browser.close();
server.kill();
console.log(failures.length ? `\n${failures.length} failed:\n${failures.join("\n")}` : "\nall passed");
process.exit(failures.length ? 1 : 0);
