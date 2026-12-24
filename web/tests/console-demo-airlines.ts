// End-to-end test of the Console demo "What if this airport closed?"
// (URSA-166; usecases/airlines/console-demo/README.md) over `ursa serve`, in
// headless Chromium: a person at the console's own controls, and the scripted
// agent (scripts/agent.ts running scripts/agent-airlines.json) in one session.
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
// - the README's query draws the backbone, and Denver is selected on it, by a
//   click where it can be clicked, else with the graph's search;
// - a note with no airport gets an answer that says how to ask;
// - "what if this closed?", with the selection attached, gets: a tab of the
//   agent's, unread, the person's tab unchanged; a finding whose claim has the
//   right towns and passengers, with its evidence; a proposal on their tab;
// - the finding opens the agent's tab, with the towns as its selection;
// - Preview draws the towns as ghosts, brings them into view and changes
//   nothing, and Exit preview puts the camera back; Apply adds them where the
//   ghosts were, marked as the agent's and named until a click elsewhere;
// - a second airport is added to the first: the finding is of both closed, and
//   its proposal is applied too;
// - the agent's script ran with no failed step, and the page with no error.
//
// With a screenshot dir it saves each beat, beat-NN-*.png, at 1440x900 (twice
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
const failures: string[] = [];
const check = (ok: boolean, label: string, detail = "") => {
  detail = detail.replace(/\s+/g, " ");
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(`${label}${detail ? `: ${detail}` : ""}`);
};

// ---------------------------------------------------------------- the database and the server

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
const server = Bun.spawn([bin, "serve", database, "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
process.on("exit", () => server.kill());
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

// ---------------------------------------------------------------- the console

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: shots ? 2 : 1 });
const errors: string[] = [];
const page = await context.newPage();
page.on("pageerror", (e) => errors.push(`page error: ${e.message}`));
page.on("console", (m) => {
  if (m.type() === "error" && !/WebSocket|Failed to load resource/.test(m.text())) errors.push(`console error: ${m.text()}`);
});
// The README's layout: the left column closed, a low editor, a wide Record.
await page.addInitScript(() => {
  localStorage.setItem("ursa-console-layout", JSON.stringify({ open: { left: false, right: true }, right: 400, rows: { main: 0.18, right: 0.3 } }));
});
await page.goto(link);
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
    await page.waitForTimeout(400);
    await page.screenshot({ path: join(shots, `beat-${n}-${name}.png`) });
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
async function pick(code: string): Promise<string | null> {
  const at = await ev((code) => (window as any).ursaConsole.results.pane().view().expandable(1000).find((n: any) => n.id === code) ?? null, code);
  if (at) {
    const box = (await page.locator("#results-graph-stage canvas").boundingBox())!;
    await page.mouse.click(box.x + at.x, box.y + at.y);
  } else {
    await page.locator("#results-graph-find").click();
    // ORD is in other airports' names too: the one whose key it is, is meant.
    await page.keyboard.insertText(code);
    await page.keyboard.press("Enter");
  }
  // The page tells the session a moment after the view selects (it waits for
  // a drag to end): the note's selection is the session's, so wait for that.
  const ok = await until((code) => {
    const { paired, results } = (window as any).ursaConsole;
    const shown = results.pane().view().info().selection as { index: number; id: string }[];
    const told = paired.selections.get(results.drawn()?.graphTab)?.get(paired.me.id) ?? [];
    return shown.length === 1 && shown[0].id === code && told.length === 1 && told[0] === shown[0].index;
  }, code, 10_000);
  await settled();
  return ok ? (at ? "a click" : "the search") : null;
}
const camera = (): Promise<number[]> => ev(() => Array.from((window as any).ursaConsole.results.pane().view().info().camera as number[]));
/** Wait for the camera to rest. */
async function rested() {
  let was = "";
  for (let i = 0; i < 40; i++) {
    const now = JSON.stringify(await camera());
    if (now === was) return;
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
await page.locator(".cm-content").click();
await page.keyboard.insertText(MAP);
await page.keyboard.press("Control+Enter");
await page.locator(".rs-view-tab", { hasText: "Graph" }).click({ timeout: 20_000 });
const drawn = await until(() => {
  const { results, paired } = (window as any).ursaConsole;
  return results.pane()?.view()?.info()?.notShownKnown === true && paired.graph(results.drawn()?.graphTab);
}, undefined, 60_000);
await settled();
const myTab = await mine();
const before = await nodes(myTab);
check(drawn && before > 100, "the README's query draws the network", `${before} airports in ${myTab}`);
await beat("network");

// The agent joins, and waits.
const agent = await joinSession(link, { name: "Claude", kind: "agent" });
const script = readScript(join(WEB, "scripts", "agent-airlines.json"));
const transcript: string[] = [];
const running = run(agent, script, { stepMs, rounds: 3, events: false, log: (l) => transcript.push(l) });
check(await until(() => (window as any).ursaConsole.presence.state().agents[0]?.name === "Claude"), "Claude is in the session");

await postNote("hello, can you help with a question?", false);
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
await beat("answered");

const card = page.locator("#history .hx-finding").last();
await card.locator(".hx-open").click();
await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), finding.graph);
await settled();
const lit = await until((n) => (window as any).ursaConsole.results.pane()?.otherSelectionBox()?.count === n, stranded([FIRST]).towns.length, 10_000);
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
  await rested();
  await page.locator(".rs-preview button", { hasText: "Apply" }).click();
  const applied = await until(([g, n]: any) => (window as any).ursaConsole.paired.graph(g).nodes === n, [myTab, at + ghosts] as const);
  const state = (await proposals()).at(-1)?.state;
  check(applied && state === "applied", `${label}: Apply adds them to the person's tab`, `${at} + ${ghosts} → ${await nodes(myTab)}, ${state}`);
  await settled();
  await rested();
  // The new towns are where their ghosts were, in view, marked as the
  // agent's and named; a click elsewhere ends the marks.
  const now = (await places()).nodes;
  const near = (n: { x: number; y: number }) => n.x >= box[0] - 3 && n.x <= box[2] + 3 && n.y >= box[1] - 3 && n.y <= box[3] + 3;
  check(now.length === ghosts && now.every((n) => towns.has(n.id)) && now.every(near), `${label}: the new towns are where the ghosts were, and marked new`, `${now.length} of ${ghosts}; ${now.filter((n) => !near(n)).map((n) => n.id)}`);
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
how = await pick(SECOND);
check(how !== null, `${SECOND} is selected`, String(how));
await postNote("and this one too?", true);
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
await showGraph(myTab);
check(await until((n) => (window as any).ursaConsole.results.pane()?.otherSelectionBox()?.count === n, both.length, 10_000), "those towns are lit up on the person's map", String(await ev(() => (window as any).ursaConsole.results.overlay().looking)));
await beat("both");
await previewAndApply("second", [FIRST, SECOND]);

const ran = await running;
check(ran.failed.length === 0, "no step of the agent's failed", ran.failed.join("; "));
check(errors.length === 0, "no page errors", errors.join(" | "));
if (shots) await Bun.write(join(shots, "agent.log"), transcript.join("\n") + "\n");
agent.session.close();
await browser.close();
server.kill("SIGINT");
const stopped = await Promise.race([server.exited, Bun.sleep(10_000).then(() => "timeout" as const)]);
check(stopped === 0, "ursa serve stops gracefully", String(stopped));
if (failures.length) {
  console.log(`\n${failures.length} failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("\nall passed");
process.exit(0);
