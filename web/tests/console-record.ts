// End-to-end test of the console's Record in paired mode (URSA-93, URSA-94,
// web/console/history.js; design/console.md §4.8): a human in the console
// and an agent, driven from this test over a WebSocket of its own, in one
// shared session, over `ursa serve`, in headless Chromium.
//
//   bun tests/console-record.ts [port] [ursa binary] [screenshot dir]
//   bun run test:console-record -- 9131
//
// It starts `ursa serve` on a root of its own (data/ with the karate club's
// Parquet files from web/.data) with this checkout's pages (`bun run build`
// first; the binary as tests/console.ts finds it), opens the console, and
// joins the session as "claude", an agent (`hello {client: {kind:
// "agent"}}`, the cookie the console's link set). It checks:
//
// - the panel is the Record, and its entries are named "You" for this page
//   and by name for the agent, each with its author's bar;
// - an agent's long query shows as running (its time ticking, with Cancel)
//   and Cancel stops it (`cancel {client}`): the entry ends in place,
//   cancelled; a short one is replaced in place by its end;
// - the filters (All, You, claude, Findings), kept across a reload;
// - a note with the human's selection attached (`note.post {anchor:
//   {selection}}`), as the agent hears it;
// - a finding: drafting (no actions), new (announced, unread, not taking the
//   keyboard), opened, kept ("by you"); another dismissed, then Undo;
// - a proposal: pending (announced), Preview (previewing, with its counts)
//   and Esc, Dismiss (declined) and Undo; pending on the graph as it is after a
//   step that leaves it applying, with its preview's counts anew; stale once
//   the human takes its step, and Ask claude to redo (a note anchored to it);
//   a fresh one applied, whose step credits both;
// - Copy as SQL: the applied step and the kept finding (`-- finding:`), and
//   no note, no dismissed finding, no declined proposal;
// - no page errors.
//
// With a screenshot dir, it saves the console and the Record close up in
// dark and light, at 1440×900 and 900×900.
import { chromium, type Page } from "playwright";
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cargoTargetDir, DATA_DIR, WEB } from "../scripts/common";

const port = Number(Bun.argv[2] ?? 9131);
const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
const shots = Bun.argv[4];
const failures: string[] = [];
const check = (ok: boolean, label: string, detail = "") => {
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(`${label}${detail ? `: ${detail}` : ""}`);
};
/** A long statement: a sum over 10^11 rows, which runs until it is cancelled. */
const FOREVER = "SELECT sum(value) AS s FROM range(0, 100000000000)";

// ---------------------------------------------------------------- the server

const root = realpathSync(mkdtempSync(join(tmpdir(), "ursa-record-")));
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
const served = Number(new URL(link!).port);
const base = `http://127.0.0.1:${served}`;
const token = new URL(link!).searchParams.get("token")!;

// ---------------------------------------------------------------- the agent

/**
 * An agent on the shared session, over a WebSocket of its own, as
 * ursa-server/tests/paired.rs's: JSON requests `{v, id, op, args, parts}`,
 * replies `{id, ok, result | error}` (their binary parts are skipped), and
 * events `{event, …}`, which it keeps.
 */
class Agent {
  ws!: WebSocket;
  me: any;
  events: any[] = [];
  private next = 1;
  private waiting = new Map<number, (reply: any) => void>();

  static async join(name: string) {
    const agent = new Agent();
    agent.ws = new WebSocket(`ws://127.0.0.1:${served}/session`, {
      headers: { Origin: base, Cookie: `ursa_token_${served}=${token}` },
    } as any);
    agent.ws.binaryType = "arraybuffer";
    await new Promise((ok, fail) => {
      agent.ws.onopen = ok;
      agent.ws.onerror = (e) => fail(new Error(`the agent's socket: ${(e as any).message ?? "failed"}`));
    });
    agent.ws.onmessage = (m) => {
      if (typeof m.data !== "string") return;
      const message = JSON.parse(m.data);
      if (message.event) agent.events.push(message);
      else agent.waiting.get(message.id)?.(message);
    };
    const hello = await agent.call("hello", { protocol: 1, session: "shared", client: { name, kind: "agent" } });
    agent.me = hello.result.client;
    return agent;
  }

  /** Send `op`; resolves to its reply. */
  call(op: string, args: any = {}): Promise<any> {
    const id = this.next++;
    const reply = new Promise((done) => this.waiting.set(id, done));
    this.ws.send(JSON.stringify({ v: 1, id, op, args, parts: [] }));
    return reply;
  }

  /** `op`'s result; throws its error. */
  async ok(op: string, args: any = {}) {
    const r = await this.call(op, args);
    if (!r.ok) throw new Error(`${op}: ${r.error?.kind}: ${r.error?.message}`);
    return r.result;
  }

  close() {
    this.ws.close();
  }
}

// ---------------------------------------------------------------- the page

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: base });
const errors: string[] = [];
function watch(p: Page, name: string) {
  p.on("pageerror", (e) => errors.push(`${name}: page error: ${e.message}`));
  p.on("console", (m) => {
    if (m.type() === "error" && !/WebSocket|Failed to load resource/.test(m.text())) errors.push(`${name}: console error: ${m.text()}`);
  });
}
const connected = (p: Page) => p.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected" && (window as any).ursaConsole?.paired.me, null, { timeout: 30_000 });

const page = await context.newPage();
watch(page, "page");
// Dark, and a layout with room for the Record: the inspector small, the right column wide.
await page.addInitScript(() => {
  try {
    if (!sessionStorage.getItem("record-test")) {
      sessionStorage.setItem("record-test", "1");
      localStorage.setItem("ursa-console-layout", JSON.stringify({ right: 400, rows: { main: 0.3, right: 0.15 } }));
      localStorage.setItem("ursa-theme", "dark");
      localStorage.removeItem("ursa-console-record-filter");
    }
  } catch {}
});
await page.goto(link!);
await connected(page);

/** The Record's entries on the page, oldest first. */
const entries = (): Promise<any[]> => page.evaluate(() => (window as any).ursaConsole.record.entries());
/** Wait until `fn(entries, arg)` holds; whether it did. */
async function until<A>(fn: (es: any[], arg: A) => boolean, arg: A, timeout = 20_000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    if (fn(await entries(), arg)) return true;
    await Bun.sleep(80);
  }
  return false;
}
/** An element's text as one reads it: the meta line's parts on one line, "You · 10:41 · 34 rows". */
const flat = (s: string) => s.replace(/\s*\n·\n\s*/g, " · ").replace(/\n+/g, "\n").trim();
const item = (id: number | string) =>page.locator(`#history .hx-item[data-id="${id}"]`);
const live = () => page.locator('#history [aria-live="polite"]').textContent();
const said = (pattern: RegExp, timeout = 5_000) =>
  page
    .waitForFunction((src) => new RegExp(src).test(document.querySelector('#history [aria-live="polite"]')?.textContent ?? ""), pattern.source, { timeout })
    .then(() => true, () => false);

const title = (await page.locator("#history-title").textContent()) ?? "";
const skip = await page.locator('.skip-links a[href="#history"]').innerText().then(flat);
check(title.trim() === "Record" && skip === "Skip to the Record", "the panel is the Record, and so is its skip link", `${title} | ${skip}`);
check((await page.locator("#history .hx-compose .hx-input").count()) === 1, "the Record has a composer");

// The human's graph: a hop around member 0, drawn in a tab (g1).
const run = (sql: string) => page.evaluate((sql) => (window as any).ursaConsole.run(sql).then((r: any) => ({ id: r.tab?.id ?? null, error: r.error?.message ?? null })), sql);
for (const sql of [
  "CREATE VIEW members AS SELECT * FROM 'data/karate_nodes.parquet'",
  "CREATE VIEW ties AS SELECT * FROM 'data/karate_edges.parquet'",
  "CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id))",
])
  await run(sql);
const HOP = "SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both')";
const hop = await run(HOP);
await page.evaluate((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), hop.id);
await page.waitForFunction(() => (window as any).ursaConsole.results.pane()?.view()?.info()?.nodes > 0, null, { timeout: 60_000 }).catch(() => {});

// ---------------------------------------------------------------- the agent joins

const claude = await Agent.join("claude");
check(Boolean(claude.me?.id), "the agent joins the shared session", JSON.stringify(claude.me));
await page.waitForFunction(() => (window as any).ursaConsole.paired.agents.length === 1, null, { timeout: 10_000 }).catch(() => {});
const myGraph = await page
  .waitForFunction(() => {
    const p = (window as any).ursaConsole.paired;
    return p.client(p.me.id)?.graph ?? null;
  }, null, { timeout: 10_000 })
  .then((h) => h.jsonValue() as Promise<string>, () => null);
check(Boolean(myGraph), "the human's drawing is a graph tab of theirs, in presence", String(myGraph));

// Mine are "You"; the agent's are its name.
const mine = (await entries()).find((e) => e.summary === HOP);
const myRow = await item(mine?.id).locator(":scope > .hx-row").innerText().then(flat);
const myBar = await item(mine?.id).evaluate((li) => getComputedStyle(li.querySelector(".hx-row")!, "::before").borderLeftColor);
const violet = await page.evaluate(() => {
  const probe = document.createElement("span");
  probe.style.color = "var(--ursa-actor-you)";
  document.body.append(probe);
  const c = getComputedStyle(probe).color;
  probe.remove();
  return c;
});
check(/^You · \d\d:\d\d · \d+ rows · /m.test(myRow) && myBar === violet, "this page's entry: You, its time, its rows and how long, on a violet bar", `${JSON.stringify(myRow)} ${myBar} vs ${violet}`);

// ---------------------------------------------------------------- running, then done, in place

const SHORT = "SELECT count(*) AS n FROM members";
await claude.ok("query", { sql: SHORT });
const short = await until((es, q) => es.some((e) => e.summary === q && e.state === "done"), SHORT);
const shortEntries = (await entries()).filter((e) => e.summary === SHORT);
await page.waitForFunction((q) => [...document.querySelectorAll("#history .hx-row")].some((r) => r.textContent!.includes(q) && !r.querySelector(".hx-elapsed")), SHORT, { timeout: 5_000 }).catch(() => {});
const shortRow = shortEntries[0] ? await item(shortEntries[0].id).locator(":scope > .hx-row").innerText().then(flat) : "";
check(short && shortEntries.length === 1 && /^claude · \d\d:\d\d · 1 row · /m.test(shortRow) && (await item(shortEntries[0].id).count()) === 1, "an agent's query is one entry, its running one replaced by its end", `${shortEntries.length} ${JSON.stringify(shortRow)}`);

const forever = claude.call("query", { sql: FOREVER });
const running = await until((es, q) => es.some((e) => e.summary === q && e.state === "running"), FOREVER);
const runningId = (await entries()).find((e) => e.summary === FOREVER)?.id;
await page.waitForTimeout(400);
const t1 = await item(runningId).locator(".hx-elapsed").innerText().then(flat).catch(() => "");
await page.waitForTimeout(700);
const t2 = await item(runningId).locator(".hx-elapsed").innerText().then(flat).catch(() => "");
const dashed = await item(runningId).evaluate((li) => getComputedStyle(li.querySelector(".hx-row")!, "::before").borderLeftStyle).catch(() => "");
check(running && /^running \d+\.\d s$/.test(t1) && t1 !== t2 && dashed === "dashed", "an agent's long query shows running: a dashed bar, its time ticking", `${running} ${runningId} ${t1} → ${t2}, ${dashed} ${JSON.stringify((await entries()).slice(-3))}`);
const cancel = item(runningId).locator(".hx-cancel");
check((await cancel.count()) === 1 && /Cancel/.test(await cancel.innerText().then(flat)), "with Cancel", (await cancel.count()) ? await cancel.innerText().then(flat) : "none");
if (shots) {
  await page.evaluate(() => (document.activeElement as HTMLElement)?.blur?.());
  await page.locator("#right").screenshot({ path: join(shots, "record-running-dark.png") });
}
await cancel.click();
const stopped = await Promise.race([forever, Bun.sleep(15_000).then(() => null)]);
check(stopped?.error?.kind === "cancelled", "Cancel stops the agent's query (cancel {client})", JSON.stringify(stopped?.error ?? stopped));
const ended = await until((es, id) => es.some((e) => e.id === id && e.state === "done" && e.error === "cancelled"), runningId);
// (The list is drawn a frame after its entries change.)
await page.waitForFunction((id) => /cancelled/.test(document.querySelector(`#history .hx-item[data-id="${id}"] .hx-row`)?.textContent ?? ""), runningId, { timeout: 5_000 }).catch(() => {});
const endedRow = await item(runningId).locator(":scope > .hx-row").innerText().then(flat).catch(() => "");
check(ended && (await page.locator(`#history .hx-item[data-id="${runningId}"]`).count()) === 1 && /cancelled/.test(endedRow) && (await item(runningId).locator(".hx-cancel").count()) === 0, "its entry ends in place, cancelled", JSON.stringify(endedRow));

// ---------------------------------------------------------------- the agent's tab, a step, and the filters

const opened = await claude.ok("graph.open", { text: "SELECT * FROM hop(karate, seeds => [33], steps => 1, direction => 'both')", new: true });
const agentGraph = opened.graph;
const found = await claude.ok("graph.find", { graph: agentGraph, text: "0" }).catch((e) => ({ error: String(e) }));
await until((es) => es.some((e) => e.op === "graph.open" && e.client?.kind === "agent" && e.state === "done"), null);
const pressed = () => page.locator("#history .hx-filter[aria-pressed='true']").innerText().then(flat);
const agentTab = page.locator("#history .hx-filter[data-filter='agent']");
check((await agentTab.innerText().then(flat)) === "claude", "the agent's filter is named for it", await agentTab.innerText().then(flat));
const visibleClients = () => page.evaluate(() => [...document.querySelectorAll("#history .hx-item")].map((li) => li.querySelector(".hx-client")?.textContent ?? li.dataset.op));
await page.locator("#history .hx-filter[data-filter='you']").click();
const yours = await visibleClients();
await agentTab.click();
const theirs = await visibleClients();
check(yours.length > 0 && yours.every((c) => c === "You") && theirs.length > 0 && theirs.every((c) => c === "claude"), "You shows this page's entries, claude the agent's", `${JSON.stringify(yours)} | ${JSON.stringify(theirs)}`);
await page.reload();
await connected(page);
await page.waitForFunction(() => (window as any).ursaConsole.record.entries().length > 0, null, { timeout: 10_000 }).catch(() => {});
check((await pressed()) === "claude" && (await visibleClients()).every((c) => c === "claude"), "the filter is kept across a reload", await pressed());
await page.locator("#history .hx-filter[data-filter='all']").click();
// The page drew the human's tab again on reload: show it.
await page.evaluate((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id)?.show("graph"), hop.id);
await page.evaluate((g) => (window as any).ursaConsole.paired.focus(g), myGraph);

// ---------------------------------------------------------------- a note on the selection

await page.evaluate((g) => (window as any).ursaConsole.paired.select(g, [1, 2]), myGraph);
const attach = page.locator("#history .hx-attach");
await attach.waitFor({ state: "visible", timeout: 10_000 }).catch(() => {});
check((await attach.isVisible()) && /attach selection · 2 nodes/.test(await attach.innerText().then(flat)), "with a selection, the composer offers to attach it", (await attach.isVisible()) ? await attach.innerText().then(flat) : "hidden");
await attach.click();
check((await attach.getAttribute("aria-pressed")) === "true", "and attaches it when asked");
const NOTE = "# Why are these two so close?";
await page.locator("#history .hx-input").fill(NOTE);
check((await page.locator("#history .hx-send").innerText().then(flat)).startsWith("Post"), "a # line is posted, not run", await page.locator("#history .hx-send").innerText().then(flat));
await page.locator("#history .hx-input").press("Enter");
const noted = await until((es) => es.some((e) => e.op === "note" && e.note?.text === "Why are these two so close?"), null);
const note = (await entries()).find((e) => e.op === "note");
const noteText = note ? await item(note.id).innerText().then(flat) : "";
check(
  noted && note.note.anchor?.selection?.graph === myGraph && note.note.anchor.selection.nodes.join() === "1,2" && /You · \d\d:\d\d · note/.test(noteText) && /2 nodes · on your map/.test(noteText),
  "a note with the selection: anchored to it, shown with its chip",
  `${JSON.stringify(note?.note)} ${JSON.stringify(noteText)}`,
);
check(claude.events.some((e) => e.event === "activity" && e.op === "note" && e.note?.anchor?.selection), "the agent hears the note, with its anchor");
await claude.ok("read", { notes: [note.id] });
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"] .hx-read`), note.id, { timeout: 5_000 }).catch(() => {});
const readText = await item(note.id).innerText().then(flat);
check(/· read by claude/.test(readText) && (await page.locator('#history .hx-item[data-op="read"]').count()) === 0, "once the agent has read it, the note says so, with no row of its own", JSON.stringify(readText));

// ---------------------------------------------------------------- findings

const steps = (await entries()).filter((e) => e.client?.kind === "agent" && e.op !== "read" && e.state === "done" && !e.error).map((e) => e.id);
const draft = await claude.ok("finding.post", { state: "drafting", steps: steps.slice(0, 1), graph: agentGraph });
const draftEntry = draft.entry;
await item(draftEntry).waitFor({ timeout: 10_000 }).catch(() => {});
const draftText = await item(draftEntry).innerText().then(flat).catch(() => "");
check(
  (await item(draftEntry).getAttribute("class"))?.includes("state-drafting") === true && /Finding · drafting/i.test(draftText) && (await item(draftEntry).locator(".hx-skeleton").count()) === 2 && (await item(draftEntry).locator(".hx-act, .hx-link").count()) === 0,
  "a drafting finding: dashed, skeleton lines, its step so far, no actions",
  JSON.stringify(draftText),
);
if (shots) await item(draftEntry).screenshot({ path: join(shots, "record-finding-drafting-dark.png") });
// It becomes new: announced, unread, and it takes neither the keyboard nor the graph.
await page.locator("#history .hx-input").focus();
const CLAIM = "Member 0 and member 33 lead the two factions";
await claude.ok("finding.set", { id: draft.id, claim: CLAIM, body: "Their communities barely touch: two bridges carry every path between them.", steps, state: "new", figure: { value: "2 leaders", label: "hold the club together", nodes: [0, 33] } });
const announcedFinding = await said(/claude found: Member 0/);
const newCard = item(draftEntry);
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-new"), draftEntry, { timeout: 5_000 }).catch(() => {});
const keyboard = await page.evaluate(() => document.activeElement?.classList.contains("hx-input"));
check(announcedFinding && (await newCard.locator(".hx-unread").count()) === 1 && (await newCard.locator(".hx-open").innerText().then(flat)).includes("Open") && Boolean(keyboard), "a new finding: announced politely, unread, with Open, the keyboard left where it was", `${await live()} ${keyboard}`);
check((await newCard.locator(".hx-claim").innerText().then(flat)) === CLAIM && /\d+ steps? · snapshot/.test(await newCard.innerText().then(flat)), "it shows its claim and its steps", await newCard.innerText().then(flat));
const keyNumber = () => newCard.locator(".hx-key").innerText().then(flat).catch(() => "");
check(/^2 leaders\s+hold the club together$/.test(await keyNumber()), "its key number heads it", JSON.stringify(await keyNumber()));
if (shots) await newCard.screenshot({ path: join(shots, "record-finding-new-dark.png") });
await newCard.locator(".hx-open").click();
const openedState = await page.waitForFunction((id) => (window as any).ursaConsole.paired.findings.get(id)?.state === "opened", draft.id, { timeout: 5_000 }).then(() => true, () => false);
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-opened"), draftEntry, { timeout: 5_000 }).catch(() => {});
const actions = await newCard.locator(".hx-actions button").allInnerTexts();
check(openedState && ["Keep", "Dismiss", "Replay", "Copy as SQL", "Reply with a note"].every((a) => actions.includes(a)) && (await newCard.locator(".hx-evidence li").count()) === steps.length, "Open sets it opened: its body, its evidence and Keep, Dismiss, Replay, Copy as SQL, Reply", JSON.stringify(actions));
if (shots) await newCard.screenshot({ path: join(shots, "record-finding-opened-dark.png") });
await newCard.locator(".hx-act", { hasText: "Keep" }).click();
const kept = await page.waitForFunction((id) => (window as any).ursaConsole.paired.findings.get(id)?.state === "kept", draft.id, { timeout: 5_000 }).then(() => true, () => false);
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-kept"), draftEntry, { timeout: 5_000 }).catch(() => {});
check(kept && (await newCard.locator(".hx-kept-by").innerText().then(flat)) === "by you" && /claude found it · \d+ steps?/.test(await newCard.innerText().then(flat)), "Keep keeps it: by you, claude found it", await newCard.innerText().then(flat));
check(/^2 leaders/.test(await keyNumber()), "and its key number", await keyNumber());

// Another, dismissed and then brought back.
const other = await claude.ok("finding.post", { claim: "Member 5 is a dead end", steps: steps.slice(0, 1), graph: agentGraph });
await item(other.entry).waitFor({ timeout: 10_000 }).catch(() => {});
await item(other.entry).locator(".hx-open").click();
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-opened"), other.entry, { timeout: 5_000 }).catch(() => {});
await item(other.entry).locator(".hx-act", { hasText: "Dismiss" }).click();
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-dismissed"), other.entry, { timeout: 5_000 }).catch(() => {});
const struck = await item(other.entry).locator(".hx-struck").evaluate((s) => getComputedStyle(s).textDecorationLine).catch(() => "");
check(struck.includes("line-through") && (await item(other.entry).locator("button", { hasText: "Undo" }).count()) === 1, "Dismiss: one line, struck through, with Undo", struck);
const dismissedScript = await page.evaluate(() => (window as any).ursaConsole.record.script().script);
await item(other.entry).locator("button", { hasText: "Undo" }).click();
const undone = await page.waitForFunction((id) => (window as any).ursaConsole.paired.findings.get(id)?.state === "new", other.id, { timeout: 5_000 }).then(() => true, () => false);
check(undone, "Undo makes it new again");

// The Findings filter.
await page.locator("#history .hx-filter[data-filter='findings']").click();
const onlyFindings = await page.evaluate(() => [...document.querySelectorAll("#history .hx-item")].map((li) => (li as HTMLElement).dataset.op));
check(onlyFindings.length === 2 && onlyFindings.every((op) => op === "finding"), "Findings shows the findings only", JSON.stringify(onlyFindings));
await page.locator("#history .hx-filter[data-filter='all']").click();

// ---------------------------------------------------------------- proposals

/** A node of the human's graph with neighbours not shown. */
const slot = await page.evaluate(async (g) => {
  const { counts } = await (window as any).ursaConsole.session.client.call("graph.notShown", { graph: g });
  return Array.from(counts as Uint32Array).findIndex((n, i) => i > 0 && n > 0);
}, myGraph);
const SUMMARY = "Show the bridges out of member 0's faction";
const p1 = await claude.ok("proposal.post", { summary: SUMMARY, command: `.expand ${slot}`, graph: myGraph });
await item(p1.entry).waitFor({ timeout: 10_000 }).catch(() => {});
const card = item(p1.entry);
const announcedProposal = await said(/claude proposes: Show the bridges/);
const pendingButtons = await card.locator(".hx-actions button").allInnerTexts();
check(
  announcedProposal && (await card.getAttribute("class"))?.includes("state-pending") === true && JSON.stringify(pendingButtons) === JSON.stringify(["Preview", "Apply", "Dismiss"]) && /claude proposes/.test(await card.innerText().then(flat)),
  "a proposal: announced, dashed, claude proposes, with Preview, Apply and Dismiss",
  `${await live()} ${JSON.stringify(pendingButtons)}`,
);
if (shots) await card.screenshot({ path: join(shots, "record-proposal-pending-dark.png") });
await card.locator(".hx-act", { hasText: "Preview" }).click();
const previewing = await page.waitForFunction((id) => (window as any).ursaConsole.paired.proposals.get(id)?.state === "previewing", p1.id, { timeout: 10_000 }).then(() => true, () => false);
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"] .hx-delta`), p1.entry, { timeout: 5_000 }).catch(() => {});
const delta = await card.locator(".hx-delta").innerText().then(flat).catch(() => "");
check(previewing && /previewing in canvas/.test(await card.innerText().then(flat)) && /^\+\d+ nodes · \+\d+ edges · ghosted$/.test(delta), "Preview: previewing in canvas, with what it adds", delta);
if (shots) await card.screenshot({ path: join(shots, "record-proposal-previewing-dark.png") });
await page.keyboard.press("Escape");
const ended2 = await page.waitForFunction((id) => (window as any).ursaConsole.paired.proposals.get(id)?.state === "pending", p1.id, { timeout: 5_000 }).then(() => true, () => false);
check(ended2, "Esc ends the preview");
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-pending"), p1.entry, { timeout: 5_000 }).catch(() => {});
await card.locator(".hx-act", { hasText: "Dismiss" }).click();
const declined = await page.waitForFunction((id) => (window as any).ursaConsole.paired.proposals.get(id)?.state === "declined", p1.id, { timeout: 5_000 }).then(() => true, () => false);
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-declined"), p1.entry, { timeout: 5_000 }).catch(() => {});
check(declined && (await card.locator(".hx-struck").count()) === 1 && (await card.locator("button", { hasText: "Undo" }).count()) === 1, "Dismiss declines it: struck through, with Undo");
const declinedScript = await page.evaluate(() => (window as any).ursaConsole.record.script().script);
await card.locator("button", { hasText: "Undo" }).click();
const restored = await page.waitForFunction((id) => (window as any).ursaConsole.paired.proposals.get(id)?.state === "pending", p1.id, { timeout: 5_000 }).then(() => true, () => false);
check(restored, "Undo restores it (proposal.restore)");

// The human changes the graph while it is previewed: it still applies, so it
// waits on the graph as it is now, and its preview is another.
// (As typed in the Console: the drawing on the page takes the step too.)
const explore = (command: string) => page.evaluate((c) => (window as any).ursaConsole.results.command(c).then(() => "ok", (e: any) => String(e?.message ?? e)), command);
const proposalNow = () => page.evaluate((id) => (window as any).ursaConsole.paired.proposals.get(id), p1.id) as Promise<any>;
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-pending"), p1.entry, { timeout: 5_000 }).catch(() => {});
await card.locator(".hx-act", { hasText: "Preview" }).click();
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"] .hx-delta`), p1.entry, { timeout: 10_000 }).catch(() => {});
const versionBefore = (await proposalNow()).version;
const others = await page.evaluate(async ([g, not]) => {
  const { counts } = await (window as any).ursaConsole.session.client.call("graph.notShown", { graph: g });
  return Array.from(counts as Uint32Array).flatMap((n, i) => (i > 0 && i !== not && n > 0 ? [i] : []));
}, [myGraph, slot] as const);
const expanded = await explore(`.expand ${others[0]}`);
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-pending"), p1.entry, { timeout: 5_000 }).catch(() => {});
const rebased = await proposalNow();
const bannerGone = await page.evaluate(() => (window as any).ursaConsole.results.overlay().banner === null);
check(expanded === "ok" && rebased.state === "pending" && rebased.version > versionBefore && bannerGone && (await card.locator(".hx-delta").count()) === 0, "a step that leaves it applying: pending on the graph as it is now, its preview over", `${expanded} ${JSON.stringify(rebased)} ${bannerGone}`);
await card.locator(".hx-act", { hasText: "Preview" }).click();
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"] .hx-delta`), p1.entry, { timeout: 10_000 }).catch(() => {});
const delta2 = await card.locator(".hx-delta").innerText().then(flat).catch(() => "");
const fresh = await page.evaluate((id) => (window as any).ursaConsole.session.client.call("proposal.preview", { id }).then((r: any) => ({ nodes: r.nodes, edges: r.edges })), p1.id);
check(delta2.startsWith(`+${fresh.nodes} nodes · +${fresh.edges} edges`) && delta2 !== delta, "previewed again, it says what it adds to the graph as it is now", `${delta} → ${delta2}, ${JSON.stringify(fresh)}`);

// Stale: the human takes the step first.
const hidden = await explore(`.expand ${slot}`);
const stale = await page.waitForFunction((id) => (window as any).ursaConsole.paired.proposals.get(id)?.state === "stale", p1.id, { timeout: 5_000 }).then(() => true, () => false);
await page.waitForFunction((id) => document.querySelector(`#history .hx-item[data-id="${id}"]`)?.classList.contains("state-stale"), p1.entry, { timeout: 5_000 }).catch(() => {});
check(stale && hidden === "ok" && /Out of date · the graph changed/.test(await card.innerText().then(flat)) && (await card.locator(".hx-act", { hasText: "Ask claude to redo" }).count()) === 1, "once it no longer applies (the human took the step), it is out of date, with Ask claude to redo", `${hidden} ${await card.innerText().then(flat)}`);
if (shots) await card.screenshot({ path: join(shots, "record-proposal-stale-dark.png") });
await card.locator(".hx-act", { hasText: "Ask claude to redo" }).click();
const redo = await until((es, id) => es.some((e) => e.op === "note" && e.note?.anchor?.proposal === id && /redo this/.test(e.note.text)), p1.id);
check(redo, "Ask claude to redo posts a note anchored to the proposal");

// A fresh one, applied: its step credits both.
await explore(".undo");
const p2 = await claude.ok("proposal.post", { summary: SUMMARY, command: `.expand ${slot}`, graph: myGraph });
await item(p2.entry).waitFor({ timeout: 10_000 }).catch(() => {});
const later = await claude.ok("note.post", { text: "Take your time." });
await item(later.id).waitFor({ timeout: 10_000 }).catch(() => {});
await item(p2.entry).locator(".hx-act", { hasText: "Apply" }).click();
const applied = await until((es, id) => es.some((e) => e.proposed?.id === id && e.state === "done"), p2.id);
const step = (await entries()).find((e) => e.proposed?.id === p2.id);
await page.waitForTimeout(200);
const stepRow = step ? await item(step.id).locator(":scope > .hx-row").innerText().then(flat) : "";
check(
  applied && step.client?.id === (await page.evaluate(() => (window as any).ursaConsole.paired.me.id)) && step.proposed.client?.name === "claude" && new RegExp(`^\\.expand ${slot}\\s*\\nclaude proposed · you applied · \\d\\d:\\d\\d`, "m").test(stepRow),
  "Apply runs it as the human: its entry credits both (claude proposed · you applied)",
  JSON.stringify(stepRow),
);
const proposedColour = step ? await item(step.id).locator(".hx-meta .hx-client").first().evaluate((s) => getComputedStyle(s).color) : "";
const youColour = step ? await item(step.id).locator(".hx-meta .hx-client").nth(1).evaluate((s) => getComputedStyle(s).color) : "";
check(proposedColour !== youColour && youColour === violet, "claude in mint, you in violet", `${proposedColour} ${youColour}`);
check((await item(p2.entry).count()) === 0, "the applied proposal's card gives way to its step");
const after = step ? await item(step.id).evaluate((li) => [li.parentElement!.className, (li.nextElementSibling as HTMLElement | null)?.dataset.id]) : [];
check(after[0] === "hx-list" && after[1] === String(later.id), "which stands where the card was, before what came after it", JSON.stringify(after));

// ---------------------------------------------------------------- the composer's commands, and a press while the list changes

const line = page.locator("#history .hx-input");
await line.fill(".tables");
await line.press("Enter");
const out = page.locator("#history .hx-printed");
await out.waitFor({ timeout: 10_000 }).catch(() => {});
check((await out.count()) === 1 && /members/.test(await out.innerText()), "a dot-command shows what it printed under its entry", (await out.count()) ? (await out.innerText()).slice(0, 80) : "nothing");
await line.fill(".expand");
await line.press("Enter");
await page.locator("#history .hx-problem").waitFor({ timeout: 10_000 }).catch(() => {});
check((await page.locator("#history .hx-problem").innerText()).length > 5 && (await line.inputValue()) === ".expand", "one that cannot run says why, and stays in the composer", await page.locator("#history .hx-problem").innerText());
await line.fill("");
const tabsNow = await page.evaluate(() => (window as any).ursaConsole.results.tabs().length);
await line.fill(".graph karate");
await line.press("Enter");
const drew = await page.waitForFunction((n) => (window as any).ursaConsole.results.tabs().length === n + 1 && (window as any).ursaConsole.results.drawn()?.kind === "graph", tabsNow, { timeout: 20_000 }).then(() => true, () => false);
check(drew, ".graph draws a graph tab");
const redrawn = await page.evaluate(() => (window as any).ursaConsole.results.drawn()?.graphTab as string);
// Entries come while a button is pressed: it is still there for the release.
const p4 = await claude.ok("proposal.post", { summary: "Hide member 5", command: ".hide 5", graph: redrawn });
const dismiss = item(p4.entry).locator(".hx-act", { hasText: "Dismiss" });
await dismiss.scrollIntoViewIfNeeded();
await dismiss.hover();
await page.mouse.down();
await claude.ok("note.post", { text: "Another thing came up." });
await page.waitForTimeout(250);
await page.mouse.up();
const declinedNow = await page.waitForFunction((id) => (window as any).ursaConsole.paired.proposals.get(id)?.state === "declined", p4.id, { timeout: 5_000 }).then(() => true, () => false);
const shownLate = await page.locator("#history .hx-note", { hasText: "Another thing came up." }).waitFor({ timeout: 5_000 }).then(() => true, () => false);
check(declinedNow && shownLate, "a press counts though an entry came during it, and the entry shows after it", `${declinedNow} ${shownLate}`);

// ---------------------------------------------------------------- Copy as SQL

await page.locator("#history .hx-copy").click();
const clip = await page.evaluate(() => navigator.clipboard.readText()).catch((e) => `(clipboard: ${e})`);
const { script, commands } = await page.evaluate(() => (window as any).ursaConsole.record.script());
check(clip === script, "Copy as SQL copies the script", clip.slice(0, 200));
check(
  commands.includes(`-- finding: ${CLAIM}`) && commands.includes(`.expand ${slot}`) && !commands.some((c: string) => /Why are these|redo this|dead end/.test(c)),
  "the script: the kept finding as a comment, the applied step, and no note or dismissed finding",
  JSON.stringify(commands),
);
check(!/dead end/.test(dismissedScript) && !declinedScript.includes(`.expand ${slot}`), "a dismissed finding and a declined proposal are left out", `${JSON.stringify(dismissedScript.slice(-200))}`);
console.log(script);

// ---------------------------------------------------------------- the keyboard

await page.locator("#history .hx-row").first().focus();
await page.keyboard.press("End");
const last = await page.evaluate(() => {
  const rows = [...document.querySelectorAll("#history .hx-row")];
  return rows.indexOf(document.activeElement!) === rows.length - 1;
});
const kept2 = item(draftEntry).locator(":scope > .hx-row");
await kept2.focus();
await page.keyboard.press("ArrowDown");
await page.keyboard.press("ArrowUp");
const back = await page.evaluate((id) => document.activeElement?.closest(".hx-item")?.getAttribute("data-id") === String(id), draftEntry);
// Tab from a card's row reaches its buttons.
await item(other.entry).locator(":scope > .hx-row").focus();
await page.keyboard.press("Tab");
const tabbed = await page.evaluate(() => document.activeElement?.textContent);
check(last && back && tabbed === "Open →", "the keyboard: End, Up and Down across cards, and Tab to a card's buttons", `${last} ${back} ${tabbed}`);

// ---------------------------------------------------------------- screenshots

if (shots) {
  mkdirSync(shots, { recursive: true });
  // A pending proposal to show, and the selection the composer offers.
  const p3 = await claude.ok("proposal.post", { summary: "Hide the members outside both factions", command: ".hide 2", graph: redrawn });
  await item(p3.entry).waitFor({ timeout: 10_000 }).catch(() => {});
  await page.evaluate((g) => (window as any).ursaConsole.paired.select(g, [3]), redrawn);
  // A long query of the agent's, running in the shots (after the selection: requests wait their turn).
  const busy = claude.call("query", { sql: FOREVER });
  await page.waitForTimeout(600);
  await page.locator("#history .hx-input").fill("");
  await page.evaluate(() => (document.activeElement as HTMLElement)?.blur?.());
  for (const [w, h] of [
    [1440, 900],
    [900, 900],
  ]) {
    await page.setViewportSize({ width: w, height: h });
    // Under 1024px the right column is a drawer: open it.
    await page.waitForTimeout(300);
    if (await page.locator("#right").isHidden()) await page.click("#toggle-right");
    for (const theme of ["dark", "light"] as const) {
      await page.evaluate((t) => (document.documentElement.dataset.theme = t), theme);
      await page.waitForTimeout(400);
      await page.evaluate(() => {
        const s = document.querySelector("#history .hx-scroll")!;
        s.scrollTop = s.scrollHeight;
      });
      await page.screenshot({ path: join(shots, `record-${theme}-${w}x${h}.png`) });
      if (await page.locator("#right").isVisible()) await page.locator("#right").screenshot({ path: join(shots, `record-panel-${theme}-${w}.png`) });
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.evaluate(() => (window as any).ursaConsole.paired.stop((window as any).ursaConsole.paired.agents[0].id));
  await Promise.race([busy, Bun.sleep(10_000)]);
}

claude.close();
check(errors.length === 0, "no page errors", errors.join(" | "));
await browser.close();
if (failures.length) {
  console.log(`\n${failures.length} failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("\nall Record checks passed");
process.exit(0);
