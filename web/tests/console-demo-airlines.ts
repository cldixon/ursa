// End-to-end test of the Console demo "What if this airport closed?"
// (URSA-166; usecases/airlines/console-demo/README.md) over `ursa serve`, in
// headless Chromium: a person at the console's own controls, and the scripted
// agent (scripts/agent.ts running scripts/agent-airlines.json) in one session.
// The story is driven twice, each on a server of its own: in the log layout
// (`?layout=log`, dark: the README's), and in the workspace. DEMO_LAYOUT=log
// (or workspace) drives one.
//
//   bun tests/console-demo-airlines.ts [port] [ursa binary] [screenshot dir]
//   bun run test:console-demo-airlines -- 9161
//
// It builds the demo's database from the in-repo sample with
// console-demo/prepare.py (python3), in a directory of its own, or takes the
// one DEMO_DB names (a prepared airlines.ursa: the full year's, say; the
// follow-up airport is then ORD, not SLC). What is expected is computed from
// the database itself, with SQL that shares nothing with the agent's: a
// recursive walk of the routes in place of connected_components. On the sample
// it is also checked against the airlines study (18 towns for Denver). Build
// the pages first (`bun run build`). It checks:
//
// - the README's query draws the backbone (in the log, at once: the canvas
//   opens on the graph; in the workspace, at least 400 px tall with the layout
//   as it comes), and Denver is selected on it, by a click where it can be
//   clicked, else with the graph's search;
// - a note that begins with an SQL word is posted, not run, and one with no
//   airport gets an answer that says how to ask;
// - "what if this closed?", with the selection attached, gets: a tab of the
//   agent's, unread, the person's tab unchanged; a finding whose claim has the
//   right towns and passengers, with its evidence; a proposal on their tab;
// - the finding opens the agent's tab, with the towns as its selection;
// - Preview draws the towns as ghosts and changes nothing; Apply adds them,
//   its step stands where the card was, and the tab's count follows;
// - a note posted right after a click carries that selection, and names the
//   node and the map;
// - Preview draws the towns as ghosts, brings them into view and changes
//   nothing, and Exit preview puts the camera back; Apply adds them where the
//   ghosts were, marked as the agent's and named until a click elsewhere;
// - a second airport is added to the first: the finding is of both closed, and
//   its proposal is applied too;
// - after a reload the person's map is still there, and theirs;
// - the agent's script ran with no failed step, and the page with no error.
//
// With a screenshot dir it saves each beat, LAYOUT-beat-NN-*.png, at 1440x900 (twice
// the pixels), and prints how long each took. AGENT_STEP_MS paces the agent
// (0 here; the demo's is 800).
import { chromium } from "playwright";
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { cargoTargetDir, REPO, WEB } from "../scripts/common";
import { joinSession, readScript, run } from "../scripts/agent";

const port = Number(Bun.argv[2] ?? 9161);
const bin = resolve(Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa"));
const shots = Bun.argv[4];
const stepMs = Number(process.env.AGENT_STEP_MS ?? 0);
type Layout = "log" | "workspace";
const LAYOUTS: Layout[] = process.env.DEMO_LAYOUT ? [process.env.DEMO_LAYOUT as Layout] : ["log", "workspace"];
const failures: string[] = [];
let driven = "";
const check = (ok: boolean, label: string, detail = "") => {
  label = driven + label;
  detail = detail.replace(/\s+/g, " ");
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(`${label}${detail ? `: ${detail}` : ""}`);
};

// ---------------------------------------------------------------- the database

const DEMO = join(REPO, "usecases", "airlines", "console-demo");
const given = process.env.DEMO_DB ? resolve(process.env.DEMO_DB) : undefined;
const root = given ? dirname(given) : realpathSync(mkdtempSync(join(tmpdir(), "ursa-demo-airlines-")));
process.on("exit", () => {
  if (!given) rmSync(root, { recursive: true, force: true });
});
if (!given) {
  const made = Bun.spawnSync(["python3", join(DEMO, "prepare.py"), "--out", root, "--ursa", bin]);
  console.log(made.stdout.toString().trim());
  if (made.exitCode !== 0) throw new Error(`prepare.py failed:\n${made.stderr.toString()}`);
}
const database = join(root, given ? basename(given) : "airlines.ursa");

// What to expect, read with the CLI, so that the Record shows only the demo.
const FIRST = "DEN";
const SECOND = given ? "ORD" : "SLC";
const read = (sql: string) => {
  const r = Bun.spawnSync([bin, "--readonly", database, "--no-init", "--format", "csv", `--command=${sql}`]);
  if (r.exitCode !== 0) throw new Error(r.stderr.toString());
  return r.stdout.toString().trim().split("\n").slice(1).map((line) => line.split(","));
};
const pairs = read("SELECT src, dst FROM routes");
const boarded = new Map(read("SELECT code, passengers FROM airports").map(([code, n]) => [code, n ? Number(n) : null]));
/** The largest set of airports still joined with `closed` closed, by a plain walk. */
function mainWithout(closed: string[]): Set<string> {
  const next = new Map<string, string[]>();
  for (const code of boarded.keys()) if (!closed.includes(code)) next.set(code, []);
  for (const [a, b] of pairs) if (next.has(a) && next.has(b)) next.get(a)!.push(b), next.get(b)!.push(a);
  const seen = new Set<string>();
  let largest = new Set<string>();
  for (const start of next.keys()) {
    if (seen.has(start)) continue;
    const piece = new Set([start]);
    for (const at of piece) for (const to of next.get(at)!) piece.add(to);
    for (const code of piece) seen.add(code);
    if (piece.size > largest.size) largest = piece;
  }
  return largest;
}
const open = mainWithout([]);
function stranded(closed: string[]) {
  const left = mainWithout(closed);
  const towns = [...open].filter((c) => !closed.includes(c) && !left.has(c)).sort();
  const counted = towns.map((c) => boarded.get(c)).filter((n) => n != null) as number[];
  return { towns, passengers: counted.length ? counted.reduce((a, b) => a + b, 0) : null };
}
const claimOf = (closed: string[]) => {
  const { towns, passengers } = stranded(closed);
  return `Closing ${closed.join(" and ")} strands ${towns.length} towns${passengers == null ? "" : ` and ${passengers.toLocaleString("en-US")} passengers a year`}`;
};
check(pairs.length > 10_000, "the database opens, with its routes", `${boarded.size} airports, ${pairs.length} routes`);
if (!given) check(stranded([FIRST]).towns.length === 18, "the walk finds the study's 18 towns for Denver", stranded([FIRST]).towns.join(" "));
console.log(`     expected: ${claimOf([FIRST])}; ${claimOf([FIRST, SECOND])}`);

/** The demo, start to finish, in `layout`, on a server of its own. */
async function story(layout: Layout) {
driven = `${layout}: `;
const log = layout === "log";
console.log(`\n--- the ${layout} layout\n`);
const server = Bun.spawn([bin, "serve", database, "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
process.once("exit", () => server.kill());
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
console.log(printed.trim());

// ---------------------------------------------------------------- the console

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: shots ? 2 : 1 });
const errors: string[] = [];
const page = await context.newPage();
page.on("pageerror", (e) => errors.push(`page error: ${e.message}`));
page.on("console", (m) => {
  if (m.type() === "error" && !/WebSocket|Failed to load resource/.test(m.text())) errors.push(`console error: ${m.text()}`);
});
await page.addInitScript((theme) => localStorage.setItem("ursa-theme", theme), log ? "dark" : "light");
const opened = new URL(link);
if (log) opened.searchParams.set("layout", "log");
await page.goto(opened.href);
await page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected" && (window as any).ursaConsole?.paired.me, null, { timeout: 30_000 });

const ev = <T, A = undefined>(fn: (arg: A) => T | Promise<T>, arg?: A): Promise<T> => page.evaluate(fn as any, arg);
const until = <A>(fn: (arg: A) => unknown, arg?: A, timeout = 20_000) =>
  page.waitForFunction(fn as any, arg, { timeout, polling: 50 }).then(
    () => true,
    () => false,
  );
const settled = () =>
  until(() => {
    const i = (window as any).ursaConsole.results.pane()?.view()?.info();
    return i && i.frames > 0 && i.layoutDone && !i.pending && !i.fitting;
  }, undefined, 60_000);
let beats = 0;
let last = performance.now();
/** A beat of the demo: how long it took, and its screenshot. */
async function beat(name: string) {
  const ms = Math.round(performance.now() - last);
  const n = String(++beats).padStart(2, "0");
  console.log(`     beat ${n} ${name}: ${ms} ms`);
  if (shots) {
    mkdirSync(shots, { recursive: true });
    if (log) await page.locator("#history .hx-scroll").evaluate((s) => (s.scrollTop = s.scrollHeight));
    await page.mouse.move(1010, 68);
    await page.waitForTimeout(800);
    await page.screenshot({ path: join(shots, `${layout}-beat-${n}-${name}.png`) });
  }
  last = performance.now();
}
const entries = (): Promise<any[]> => ev(() => (window as any).ursaConsole.record.entries());
const mine = () => ev(() => (window as any).ursaConsole.results.drawn()?.graphTab as string);
const version = (g: string) => ev((g) => (window as any).ursaConsole.paired.graph(g)?.version as number, g);
const nodes = (g: string) => ev((g) => (window as any).ursaConsole.paired.graph(g)?.nodes as number, g);
/**
 * Select an airport on the map: a click where it is drawn, or the graph's
 * search if another covers it there; how, or null if it is not the selection.
 */
async function pick(code: string, { rest = true } = {}): Promise<string | null> {
  const at = await ev((code) => (window as any).ursaConsole.results.pane().view().expandable(1000).find((n: any) => n.id === code) ?? null, code);
  if (at) {
    const box = (await page.locator("#results-graph-stage canvas").boundingBox())!;
    await page.mouse.click(box.x + at.x, box.y + at.y);
  } else {
    await page.locator(log ? "#rail-search" : "#results-graph-find").click();
    // The plain text DEN finds every airport with it in any column.
    await page.keyboard.insertText(`WHERE code = '${code}'`);
    await page.keyboard.press("Enter");
  }
  // The page tells the session a moment after the view selects (it waits for
  // a drag to end), and a note posted sooner takes the selection with it: so
  // `rest: false` waits for the view alone.
  if (!rest) return (await until((code) => (window as any).ursaConsole.results.pane().view().info().selection.map((n: any) => n.id).join() === code, code, 10_000)) ? "at once" : null;
  const ok = await until((code) => {
    const { paired, results } = (window as any).ursaConsole;
    const shown = results.pane().view().info().selection as { index: number; id: string }[];
    const told = paired.selections.get(results.drawn()?.graphTab)?.get(paired.me.id) ?? [];
    return shown.length === 1 && shown[0].id === code && told.length === 1 && told[0] === shown[0].index;
  }, code, 10_000);
  await settled();
  return ok ? (at ? "a click" : "the search") : null;
}
/** Zoom in on an airport, as the wheel does over it: its new towns are small beside it. */
async function zoomTo(code: string) {
  if (log) await page.locator("#history .hx-query .hx-row").first().click();
  else await showGraph(myTab);
  await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), myTab);
  await settled();
  const at = await ev((code) => (window as any).ursaConsole.results.pane().view().expandable(1000).find((n: any) => n.id === code) ?? null, code);
  if (!at) return;
  const box = (await page.locator("#results-graph-stage canvas").boundingBox())!;
  await page.mouse.move(box.x + at.x, box.y + at.y);
  for (let i = 0; i < 4; i++) {
    await page.mouse.wheel(0, -240);
    await page.waitForTimeout(40);
  }
  await settled();
}
const camera = (): Promise<number[]> => ev(() => Array.from((window as any).ursaConsole.results.pane().view().info().camera as number[]));
/** Wait for the camera to rest. */
async function rested() {
  let was = "";
  for (let i = 0; i < 80; i++) {
    // (A camera in flight can read the same twice on a machine too busy to draw a frame between: ask the view.)
    const flying = await ev(() => Boolean((window as any).ursaConsole.results.pane().view().info()?.fitting));
    const now = JSON.stringify(await camera());
    if (!flying && now === was) return;
    was = now;
    await page.waitForTimeout(150);
  }
}
const places = (): Promise<{ ghosts: number[] | null; nodes: { id: string; x: number; y: number }[] }> => ev(() => (window as any).ursaConsole.results.pane().view().newPlaces());
/** The canvas between the preview's banner and the legend, in CSS pixels. */
const clear = async () => {
  const box = (await page.locator("#results-graph-stage canvas").boundingBox())!;
  return [0, 52, box.width, box.height - 44];
};
/** Write `text` in the Record's composer, with the selection attached or not, and post it. */
async function postNote(text: string, attach: boolean) {
  if (attach) {
    const chip = page.locator("#history .hx-attach");
    await chip.waitFor({ state: "visible", timeout: 10_000 });
    await chip.click();
  }
  await page.locator("#history .hx-input").fill(text);
  await page.locator("#history .hx-input").press("Enter");
}
const showGraph = (g: string) => ev((g) => (window as any).ursaConsole.results.showGraph(g), g);
/** Wait for the `n`th finding that is ready, and for the proposal after it. */
const findingReady = (n: number) => until((n) => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "finding" && e.finding.state !== "drafting").length >= n, n, 60_000);
const proposals = async () => (await entries()).filter((e) => e.op === "proposal").map((e) => e.proposal);
const waitProposal = (n: number) => until((n) => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "proposal").length >= n, n, 60_000);

last = performance.now();
await beat("console");

// The README's query, typed and run; its Graph view.
const readme = await Bun.file(join(DEMO, "README.md")).text();
const MAP = readme.match(/<!-- the map -->\s*```sql\n([\s\S]*?)```/)![1].replace(/^ +/gm, "").trim();
if (log) {
  await page.locator("#history .hx-input").fill(MAP);
  await page.locator("#history .hx-input").press("Control+Enter");
} else {
  await page.locator(".cm-content").click();
  await page.keyboard.insertText(MAP);
  await page.keyboard.press("Control+Enter");
  await page.locator(".rs-view-tab", { hasText: "Graph" }).click({ timeout: 20_000 });
}
const drawn = await until(() => {
  const { results, paired } = (window as any).ursaConsole;
  return results.pane()?.view()?.info()?.notShownKnown === true && paired.graph(results.drawn()?.graphTab);
}, undefined, 60_000);
await settled();
const myTab = await mine();
const before = await nodes(myTab);
check(drawn && before > 100, "the README's query draws the network", `${before} airports in ${myTab}`);
const canvas = (await page.locator("#results-graph-stage canvas").boundingBox())!;
if (log) {
  const shown = await ev(() => (window as any).ursaConsole.log.state());
  check(shown.kind === "Query" && shown.view === "graph" && canvas.height > 700 && canvas.width > 800, "the canvas opens on it, whole", `${JSON.stringify(shown)} ${canvas.width}x${canvas.height}`);
} else check(canvas.height >= 400, "with room, in the layout as it comes", `${canvas.width}x${canvas.height}`);
await beat("network");

// The agent joins, and waits.
const agent = await joinSession(link, { name: "Claude", kind: "agent" });
const script = readScript(join(WEB, "scripts", "agent-airlines.json"));
const transcript: string[] = [];
const running = run(agent, script, { stepMs, rounds: 3, events: false, log: (l) => transcript.push(l) });
check(await until(() => (window as any).ursaConsole.presence.state().agents[0]?.name === "Claude"), "Claude is in the session");

// Prose that begins with SQL's words is a note; the button says so.
const composer = page.locator("#history .hx-input");
const button = () => page.locator("#history .hx-send").innerText().then((t) => t.replace(/\s+/g, " "));
const kinds: string[] = [];
for (const text of ["with Denver closed, who is stranded?", "SELECT 1", "show me what breaks"]) {
  await composer.fill(text);
  kinds.push(await button());
}
await page.locator("#history .hx-kind").click();
kinds.push(await button());
await page.locator("#history .hx-kind").click();
check(kinds.map((k) => k.split(" ")[0]).join() === "Post,Run,Post,Run", "a note that begins with an SQL word is posted; the switch makes it SQL", kinds.join(" | "));
await postNote("show me what breaks", false);
check(await until(() => (window as any).ursaConsole.record.entries().some((e: any) => e.op === "note" && e.client.kind === "agent" && /Which airport\?/.test(e.note.text))), "a note with no airport: the agent says how to ask");

let how = await pick(FIRST);
check(how !== null, `${FIRST} is selected`, String(how));
{
  // Its name wherever it is said, and its degree once.
  const said = await ev(() => ({
    status: document.querySelector("#results-graph-status")?.textContent ?? "",
    title: document.querySelector(".inspector-title")?.textContent ?? "",
    degrees: [...document.querySelectorAll("#inspector dt")].filter((e) => e.textContent?.trim() === "degree").length,
  }));
  const [, name] = said.title.match(/^node (.+) \(DEN\)$/) ?? [];
  check(!!name && said.status.startsWith(`Selected node ${name} (DEN): `) && said.status.match(/degree/g)?.length === 1 && said.degrees === 1, "the header and the Inspector name it, and say its degree once", JSON.stringify(said));
}
await beat("selected");
const v0 = await version(myTab);
await postNote("what if this closed?", true);
const note = await until(() => (window as any).ursaConsole.record.entries().some((e: any) => e.op === "note" && e.client.kind === "human" && e.note.anchor?.selection?.nodes.length === 1));
check(note, "the note carries the selection");
const chipOf = () => page.locator("#history .hx-note .hx-on").last().innerText();
check(/^(Denver|DEN).* · on your map$/.test(await chipOf()), "and says it in words: the airport, on your map", await chipOf());
await beat("asked");

// ---------------------------------------------------------------- the answer

check(await findingReady(1), "the agent posts a finding");
let finding = (await entries()).findLast((e) => e.op === "finding")?.finding;
check(finding?.claim === claimOf([FIRST]), "its claim is right", finding?.claim);
const evidence = (await entries()).filter((e) => finding?.steps.includes(e.id));
check(evidence.length === 3 && evidence.every((e) => e.op === "query" && !e.error) && /exclude => \['DEN'\]/.test(evidence[0].summary), "its evidence is three queries, the first with exclude => ['DEN']", evidence.map((e) => e.summary.slice(0, 40)).join(" | "));
const agentTab = await ev((g) => (window as any).ursaConsole.results.tabs().find((t: any) => t.graphTab === g), finding.graph).then((t: any) => t && { unread: t.unread, label: t.label, owner: t.graphTab });
check(agentTab?.label === "DEN closed" && finding.graph !== myTab, "in a tab of its own, \"DEN closed\"", JSON.stringify(agentTab));
check(await waitProposal(1), "and a proposal");
let p = (await proposals()).at(-1);
check(p?.command === ".expand DEN" && p.graph === myTab && p.state === "pending", "the proposal is .expand DEN on the person's tab", JSON.stringify(p));
check((await version(myTab)) === v0 && (await nodes(myTab)) === before, "the person's tab is as it was");
if (log) {
  // One line for each note it read: the one that named no airport, and this one.
  const lines = page.locator("#history .hx-steps-item", { hasText: "read your note and selection" });
  const line = lines.last();
  check((await lines.count()) === 2 && /connected_components/.test(await line.innerText()) && !/\bread\b/.test(await line.locator(".hx-steps-line").innerText()), "the log says what it read, beside its steps: your note and selection", (await page.locator("#history .hx-steps-item").allInnerTexts()).join(" | "));
}
await beat("answered");

const card = page.locator("#history .hx-finding").last();
await card.locator(".hx-open").click();
await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), finding.graph);
await settled();
const lit = await until((n) => (window as any).ursaConsole.results.pane()?.otherSelectionBox()?.count === n, stranded([FIRST]).towns.length, 10_000);
const figureShown = await until(() => (window as any).ursaConsole.results.overlay().figure !== null, undefined, 10_000);
const figure = await ev(() => (window as any).ursaConsole.results.overlay().figure);
check(figureShown && figure.value === `${stranded([FIRST]).towns.length} towns` && /^stranded with DEN closed/.test(figure.label), "its key number is drawn on that graph", JSON.stringify(figure));
check((await card.locator(".hx-key-value").innerText()) === figure?.value, "and heads its card", await card.innerText());
{
  // Clear of what else lies over the drawing.
  const over = await ev(() => {
    const box = (s: string) => {
      const e = document.querySelector(s) as HTMLElement | null;
      return e && e.offsetParent && !e.hidden ? e.getBoundingClientRect() : null;
    };
    const f = box(".rs-figure")!;
    const meets = (o: DOMRect | null) => o !== null && f.left < o.right && o.left < f.right && f.top < o.bottom && o.top < f.bottom;
    return [".rs-preview", ".rs-behind", ".rs-legend", ".rs-looking", ".graph-legend", ".canvas-about"].filter((s) => meets(box(s)));
  });
  check(over.length === 0, "clear of the banner, the legends and the label beside it", over.join(" "));
}
check(lit, "opening the finding shows the agent's tab, with the towns lit up", String(await ev(() => (window as any).ursaConsole.results.overlay().looking)));
await beat("finding");

// ---------------------------------------------------------------- preview and apply

/** Preview the last proposal, check its ghosts, and apply it. */
async function previewAndApply(label: string, closed: string[]) {
  const towns = new Set(stranded(closed).towns);
  const at = await nodes(myTab);
  await showGraph(myTab);
  await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), myTab);
  await settled();
  // From the whole map: Preview itself brings the ghosts into view.
  await page.locator("#results-graph-stage canvas").press("0");
  await settled();
  const whole = await camera();
  const proposed = page.locator("#history .hx-proposal").last();
  await proposed.getByRole("button", { name: "Preview", exact: true }).click();
  const ghosted = await until(() => (window as any).ursaConsole.results.pane()?.previewCounts()?.nodes > 0);
  await page.waitForTimeout(shots ? 700 : 100);
  const ghosts = (await ev(() => (window as any).ursaConsole.results.pane().previewCounts()))?.nodes ?? 0;
  const banner = (await ev(() => (window as any).ursaConsole.results.overlay())).banner ?? "";
  check(ghosted && ghosts <= towns.size && banner.includes(`+${ghosts} nodes`) && (await nodes(myTab)) === at, `${label}: Preview draws the towns as ghosts, and applies nothing`, `${ghosts} ghosts; ${banner}`);
  await rested();
  const [left, top, right, bottom] = await clear();
  const box = (await places()).ghosts ?? [];
  check(box[0] >= left && box[1] >= top && box[2] <= right && box[3] <= bottom && Math.max((box[2] - box[0]) / (right - left), (box[3] - box[1]) / (bottom - top)) > 0.3, `${label}: the ghosts are in view, and large enough to see`, box.map(Math.round).join(" "));
  await beat(`${label}-preview`);
  // Exit puts the camera back; Preview again.
  await page.locator(".rs-preview button", { hasText: "Exit preview" }).click();
  await rested();
  const back = await camera();
  check(back.every((v, i) => Math.abs(v - whole[i]) <= 1e-3 * Math.max(1, Math.abs(whole[i]))), `${label}: Exit preview puts the camera back`, `${whole} ${back}`);
  await proposed.getByRole("button", { name: "Preview", exact: true }).click();
  await until(() => (window as any).ursaConsole.results.pane()?.previewCounts()?.nodes > 0);
  // (The camera sets off for the ghosts a frame or two after they are drawn, later on a
  // busy machine: wait for it to leave where Exit put it, and then to rest.)
  for (let i = 0; i < 60 && JSON.stringify(await camera()) === JSON.stringify(back); i++) await page.waitForTimeout(50);
  await rested();
  // Where the ghosts stand in this preview, which is the one applied.
  const shown = (await places()).ghosts ?? box;
  await page.locator(".rs-preview button", { hasText: "Apply" }).click();
  const applied = await until(([g, n]: any) => (window as any).ursaConsole.paired.graph(g).nodes === n, [myTab, at + ghosts] as const);
  const state = (await proposals()).at(-1)?.state;
  check(applied && state === "applied", `${label}: Apply adds them to the person's tab`, `${at} + ${ghosts} → ${await nodes(myTab)}, ${state}`);
  await settled();
  // Its step stands where the card was, in view; the tab counts what it shows now.
  // (Found and measured in one go: a redraw of History replaces its entries.)
  await page.locator("#history .hx-item.proposed").last().waitFor();
  const placed = await page.evaluate(() => {
    const li = [...document.querySelectorAll("#history .hx-item.proposed")].at(-1)!;
    const box = li.getBoundingClientRect();
    const view = li.closest(".hx-scroll")!.getBoundingClientRect();
    return { after: (li.previousElementSibling as HTMLElement | null)?.dataset.op ?? null, seen: box.top >= view.top - 1 && box.bottom <= view.bottom + 1 };
  });
  check(placed.after === "finding" && placed.seen, `${label}: its step stands where the card was`, JSON.stringify(placed));
  if (!log) {
    const tab = await page.locator('.rs-tab[aria-selected="true"] .rs-tab-count').innerText();
    check(tab === (at + ghosts).toLocaleString("en-US"), `${label}: the tab counts the nodes it shows now`, tab);
  }
  await rested();
  // The new towns are where their ghosts were, in view, marked as the
  // agent's and named; a click elsewhere ends the marks.
  const now = (await places()).nodes;
  // (The layout lets the new towns out from the hub once they are real, by more the tighter the ghosts
  // were drawn: ghosts 208 px across have had towns 109 px outside them, one px past half their size,
  // which was the bound here before. Within the ghosts' own size of them, and so still beside them.)
  const slack = 3 + Math.max(shown[2] - shown[0], shown[3] - shown[1]);
  const near = (n: { x: number; y: number }) => n.x >= shown[0] - slack && n.x <= shown[2] + slack && n.y >= shown[1] - slack && n.y <= shown[3] + slack;
  check(now.length === ghosts && now.every((n) => towns.has(n.id)) && now.every(near), `${label}: the new towns are about where the ghosts were, and marked new`, `${now.length} of ${ghosts}; ${now.filter((n) => !near(n)).map((n) => `${n.id}@${Math.round(n.x)},${Math.round(n.y)}`)}; ghosts ${shown.map(Math.round)}`);
  const info = await ev(() => {
    const i = (window as any).ursaConsole.results.pane().view().info();
    return { theirs: i.fresh.theirs, named: i.names.filter((n: any) => /fresh/.test(n.mark ?? "")).map((n: any) => n.text) };
  });
  check(info.theirs === true && info.named.length >= Math.ceil(ghosts * 0.6), `${label}: they are the agent's, and named`, info.named.join(", "));
  await beat(`${label}-applied`);
  const empty = await ev(() => {
    const view = (window as any).ursaConsole.results.pane().view();
    const c = document.querySelector("#results-graph-stage canvas")!;
    for (let y = 70; y < c.clientHeight - 60; y += 20) for (const x of [6, 12, c.clientWidth - 8]) if (view.nodeAt(x, y) == null && !view.edgeAt(x, y)) return { x, y };
    return null;
  });
  if (empty) await page.locator("#results-graph-stage canvas").click({ position: empty });
  check(empty !== null && (await until(() => (window as any).ursaConsole.results.pane().view().info().fresh.nodes.length === 0, undefined, 5_000)), `${label}: a click elsewhere ends the marks`);
  return ghosts;
}
const first = await previewAndApply("first", [FIRST]);
if (given) check(first === stranded([FIRST]).towns.length, "every stranded town was a ghost", String(first));

// ---------------------------------------------------------------- the follow-up

await page.locator("#results-graph-stage canvas").press("f");
await settled();
how = await pick(SECOND, { rest: false });
check(how !== null, `${SECOND} is selected`, String(how));
await postNote("and this one too?", true);
await until(() => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "note" && e.client.kind === "human").length === 3);
const keys = (await entries()).findLast((e) => e.op === "note" && e.client.kind === "human")?.note.anchor?.selection?.keys;
check(JSON.stringify(keys) === JSON.stringify([SECOND]), "a note posted right after the click carries that click's selection", JSON.stringify(keys));
await beat("follow-up");
check(await findingReady(2), "the agent posts a second finding");
finding = (await entries()).findLast((e) => e.op === "finding")?.finding;
check(finding?.claim === claimOf([FIRST, SECOND]), "of both closed together", finding?.claim);
const alone = new Set([...stranded([FIRST]).towns, ...stranded([SECOND]).towns]);
const both = stranded([FIRST, SECOND]).towns.filter((c) => !alone.has(c));
check(both.length > 0 && both.every((c) => finding.body.includes(c)), "it names the towns only the two together cut off", `${both.join(" ")} | ${finding.body}`);
check(await waitProposal(2), "and proposes the next step");
p = (await proposals()).at(-1);
check(p?.command === `.expand ${SECOND}` && p.graph === myTab, `.expand ${SECOND}`, JSON.stringify(p));
if (log) await page.locator("#history .hx-query .hx-row").first().click();
else await showGraph(myTab);
check(await until((n) => (window as any).ursaConsole.results.pane()?.otherSelectionBox()?.count === n, both.length, 10_000), "those towns are lit up on the person's map", String(await ev(() => (window as any).ursaConsole.results.overlay().looking)));
await beat("both");
await previewAndApply("second", [FIRST, SECOND]);

const ran = await running;
check(ran.failed.length === 0, "no step of the agent's failed", ran.failed.join("; "));

// ---------------------------------------------------------------- a reload

const had = await nodes(myTab);
await page.reload();
await page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected" && (window as any).ursaConsole?.paired.me, null, { timeout: 30_000 });
const back = await until(([g, n]: any) => {
  const { results } = (window as any).ursaConsole;
  return results.drawn()?.graphTab === g && results.pane()?.view()?.info()?.nodes === n;
}, [myTab, had] as const);
const again = await ev((g) => {
  const { results, paired } = (window as any).ursaConsole;
  return { tabs: results.tabs().map((t: any) => `${t.graphTab} ${t.label}`), mine: paired.isMe(paired.graph(g)?.owner), others: [...document.querySelectorAll("#history .hx-client.other")].length };
}, myTab);
check(back && again.mine && again.others === 0, "after a reload, the person's map is shown again, and is theirs", JSON.stringify(again));

check(errors.length === 0, "no page errors", errors.join(" | "));
if (shots) await Bun.write(join(shots, `${layout}-agent.log`), transcript.join("\n") + "\n");
agent.session.close();
await browser.close();
server.kill("SIGINT");
const stopped = await Promise.race([server.exited, Bun.sleep(10_000).then(() => "timeout" as const)]);
check(stopped === 0, "ursa serve stops gracefully", String(stopped));
}

for (const layout of LAYOUTS) await story(layout);
if (failures.length) {
  console.log(`\n${failures.length} failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("\nall passed");
process.exit(0);
