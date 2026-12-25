// End-to-end test of the console's log layout (URSA-95, design board H2;
// web/console/log.js, and history.js's log): the Record as a log with its
// composer, beside one large canvas, over `ursa serve`, in headless Chromium.
// The human works in the page; the agent is scripts/agent.ts, running its
// demo ("Bridges", scripts/agent-demo.json) in the same session.
//
//   bun tests/console-log.ts [port] [ursa binary] [screenshot dir]
//   bun run test:console-log -- 9171
//
// It starts `ursa serve` on a root of its own (data/ with the karate club's
// Parquet files from web/.data) with this checkout's pages (`bun run build`
// first; the binary as tests/console.ts finds it), and checks:
//
// - `?layout=log` opens the log, which is kept across a reload without it;
//   the rail's Graph goes to the workspace and the header's button comes back;
// - the composer tells a note from SQL, says which, and changes it at a click;
// - it runs SQL and dot-commands, and the canvas shows what ran:
//   a pattern's result drawn, rows as a table, a command's output as text; a
//   failed statement stays in the composer, its error in the log;
// - the question: kept across a reload; Copy as SQL;
// - the canvas's head names the focused entry, and Graph / Table / SQL show it
//   each way, those it has not got disabled;
// - the agent's whole demo leaves the canvas as it was (P3): the same entry,
//   tab, positions and camera;
// - its steps are one line, with their count and time, that opens to them;
//   the finding comes after the steps it rests on;
// - opening the finding shows its graph; a step it rests on shows its rows,
//   read from the agent's result; SQL gives its script;
// - a note with the selection attached;
// - a proposal previewed (ghosts and banner, the head naming it), left with
//   Esc, and applied, after which the head names the step;
// - F6 and Shift+F6 go round the rail, the log, the composer and the canvas;
//   the Files drawer, whose choice goes to the composer; Search; Esc in the
//   graph goes back to the log and keeps the drawing;
// - under 1024px the log stands above the canvas, and nothing scrolls sideways;
// - after a reload, the agent's finding still shows its graph;
// - no page errors.
//
// With a screenshot dir, at twice the pixels: log-layout-*.png.
import { chromium } from "playwright";
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cargoTargetDir, DATA_DIR, WEB } from "../scripts/common";
import { intent } from "../console/intent.js";
import { joinSession, readScript, run as runScript } from "../scripts/agent";

const port = Number(Bun.argv[2] ?? 9171);
const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
const shots = Bun.argv[4];
const failures: string[] = [];
const check = (ok: boolean, label: string, detail = "") => {
  detail = detail.replace(/\s+/g, " ");
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(`${label}${detail ? `: ${detail}` : ""}`);
};

// ---------------------------------------------------------------- the server

const root = realpathSync(mkdtempSync(join(tmpdir(), "ursa-log-")));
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

// ---------------------------------------------------------------- the page

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: shots ? 2 : 1 });
await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: new URL(link!).origin });
const errors: string[] = [];
const page = await context.newPage();
page.setDefaultTimeout(20_000);
page.on("pageerror", (e) => errors.push(`page error: ${e.message}`));
page.on("console", (m) => {
  if (m.type() === "error" && !/WebSocket|Failed to load resource/.test(m.text())) errors.push(`console error: ${m.text()}`);
});
await page.addInitScript(() => {
  try {
    localStorage.setItem("ursa-theme", localStorage.getItem("ursa-theme") ?? "dark");
  } catch {}
});
const connected = () => page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected" && (window as any).ursaConsole?.paired.me, null, { timeout: 30_000 });
const ev = <T, A = undefined>(fn: (arg: A) => T | Promise<T>, arg?: A): Promise<T> => page.evaluate(fn as any, arg);
const until = <A>(fn: (arg: A) => unknown, arg?: A, timeout = 20_000) =>
  page.waitForFunction(fn as any, arg, { timeout, polling: 50 }).then(
    () => true,
    () => false,
  );
const canvas = (): Promise<{ entry: number | null; kind: string; title: string; view: string | null; can: string[] }> => ev(() => (window as any).ursaConsole.log.state());
const layout = () => ev(() => document.documentElement.dataset.layout);
/** Whether `selector` is on screen. */
const seen = (selector: string) => ev((s) => (document.querySelector(s) as HTMLElement)?.checkVisibility?.() ?? false, selector);
const frames = () => ev(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
/** Wait until the layout is done and drawn, and the camera still. */
async function settled() {
  const ok = await until(() => {
    const i = (window as any).ursaConsole.results.pane()?.view()?.info();
    return i && i.frames > 0 && i.layoutDone && !i.pending && !i.fitting;
  }, undefined, 60_000);
  if (!ok) console.log("     (the layout did not settle in 60 s)");
  await frames();
}
/** The drawing's positions and camera, and its tab: what the user sees of it. */
const look = () =>
  ev(() => {
    const { results } = (window as any).ursaConsole;
    const s = results.pane().snapshotState();
    return JSON.stringify({ tab: results.drawn()?.graphTab, nodes: s.nodes, pos: Array.from(s.positions as Float32Array, (v) => Math.round(v * 100)).join(), cam: Array.from(s.camera as Float32Array, (v) => Math.round(v * 100)).join() });
  });
async function shot(name: string) {
  if (!shots) return;
  mkdirSync(shots, { recursive: true });
  await page.mouse.move(1000, 70);
  await page.waitForTimeout(700); // the new entry's flash
  await frames();
  await page.screenshot({ path: join(shots, `log-layout-${name}.png`) });
}
const input = page.locator("#history .hx-input");
/** Type `text` in the composer and run it with ⌘/Ctrl+Enter; resolves once it has run. */
async function compose(text: string) {
  await input.fill(text);
  await input.press("Control+Enter");
  await until(() => (window as any).ursaConsole.session.requests.length === 0);
  await frames();
}

const linked = new URL(link!);
linked.searchParams.set("layout", "log");
await page.goto(linked.href);
await connected();
check((await layout()) === "log" && (await seen("#rail")) && (await seen("#history .hx-compose")) && (await seen("#canvas-head")) && !(await seen("#editor")) && !(await seen(".rs-bar")), "?layout=log opens the log: the rail, the composer and the canvas, no editor or tabs");
const boxes = await ev(() => ["#rail", "#right", "#main"].map((s) => { const b = document.querySelector(s)!.getBoundingClientRect(); return [Math.round(b.left), Math.round(b.width)]; }));
check(JSON.stringify(boxes) === JSON.stringify([[0, 52], [52, 540], [592, 848]]), "at 1440: a 52px rail, a 540px log, and the canvas", JSON.stringify(boxes));
const tall = await ev(() => ["#right", "#history", "#main"].map((s) => Math.round(document.querySelector(s)!.getBoundingClientRect().height)));
check(tall[0] > 800 && tall.every((h) => h === tall[0]), "each fills the window's height", tall.join());
let state = await canvas();
check(state.entry === null && state.can.length === 0 && /Choose an entry in the log/.test((await page.locator("#canvas-text").innerText())), "with nothing focused, the canvas says what it is for", JSON.stringify(state));
await shot("empty");

await page.goto(new URL("/console/", link!).href);
await connected();
check((await layout()) === "log", "the layout is kept in the browser, without the parameter");
await page.locator("#rail-graph").click();
check((await layout()) === "workspace" && (await seen("#editor")) && (await seen("#inspector")) && !(await seen("#rail")), "the rail's Graph goes to the workspace");
const order = await ev(() => [...document.querySelectorAll("#console > *")].map((n) => n.id).filter(Boolean).join() + "|" + [...document.querySelectorAll("#right > section")].map((n) => n.id).join());
check(order === "rail,left,main,right|inspector,history", "with every panel back in its place", order);
await page.locator("#to-log").click();
check((await layout()) === "log", "and the header's button comes back to the log");

// ---------------------------------------------------------------- what the composer takes text for

// (intent.js decides from the text alone: read here as the page reads it.)
const TAKEN: [string, string[]][] = [
  [
    "note",
    [
      "with Denver closed, who is stranded?", "with O'Hare closed, which towns don't have a way out?", "show me what breaks", "show Denver", "select the hubs from the map", "select all hubs near Denver", "select Denver",
      "from Denver to Boston", "from Denver, where can I go?", "explain this finding", "describe the network", "create a view of the hubs", "drop Denver from the map", "update the map", "set Denver aside",
      "use betweenness instead", "call it a day", "copy the towns to a list", "delete the last one", "values matter here", "insert Denver again", "what if this closed?", "...and then?", "# SELECT 1",
    ],
  ],
  [
    "sql",
    [
      "SELECT 1", "select *", "select a, b", "select now()", "select passengers / 2 from airports", "select x from t where name = 'who is this?'", "select a.this from t a", "select count(*) as more from t", "select x from t where y is null",
      "select x from t where id = ?", "with t as (select 1) select * from t", "with recursive t(n) as (select 1) select n from t", "from airports", "from degree(karate)", "from a join b using (id)", "(select 1) union (select 2)", "values (1), (2)",
      "show tables", "show columns from t", "describe airports", "explain analyze select * from t", "create or replace property graph g vertex tables (a)", "drop table t", "update t set x = 1", "delete from t where x = 1",
      "insert into t values (1)", "copy (select 1) to 'x.csv'", "set datafusion.execution.batch_size = 10", "show me what breaks;",
    ],
  ],
  ["command", [".tables", ".graph karate"]],
  ["script", ["-- finding: it holds\nselect 1", ".graph karate\n.expand 1"]],
];
const wrong = TAKEN.flatMap(([kind, texts]) => texts.filter((t) => intent(t).kind !== kind).map((t) => `${JSON.stringify(t)} is ${intent(t).kind}, not ${kind}`));
check(wrong.length === 0, `${TAKEN.flatMap(([, t]) => t).length} texts are taken for what they are: a note, SQL, a command or a script`, wrong.join("; "));
await input.fill("show me what breaks");
const sent = () => page.locator(".hx-send").innerText().then((t) => t.split(/\s/)[0]);
const taken = [await sent(), await page.locator(".hx-kind").innerText()];
await page.locator(".hx-kind").click();
taken.push(await sent());
await input.fill("");
taken.push(String(await page.locator(".hx-kind").isVisible()));
await input.fill("show me what breaks");
taken.push(await sent());
await input.fill("what breaks?");
taken.push(String(await page.locator(".hx-kind").isVisible()));
await input.fill("");
check(taken.map((t) => t.replace(/\s+/g, " ")).join(" | ") === "Post | a note run as SQL | Run | false | Post | false", "the button says Post or Run, and where it could be either, the switch beside it changes it, for that text", taken.join(" | "));

// ---------------------------------------------------------------- the composer and the canvas

await page.locator(".hx-question").fill("Who ties the two sides together?");
await page.locator(".hx-question").press("Enter");
check(await ev(() => document.activeElement?.classList.contains("hx-input") ?? false), "Enter in the question goes to the composer");
await compose(`CREATE VIEW members AS SELECT * FROM 'data/karate_nodes.parquet';
CREATE VIEW ties AS SELECT * FROM 'data/karate_edges.parquet';
CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id));`);
check((await ev(() => (window as any).ursaConsole.record.entries().filter((e: any) => /^CREATE/.test(e.summary) && !e.error).length)) === 3 && (await canvas()).entry === null, "the composer runs a script of statements; with no result, the canvas stays");
await compose("SELECT club, count(*) AS members FROM members GROUP BY club");
state = await canvas();
check(state.kind === "Query" && state.view === "table" && JSON.stringify(state.can) === '["table","sql"]' && (await seen(".rt")) && (await page.locator('.canvas-view[data-view="graph"]').isDisabled()), "rows show as a table, and Graph is disabled", JSON.stringify(state));
await shot("table");
const HOP = "SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both')";
await compose(HOP);
await settled();
state = await canvas();
check(state.view === "graph" && state.title === HOP && state.can.length === 3 && (await seen(".graph-stage canvas")), "a result that is a graph is drawn, and the head names its query", JSON.stringify(state));
const card = page.locator("#history .hx-query").last();
await until(() => /drawn as \d+ nodes/.test([...document.querySelectorAll("#history .hx-query")].at(-1)?.textContent ?? ""));
check(/\d+ rows · drawn as 17 nodes · /.test(await card.innerText()) && (await card.locator(".hx-code").innerText()) === HOP && (await card.locator(".hx-row").getAttribute("aria-current")) === "true", "its entry: its code, its counts with the drawing's, marked as shown", await card.innerText());
await page.locator('.canvas-view[data-view="table"]').click();
check((await canvas()).view === "table" && (await until(() => (document.querySelector(".rs-panel:not([hidden]) .rt") as HTMLElement)?.checkVisibility())), "Table shows its rows");
await page.locator('.canvas-view[data-view="sql"]').click();
check((await page.locator(".canvas-code").innerText()) === HOP && !(await seen("#results")), "SQL shows its statement");
await page.locator('.canvas-view[data-view="graph"]').click();
await until(() => (document.querySelector(".graph-stage canvas") as HTMLElement)?.checkVisibility());
await compose(".tables");
state = await canvas();
check(state.kind === "Command" && /members/.test(await page.locator(".canvas-output").innerText()), "a command that prints shows what it printed", JSON.stringify(state));
await compose("SELECT nothing FROM nowhere");
check((await input.inputValue()) === "SELECT nothing FROM nowhere" && (await page.locator("#history .hx-query.failed .hx-error").count()) === 1 && (await canvas()).kind === "Command", "a statement that fails stays in the composer, its error in the log, and the canvas stays");
await input.fill("");
await card.locator(".hx-row").count();
await page.locator("#history .hx-query .hx-row", { hasText: "hop(karate" }).click();
await until(() => (window as any).ursaConsole.log.state().view === "graph" && (document.querySelector(".graph-stage canvas") as HTMLElement)?.checkVisibility());
await settled();
check((await canvas()).title === HOP, "choosing an entry shows it again");
await page.locator("#history .hx-copy").click();
await until(() => /Copied/.test(document.querySelector(".hx-copy")?.textContent ?? ""));
check((await ev(() => navigator.clipboard.readText())).includes(HOP), "Copy as SQL copies the log's script");

// ---------------------------------------------------------------- a note on the selection

const target = (await ev(() => (window as any).ursaConsole.results.pane().view().expandable(5)))[0];
const stage = (await page.locator(".graph-stage canvas").boundingBox())!;
await page.mouse.click(stage.x + target.x, stage.y + target.y);
await page.locator(".hx-attach").waitFor({ state: "visible" });
check(await until(() => /^node \d+\s*Details$/.test((document.querySelector(".canvas-about") as HTMLElement).innerText.replace(/\s+/g, " "))) && !(await seen("#inspector-body")), "a node selected is named in a line at the canvas's corner");
await page.locator(".canvas-about").click();
check((await seen("#inspector-body")) && /degree/.test(await page.locator("#inspector-body").innerText()), "which opens to the Inspector");
await page.locator(".canvas-about").click();
check(!(await seen("#inspector-body")), "and closes again");
await page.locator(".graph-stage canvas").focus();
await page.keyboard.press("i");
check((await seen("#inspector-body")) && (await ev(() => Boolean(document.activeElement?.closest("#inspector")))), "i in the graph opens it, and goes there");
await page.locator(".canvas-about").click();
await page.locator(".hx-attach").click();
await compose("# This one is in the middle of it. Who else ties the two sides together?");
const note = page.locator("#history .hx-note").last();
await note.waitFor();
check(new RegExp(`node ${target.id} · on your map`).test(await note.innerText()), "a note carries the selection attached to it, and names it", await note.innerText());
check((await canvas()).title === HOP, "posting a note leaves the canvas");

// ---------------------------------------------------------------- the agent's demo

const entryBefore = (await canvas()).entry;
const lookBefore = await look();
const agent = await joinSession(link!, { name: "Claude", kind: "agent" });
const demo = readScript(join(WEB, "scripts", "agent-demo.json"));
const drafted = until(() => Boolean(document.querySelector("#history .hx-finding.state-drafting")), undefined, 60_000);
const ran = runScript(agent, demo, { stepMs: shots ? 700 : 150, log: () => {}, events: false });
check(await drafted, "a finding being drafted shows in the log");
if (shots) await page.screenshot({ path: join(shots, "log-layout-agent-working.png") });
const { failed } = await ran;
check(failed.length === 0, "the agent's demo runs", failed.join("; "));
await page.locator("#history .hx-proposal.state-pending").waitFor();
await frames();
check((await canvas()).entry === entryBefore && (await look()) === lookBefore, "all of it leaves the canvas as it was: the entry, the tab, the positions and the camera", JSON.stringify(await canvas()));
const kinds = await ev(() => [...document.querySelectorAll<HTMLElement>("#history .hx-list > .hx-item")].map((li) => li.dataset.op));
check(JSON.stringify(kinds.slice(-5)) === '["steps","finding","note","proposal","note"]' || JSON.stringify(kinds.slice(-5)) === '["steps","note","finding","proposal","note"]', "the log: its steps, the finding after them, its notes and its proposal", JSON.stringify(kinds));
const line = page.locator("#history .hx-steps-item");
const words = (await line.innerText()).replace(/\s+/g, " ");
check((await line.count()) === 1 && /5 steps · [\d.]+ m?s$/.test(words) && /\.expand 32/.test(words) && /betweenness/.test(words), "its steps are one line, naming them, with their count and time", words);
await shot("agent-done");
await line.locator(".hx-steps-toggle").click();
check((await line.locator(".hx-steps .hx-row").count()) === 5 && (await line.locator(".hx-steps-toggle").getAttribute("aria-expanded")) === "true", "the line opens to its five steps");
await shot("steps-open");
await page.keyboard.press("ArrowDown");
check(await ev(() => Boolean(document.activeElement?.closest(".hx-steps"))), "Down goes into them");
await line.locator(".hx-steps-toggle").click();
check((await line.locator(".hx-steps").count()) === 0, "and it closes again");

// ---------------------------------------------------------------- the finding

const finding = page.locator("#history .hx-finding");
await finding.locator(".hx-open").click();
await until(() => (window as any).ursaConsole.results.drawn()?.owner?.kind === "agent" && (window as any).ursaConsole.log.state().kind === "Finding");
await settled();
state = await canvas();
check(state.title === "Member 2 is the club's bridge" && state.view === "graph" && state.can.length === 3 && (await until(() => /shown in canvas/.test(document.querySelector(".hx-finding")?.textContent ?? ""))), "opening the finding shows its graph, and the head names it", JSON.stringify(state));
await finding.scrollIntoViewIfNeeded();
await shot("finding");
await finding.locator(".hx-evidence-step").first().click();
await until(() => (window as any).ursaConsole.log.state().view === "table" && (document.querySelector(".rs-panel:not([hidden]) .rt") as HTMLElement)?.checkVisibility());
state = await canvas();
const cells = await page.locator(".rs-panel:not([hidden]) .rt-body .rt-row").first().innerText();
check(state.kind === "Query" && state.view === "table" && /Mr\. Hi|Officer/.test(cells), "a step it rests on shows the agent's rows, with nothing run", `${JSON.stringify(state)} ${cells}`);
await shot("evidence");
await finding.locator(".hx-row").click();
await page.locator('.canvas-view[data-view="sql"]').click();
check(/ties_across[\s\S]*\.graph [\s\S]*\.expand 32[\s\S]*betweenness\(karate\)/.test(await page.locator(".canvas-code").innerText()), "its SQL is the steps it rests on, with the drawing its .expand is of", await page.locator(".canvas-code").innerText());
await finding.locator(".hx-act", { hasText: "Keep" }).click();
check(await until(() => Boolean(document.querySelector("#history .hx-finding.state-kept"))), "Keep keeps it");

// ---------------------------------------------------------------- the proposal

const proposal = page.locator("#history .hx-proposal");
await proposal.locator(".hx-act", { hasText: "Preview" }).click();
await until(() => (window as any).ursaConsole.results.overlay().banner !== null && Boolean(document.querySelector(".hx-proposal.state-previewing .hx-delta")));
await settled();
state = await canvas();
check(state.kind === "Proposal" && state.view === "graph" && (await seen(".rs-preview")) && (await ev(() => (window as any).ursaConsole.results.pane().previewCounts()?.nodes)) === 4, "Preview draws its ghosts in your tab, with the banner, and the head names it", JSON.stringify(state));
await shot("preview");
await page.locator("body").press("Escape");
check(await until(() => (window as any).ursaConsole.results.overlay().banner === null && Boolean(document.querySelector(".hx-proposal.state-pending"))), "Esc leaves the preview");
await proposal.locator(".hx-act", { hasText: "Preview" }).click();
await until(() => (window as any).ursaConsole.results.overlay().banner !== null);
await page.locator(".rs-preview button", { hasText: "Apply" }).click();
check(await until(() => (window as any).ursaConsole.log.state().kind === "Step" && (window as any).ursaConsole.log.state().title === ".expand 2" && !document.querySelector(".hx-proposal")), "applied, it is a step, and the head names that", JSON.stringify(await canvas()));
check(/Claude proposed[\s\S]*you applied/.test(await page.locator("#history .hx-item.proposed").innerText()), "which credits you both");
await settled();
await shot("applied");

// ---------------------------------------------------------------- the keyboard

const at = () => ev(() => { const a = document.activeElement as HTMLElement; return a.classList.contains("hx-input") ? "composer" : a.id; });
await page.locator("#rail").focus();
const round: string[] = [];
for (let i = 0; i < 4; i++) {
  round.push(await at());
  await page.keyboard.press("F6");
}
round.push(await at());
await page.keyboard.press("Shift+F6");
round.push(await at());
check(round.join() === "rail,history,composer,main,rail,main", "F6 goes round the rail, the log, the composer and the canvas; Shift+F6 back", round.join());

await page.locator(".graph-stage canvas").focus();
await page.keyboard.press("Escape");
await page.keyboard.press("Escape");
check((await ev(() => Boolean(document.activeElement?.closest("#history")))) && (await ev(() => (window as any).ursaConsole.results.pane().isOpen())), "Esc in the graph goes back to the log, and the drawing stays");
await page.locator("#rail-search").click();
check((await ev(() => document.activeElement?.closest(".graph-search") !== null)) && (await seen(".graph-search input")), "Search opens the graph's search");
await page.keyboard.press("Escape");

await page.locator("#rail-files").click();
check((await seen("#sources")) && (await at()) === "sources", "Files opens the sources and catalog");
await page.locator("#catalog [role=treeitem]", { hasText: "members" }).first().waitFor();
await shot("files");
await page.locator("#catalog [role=treeitem]", { hasText: "karate" }).first().dblclick();
await until(() => (document.querySelector(".hx-input") as HTMLTextAreaElement).value !== "", undefined, 5_000);
check(/karate/.test(await input.inputValue()), "what is chosen there goes to the composer", await input.inputValue());
await page.keyboard.press("Escape");
check(!(await seen("#left")), "Esc closes the drawer");
await compose(".graph karate");
await until(() => (window as any).ursaConsole.results.pane()?.view()?.info()?.nodes === 34);
state = await canvas();
check(state.kind === "Drawing" && state.title === ".graph karate" && state.view === "graph", ".graph in the composer draws a graph in the canvas", JSON.stringify(state));
await compose(".hide 0");
check((await canvas()).title === ".hide 0" && (await ev(() => (window as any).ursaConsole.record.entries().at(-1).nodes)) === 33, "and a graph step acts on the graph shown", JSON.stringify(await canvas()));

// ---------------------------------------------------------------- narrow, light, and a reload

for (const [w, h] of [[900, 1000], [390, 844]]) {
  await page.setViewportSize({ width: w, height: h });
  await frames();
  const narrow = await ev(() => {
    const [log, main] = ["#right", "#main"].map((s) => document.querySelector(s)!.getBoundingClientRect());
    return { above: log.bottom <= main.top + 1 && log.height > 200 && main.height > 200, wide: document.documentElement.scrollWidth <= innerWidth };
  });
  check(narrow.above && narrow.wide, `at ${w}px the log stands above the canvas, and nothing scrolls sideways`, JSON.stringify(narrow));
  const results = await ev(() => document.querySelector("#results")!.getBoundingClientRect().height);
  check(results > 250, `and the drawing fills the canvas at ${w}px`, String(results));
  await settled();
  await shot(`narrow-${w}`);
}
await page.setViewportSize({ width: 1440, height: 900 });
await page.locator("#history .hx-finding .hx-row").click();
await settled();
if (shots) {
  await ev(() => (document.documentElement.dataset.theme = "light"));
  await shot("light");
  await ev(() => (document.documentElement.dataset.theme = "dark"));
}
const theirs = await joinSession(link!, { name: "Another page", kind: "human" });
check((await theirs.session.call("title", {})).title === "Who ties the two sides together?", "the question is the session's: every client has it");
await theirs.session.call("title.set", { title: "Who holds the club together?" });
check(await until(() => (document.querySelector(".hx-question") as HTMLInputElement).value === "Who holds the club together?"), "and one written elsewhere shows here");
await theirs.session.call("title.set", { title: "Who ties the two sides together?" });
theirs.session.close();
await page.reload();
await connected();
await page.locator("#history .hx-finding .hx-row").waitFor();
await until(() => (document.querySelector(".hx-question") as HTMLInputElement).value !== "");
check((await page.locator(".hx-question").inputValue()) === "Who ties the two sides together?", "the question is kept across a reload");
check(await until(() => (window as any).ursaConsole.log.state().kind === "Finding" && (window as any).ursaConsole.log.state().view === "graph"), "and the canvas shows the entry it did", JSON.stringify(await canvas()));
check((await page.locator("#history .hx-item.by-you").count()) > 5 && (await page.locator("#history .hx-item.by-other").count()) === 0, "what you ran before it is still yours");
await page.locator("#history .hx-finding .hx-row").click();
check(await until(() => (window as any).ursaConsole.results.drawn()?.owner?.kind === "agent" && (window as any).ursaConsole.log.state().view === "graph"), "after a reload, the finding still shows its graph", JSON.stringify(await canvas()));

// A graph command from the workspace's editor draws a tab of its own.
await page.locator("#rail-graph").click();
await until(() => document.documentElement.dataset.layout !== "log" && (window as any).ursaConsole.editor);
const tabsBefore = await ev(() => (window as any).ursaConsole.results.tabs().length);
const drew = await ev(() => (window as any).ursaConsole.editor.insert(".graph karate", { statement: true, run: true }));
check(drew === true && (await until((n) => (window as any).ursaConsole.results.tabs().length === n + 1 && (window as any).ursaConsole.results.drawn()?.owner?.kind === "human", tabsBefore)), "in the workspace, .graph in the editor draws a graph tab");

check(errors.length === 0, "no page errors", errors.join(" | "));
agent.session.close();
await browser.close();
if (failures.length) {
  console.log(`\n${failures.length} failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("\nall passed");
process.exit(0);
