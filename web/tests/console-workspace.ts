// End-to-end test of the console's paired workspace (C4, design/console.md
// §4.8: a human and an agent in one session; URSA-97's page side, URSA-94's
// preview) over `ursa serve`, in headless Chromium. The agent is a second
// client of the shared session, joined from the test with scripts/agent.ts
// (joinSession, as `{name: "Claude", kind: "agent"}`), which it drives as an
// agent would. tests/console-paired.ts checks the protocol side.
//
//   bun tests/console-workspace.ts [port] [ursa binary] [screenshot dir]
//   bun run test:console-workspace -- 9151
//
// It starts `ursa serve` on a root of its own (data/ with the karate club's
// Parquet files from web/.data) with this checkout's pages (`bun run build`
// first; the binary as tests/console.ts finds it), and checks:
//
// - a result's drawing is a graph tab of its own (`graph.open {result, new:
//   true}`), with your violet dot; leaving it and coming back puts it back as
//   it was (positions and camera), with no graph.open;
// - with an agent in the session: the header's chip ("Claude", "idle"), your
//   disc, and "Connected · 2 in this session";
// - the agent's graph tab is a tab here, with a mint dot and its title and
//   node count, unread until shown;
// - the agent exploring its own tab changes nothing of yours (positions and
//   camera unchanged, no Update bar) and marks its tab unread; on its tab,
//   shown, the bar "Claude changed this graph · Update" waits, the drawing
//   unchanged, until Update draws the change;
// - the chip says what the agent runs ("running … · 1.2 s"), and its Cancel
//   stops it (its query is cancelled; the session's presence still says it
//   runs until its next request, which is noted, not failed); Pause holds the
//   agent's requests and Resume runs them;
// - the agent's selection on your tab is drawn as halos, with "Claude is
//   looking at 3" and the legend; your selection reaches the session;
// - a proposal previewed (results.previewProposal) shows its tab, draws its
//   ghosts with the banner, and changes nothing; Esc leaves it; Apply runs
//   it, and the drawing grows; a `.graph` proposal is previewed in a tab of
//   its own, and applied as a new graph tab;
// - opening a ninth graph tab closes the least recently used one, and its
//   tab here says so;
// - no page errors.
//
// With a screenshot dir: paired-{workspace,preview}-{light,dark}-{1440x900,900x900}.png.
import { chromium, type Page } from "playwright";
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cargoTargetDir, DATA_DIR, WEB } from "../scripts/common";
import { brief, joinSession } from "../scripts/agent";

const port = Number(Bun.argv[2] ?? 9151);
const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
const shots = Bun.argv[4];
const failures: string[] = [];
const check = (ok: boolean, label: string, detail = "") => {
  detail = detail.replace(/\s+/g, " ");
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(`${label}${detail ? `: ${detail}` : ""}`);
};

// ---------------------------------------------------------------- the server

const root = realpathSync(mkdtempSync(join(tmpdir(), "ursa-workspace-")));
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
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
const errors: string[] = [];
const page = await context.newPage();
page.on("pageerror", (e) => errors.push(`page error: ${e.message}`));
page.on("console", (m) => {
  if (m.type() === "error" && !/WebSocket|Failed to load resource/.test(m.text())) errors.push(`console error: ${m.text()}`);
});
await page.addInitScript(() => {
  try {
    if (!sessionStorage.getItem("paired-test")) {
      sessionStorage.setItem("paired-test", "1");
      localStorage.setItem("ursa-console-layout", JSON.stringify({ right: 340, rows: { main: 0.2, right: 0.5 } }));
      localStorage.setItem("ursa-theme", "dark");
    }
  } catch {}
});
await page.goto(link!);
await page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected", null, { timeout: 30_000 });

/** Wait for `fn(arg)` to hold in the page; whether it did. */
const until = <A>(fn: (arg: A) => unknown, arg?: A, timeout = 20_000) =>
  page.waitForFunction(fn as any, arg, { timeout, polling: 50 }).then(
    () => true,
    () => false,
  );
const ev = <T, A = undefined>(fn: (arg: A) => T | Promise<T>, arg?: A): Promise<T> => page.evaluate(fn as any, arg);
const run = (sql: string) => ev((sql) => (window as any).ursaConsole.run(sql).then((r: any) => ({ id: r.tab?.id ?? null, error: r.error?.message ?? null })), sql);
/** The tabs, as a test sees them. */
const tabs = (): Promise<any[]> =>
  ev(() =>
    (window as any).ursaConsole.results.tabs().map((t: any) => ({
      id: t.id,
      kind: t.kind,
      graph: t.graphTab,
      label: t.label,
      count: t.button.querySelector(".rs-tab-count")?.textContent,
      owner: t.button.querySelector(".rs-tab-owner")?.dataset.owner,
      unread: t.unread,
      behind: t.behind,
      selected: t.button.getAttribute("aria-selected") === "true",
    })),
  );
const info = () => ev(() => (window as any).ursaConsole.results.pane()?.view()?.info() ?? null);
const overlay = () => ev(() => (window as any).ursaConsole.results.overlay());
/** The drawing's positions and camera, rounded: what the user sees of it. */
const look = () =>
  ev(() => {
    const s = (window as any).ursaConsole.results.pane().snapshotState();
    return { nodes: s.nodes, pos: Array.from(s.positions as Float32Array, (v) => Math.round(v * 100)).join(), cam: Array.from(s.camera as Float32Array, (v) => Math.round(v * 100)).join() };
  });
/** Wait until the layout is done and drawn, and the camera still. */
async function settled() {
  const ok = await until(() => {
    const i = (window as any).ursaConsole.results.pane()?.view()?.info();
    return i && i.frames > 0 && i.layoutDone && !i.pending && !i.fitting;
  }, undefined, 60_000);
  if (!ok) console.log("     (the layout did not settle in 60 s)");
  await ev(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
}
/** The graph.open requests this page sent, counted (the session's requests are wrapped). */
await ev(() => {
  const session = (window as any).ursaConsole.session;
  (window as any).opens = [];
  const wrap = (client: any) => {
    const call = client.call.bind(client);
    client.call = (op: string, args: any, parts: any) => {
      if (op === "graph.open") (window as any).opens.push(args);
      return call(op, args, parts);
    };
  };
  wrap(session.client);
});
const opens = () => ev(() => (window as any).opens.length as number);

async function screenshot(name: string) {
  if (!shots) return;
  mkdirSync(shots, { recursive: true });
  await page.mouse.move(700, 120);
  for (const [w, h] of [
    [1440, 900],
    [900, 900],
  ]) {
    await page.setViewportSize({ width: w, height: h });
    for (const theme of ["dark", "light"] as const) {
      await ev((t) => (document.documentElement.dataset.theme = t), theme);
      await ev(() => (document.activeElement as HTMLElement)?.blur?.());
      await page.waitForTimeout(200);
      await ev(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
      await page.screenshot({ path: join(shots, `paired-${name}-${theme}-${w}x${h}.png`) });
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await ev(() => (document.documentElement.dataset.theme = "dark"));
  await ev(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
}

// ---------------------------------------------------------------- graph tabs, alone

for (const sql of [
  "CREATE VIEW members AS SELECT * FROM 'data/karate_nodes.parquet'",
  "CREATE VIEW ties AS SELECT * FROM 'data/karate_edges.parquet'",
  "CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id))",
])
  await run(sql);
const hop = await run("SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both')");
await ev((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), hop.id);
check(await until(() => (window as any).ursaConsole.results.pane()?.view()?.info()?.nodes > 0, undefined, 60_000), "the hop result's Graph view draws");
await until(() => (window as any).ursaConsole.results.pane()?.view()?.info()?.notShownKnown === true, undefined, 30_000);
await settled();
let all = await tabs();
const mineTab = all.find((t) => t.id === hop.id);
const firstOpen = await ev(() => (window as any).opens[0]);
check(
  /^g\d+$/.test(mineTab?.graph ?? "") && firstOpen?.new === true && firstOpen?.result === hop.id && mineTab.owner === "you",
  "a result's drawing opens a graph tab of its own (graph.open {result, new: true}), with your dot",
  JSON.stringify({ tab: mineTab, open: firstOpen }),
);
const gA = mineTab.graph as string;
const listed = await ev((g) => (window as any).ursaConsole.paired.graph(g), gA);
check(listed?.owner?.kind === "human", "the session lists it, as yours", JSON.stringify(listed));

const pr = await run("SELECT * FROM pagerank(karate)");
await ev((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), pr.id);
await until((id) => (window as any).ursaConsole.results.drawn()?.id === id && (window as any).ursaConsole.results.pane()?.view()?.info()?.nodes === 34, pr.id, 60_000);
all = await tabs();
const gB = all.find((t) => t.id === pr.id)?.graph;
check(Boolean(gB) && gB !== gA, "a second result's drawing is a second graph tab", `${gA} ${gB}`);
// Back to the first: put back as it was.
const opensBefore = await opens();
await ev((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), hop.id);
await until((id) => (window as any).ursaConsole.results.drawn()?.id === id && (window as any).ursaConsole.results.pane()?.isOpen(), hop.id, 30_000);
await settled();
const lookA = await look();
// Once more round, to compare with what was kept.
await ev((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), pr.id);
await until((id) => (window as any).ursaConsole.results.drawn()?.id === id, pr.id, 30_000);
await settled();
await ev((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), hop.id);
await until((id) => (window as any).ursaConsole.results.drawn()?.id === id && (window as any).ursaConsole.results.pane()?.isOpen(), hop.id, 30_000);
await settled();
const lookA2 = await look();
check(
  (await opens()) === opensBefore && lookA.pos === lookA2.pos && lookA.cam === lookA2.cam,
  "switching tabs puts each drawing back as it was left (positions, camera), with no graph.open",
  `opens ${opensBefore} → ${await opens()}; same positions ${lookA.pos === lookA2.pos}, camera ${lookA.cam === lookA2.cam}`,
);
check(!(await ev(() => !document.getElementById("presence")!.hidden)), "with no agent, no presence chip");

// ---------------------------------------------------------------- an agent joins

const { session: agent, me: agentMe } = await joinSession(link!, { name: "Claude", kind: "agent" });
const agentId = agentMe.id;
/** Wait for `fn()` to hold here (in the test); whether it did. */
async function waitHere(fn: () => unknown, timeout = 15_000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    if (await fn()) return true;
    await Bun.sleep(50);
  }
  return false;
}
const chip = () => ev(() => (window as any).ursaConsole.presence.state());
check(await until(() => (window as any).ursaConsole.presence.state().shown), "an agent joining shows the presence chip");
let c = await chip();
check(c.agents.length === 1 && c.agents[0].name === "Claude" && c.agents[0].text === "idle" && c.pause === "Pause" && c.you === "Y", "the chip: Claude, idle, Pause, and your disc (You → Y)", JSON.stringify(c));
check(await until(() => document.getElementById("connection")!.textContent === "Connected · 2 in this session"), "the status bar: Connected · 2 in this session", await ev(() => document.getElementById("connection")!.textContent));

// Its own graph tab.
const agentCall = (op: string, args: any): Promise<{ ok: boolean; r?: any; kind?: string; message?: string }> =>
  agent.call(op, args).then(
    (r: any) => ({ ok: true, r }),
    (e: any) => ({ ok: false, kind: e.kind, message: e.message }),
  );
const opened = await agentCall("graph.open", { text: "karate", new: true, title: "betweenness" });
const gC = opened.r?.graph;
check(opened.ok && Boolean(gC), "the agent opens a graph tab of its own", brief(opened));
check(await until((g) => (window as any).ursaConsole.results.tabs().some((t: any) => t.graphTab === g), gC), "its tab appears here");
all = await tabs();
let agentTab = all.find((t) => t.graph === gC);
check(agentTab?.kind === "graph" && agentTab.owner === "agent" && agentTab.label === "betweenness" && agentTab.count === "34" && agentTab.unread && !agentTab.selected, "with a mint dot, its title and node count, unread, not shown", JSON.stringify(agentTab));

// The agent explores its own tab: yours does not change.
const before = await look();
const versionBefore = await ev((g) => (window as any).ursaConsole.paired.graph(g).version, gC);
const hid = await agentCall("graph.explore", { graph: gC, command: ".hide 0" });
await until(([g, v]) => (window as any).ursaConsole.paired.graph(g)?.version > v, [gC, versionBefore] as const);
await page.waitForTimeout(300);
const after = await look();
let o = await overlay();
check(hid.ok && before.pos === after.pos && before.cam === after.cam && after.nodes === before.nodes && o.behind === null, "the agent exploring its own tab changes nothing of yours: positions and camera the same, no Update bar", `${brief(hid)} same ${before.pos === after.pos} ${before.cam === after.cam} bar ${o.behind}`);
const refused = await agentCall("graph.explore", { graph: gA, command: ".hide 1" });
check(!refused.ok && refused.kind === "forbidden", "an agent exploring your tab is refused (forbidden)", JSON.stringify(refused));

// Its tab shown: drawn as it is now (version 2: 33 nodes); then changed
// again, it waits. (The view's own count is of its slots, hidden ones too,
// on a fresh drawing: the version drawn says which drawing it is.)
/** The version of the agent's tab drawn here, and the session's. */
const versions = () => ev((g) => ({ drawn: (window as any).ursaConsole.results.drawn()?.version, session: (window as any).ursaConsole.paired.graph(g)?.version }), gC);
await ev((g) => (window as any).ursaConsole.results.showGraph(g), gC);
await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), gC, 30_000);
await settled();
all = await tabs();
agentTab = all.find((t) => t.graph === gC);
let v = await versions();
check(agentTab.selected && !agentTab.unread && agentTab.count === "33" && v.drawn === 2 && v.session === 2, "showing the agent's tab draws it as it is (version 2, 33 nodes), and it is read", JSON.stringify({ agentTab, v }));
const shownBefore = await look();
await agentCall("graph.explore", { graph: gC, command: ".hide 1" });
const barShown = await until(() => (window as any).ursaConsole.results.overlay().behind !== null, undefined, 10_000);
o = await overlay();
const shownAfter = await look();
v = await versions();
check(barShown && /Claude changed this graph.*Update/.test(o.behind ?? "") && shownAfter.pos === shownBefore.pos && shownAfter.cam === shownBefore.cam && v.drawn === 2 && v.session === 3, "changed while shown: \"Claude changed this graph · Update\", and the drawing waits (version 2 drawn, 3 in the session)", `${o.behind} ${JSON.stringify(v)} same ${shownAfter.pos === shownBefore.pos}`);
await screenshot("update");
// Only on that tab.
await ev((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), hop.id);
await until((id) => (window as any).ursaConsole.results.drawn()?.id === id && (window as any).ursaConsole.results.pane()?.isOpen(), hop.id, 30_000);
check((await overlay()).behind === null, "your tab has no Update bar", JSON.stringify(await overlay()));
await ev((g) => (window as any).ursaConsole.results.showGraph(g), gC);
await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), gC, 30_000);
check((await overlay()).behind !== null && (await versions()).drawn === 2 && (await look()).pos === shownBefore.pos, "back on the agent's tab, the bar still waits, the drawing as it was left", JSON.stringify(await overlay()));
await page.locator(".rs-behind button", { hasText: "Update" }).click();
check(await until(() => (window as any).ursaConsole.results.drawn()?.version === 3 && (window as any).ursaConsole.results.overlay().behind === null, undefined, 30_000), "Update draws the change (version 3), and the bar goes", JSON.stringify({ o: await overlay(), v: await versions() }));

// ---------------------------------------------------------------- running, Cancel, Pause

let longDone: string | null = null;
agent.call("query", { sql: "SELECT sum(value) AS s FROM range(0, 100000000000)" }).then(
  () => (longDone = "done"),
  (e: any) => (longDone = e.kind),
);
check(await until(() => (window as any).ursaConsole.presence.state().agents[0]?.state === "running"), "the chip says the agent runs a query", JSON.stringify(await chip()));
await page.waitForTimeout(1200);
c = await chip();
check(/^running /.test(c.agents[0].text) && /^· \d+\.\d s$/.test(c.agents[0].time ?? "") && parseFloat(c.agents[0].time.slice(2)) >= 1 && c.agents[0].cancel, "\"running …\" with its time ticking, and Cancel", JSON.stringify(c.agents[0]));
await screenshot("running");
await page.locator(".presence-cancel").click();
const stopped = await waitHere(() => (longDone as string | null) === "cancelled");
check(stopped, "Cancel stops what the agent runs (cancel {client}): its query is cancelled", String(longDone));
// The session's presence keeps a cancelled request's `doing` (ursa-server:
// cancel {client} drops the step before it ends): said, not failed, here.
if (!(await until(() => (window as any).ursaConsole.presence.state().agents[0]?.text === "idle", undefined, 3_000)))
  console.log(`     (note: the session still says the agent runs: ${JSON.stringify((await chip()).agents[0])})`);

await page.locator(".presence-pause").click();
check(await until(() => (window as any).ursaConsole.presence.state().pause === "Resume" && (window as any).ursaConsole.presence.state().agents[0]?.text === "paused"), "Pause: the chip says paused, and the button Resume", JSON.stringify(await chip()));
let held: string | null = null;
agent.call("query", { sql: "SELECT 1 AS one" }).then(() => (held = "ran"));
await page.waitForTimeout(600);
const heldWhilePaused = held;
await page.locator(".presence-pause").click();
// The agent hears its reply on its own connection: the page's presence may come after it.
check(heldWhilePaused === null && (await waitHere(() => held === "ran")) && (await until(() => (window as any).ursaConsole.presence.state().pause === "Pause")), "the agent's query waits while paused, and runs on Resume", `${heldWhilePaused} ${JSON.stringify(await chip())}`);

// ---------------------------------------------------------------- halos

await ev((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), hop.id);
await until((id) => (window as any).ursaConsole.results.drawn()?.id === id && (window as any).ursaConsole.results.pane()?.isOpen(), hop.id, 30_000);
await settled();
await agentCall("selection.set", { graph: gA, nodes: [0, 1, 2] });
const haloed = await until(() => (window as any).ursaConsole.results.pane()?.otherSelectionBox()?.count === 3 && (window as any).ursaConsole.results.overlay().looking !== null, undefined, 10_000);
o = await overlay();
check(haloed && o.looking === "Claude is looking at 3" && /Claude(.s| is looking at 3)/.test(o.legend ?? ""), "the agent's selection: halos on 3 nodes, \"Claude is looking at 3\", and the legend", JSON.stringify(o));
// The label is beside nodes that are together, clear of the legend, and it
// follows the drawing; for nodes far apart the legend says it instead.
const labelled = (count: number) =>
  until((count) => {
    const { results } = (window as any).ursaConsole;
    const box = results.pane().otherSelectionBox();
    const label = document.querySelector(".rs-looking") as HTMLElement;
    const legend = document.querySelector(".rs-legend")?.textContent ?? "";
    if (box?.count !== count) return false;
    const stage = document.querySelector("#results-graph-stage")!.getBoundingClientRect();
    const r = label.getBoundingClientRect();
    if (box.width > 180 || box.height > 180) return label.hidden && legend.includes(`is looking at ${count}`);
    const [x, y] = [r.left - stage.left, r.top - stage.top];
    const apart = x >= box.right || x + r.width <= box.left || y >= box.bottom || y + r.height <= box.top;
    return !label.hidden && !legend.includes("is looking at") && apart && Math.abs(x + r.width / 2 - box.x) < r.width + box.width && Math.abs(y - box.y) < 60 + box.height;
  }, count, 10_000);
const where = () => ev(() => JSON.stringify([(window as any).ursaConsole.results.pane().otherSelectionBox(), (document.querySelector(".rs-looking") as HTMLElement).hidden, (window as any).ursaConsole.results.overlay()]));
check(await labelled(3), "the label is beside the selection, or in the legend where its nodes are far apart", await where());
await agentCall("selection.set", { graph: gA, nodes: [2] });
check(await labelled(1), "the label sits beside a single node", await where());
await agentCall("selection.set", { graph: gA, nodes: [0, 1, 2] });
await labelled(3);
// Your selection reaches the session.
const target = (await ev(() => (window as any).ursaConsole.results.pane().view().expandable(5)))[0];
const canvas = page.locator("#results-graph-stage canvas");
const cbox = (await canvas.boundingBox())!;
await page.mouse.click(cbox.x + target.x, cbox.y + target.y);
const mineSent = await waitHere(async () => {
  const r: any = await agent.call("selections", { graph: gA });
  return r.selections.some((s: any) => (s.client?.id ?? s.client) !== agentId && s.nodes.length === 1);
}, 10_000);
o = await overlay();
check(mineSent && /Your selection/.test(o.legend ?? ""), "your selection goes to the session (selection.set), and the legend says it", JSON.stringify(o));
await screenshot("workspace");

// ---------------------------------------------------------------- a proposal

await page.keyboard.press("Escape"); // clear your selection
const key = target.id;
await ev((g) => (window as any).ursaConsole.results.showGraph(g), gC);
const posted = await agentCall("proposal.post", { summary: `Add ${key}'s neighbours`, command: `.expand ${key}`, graph: gA });
check(posted.ok, "the agent posts a proposal on your tab", JSON.stringify(posted));
const pid = posted.r?.id;
await until((id) => (window as any).ursaConsole.paired.proposals.has(id), pid);
await until((id) => (window as any).ursaConsole.results.drawn()?.graphTab === id, gC, 20_000);
await ev(() => {
  (window as any).previews = [];
  (window as any).ursaConsole.results.on("preview", (p: any) => (window as any).previews.push(p?.id ?? null));
});
const counts = await ev((id) => (window as any).ursaConsole.results.previewProposal((window as any).ursaConsole.paired.proposals.get(id)), pid);
await page.waitForTimeout(150);
const lookP = await look();
o = await overlay();
const ghosts = await ev(() => (window as any).ursaConsole.results.pane().previewCounts());
const shownTab = (await tabs()).find((t) => t.selected);
check(shownTab?.id === hop.id && counts.nodes > 0, "previewing shows the proposal's tab, and resolves its counts", JSON.stringify({ shownTab, counts }));
check(ghosts?.nodes === counts.nodes && new RegExp(`Previewing Claude's proposal · \\+${counts.nodes} nodes? · nothing applied yet`).test(o.banner ?? "") && /Proposed, not applied/.test(o.legend ?? ""), "its ghosts are drawn, with the banner and the legend", JSON.stringify({ ghosts, o }));
check(lookP.nodes === 17 && (await ev((id) => (window as any).ursaConsole.paired.proposals.get(id).state, pid)) === "previewing", "nothing is applied: the drawing has its 17 nodes; the proposal is previewing", `${lookP.nodes}`);
await screenshot("preview");
await page.locator("body").press("Escape");
check(
  (await until(() => (window as any).ursaConsole.results.overlay().banner === null)) &&
    (await ev(() => (window as any).ursaConsole.results.pane().previewCounts())) === null &&
    (await until((id) => (window as any).ursaConsole.paired.proposals.get(id).state === "pending", pid)) &&
    (await look()).pos === lookP.pos,
  "Esc leaves the preview: no ghosts, no banner, the drawing as it was, the proposal pending",
  JSON.stringify(await overlay()),
);
await ev((id) => (window as any).ursaConsole.results.previewProposal((window as any).ursaConsole.paired.proposals.get(id)), pid);
await page.locator(".rs-preview button", { hasText: "Apply" }).click();
const applied = await until(([id, n]: any) => (window as any).ursaConsole.paired.proposals.get(id).state === "applied" && (window as any).ursaConsole.results.pane().view().info().nodes === 17 + n, [pid, counts.nodes] as const, 20_000);
o = await overlay();
check(applied && o.banner === null && o.behind === null, "Apply runs it: the drawing grows by its nodes, the banner goes, and no Update bar (you chose it)", JSON.stringify({ o, nodes: (await info()).nodes }));
const previews = await ev(() => (window as any).previews);
check(JSON.stringify(previews) === JSON.stringify([pid, null, pid, null]), "on(\"preview\") hears each preview start and end", JSON.stringify(previews));

// A new graph, proposed.
const posted2 = await agentCall("proposal.post", { summary: "Draw the whole club", command: ".graph karate", graph: gA });
const pid2 = posted2.r?.id;
await until((id) => (window as any).ursaConsole.paired.proposals.has(id), pid2);
const c2 = await ev((id) => (window as any).ursaConsole.results.previewProposal((window as any).ursaConsole.paired.proposals.get(id)), pid2);
all = await tabs();
const temp = all.find((t) => t.selected);
check(temp?.kind === "preview" && c2.nodes === 34 && (await info()).nodes === 34 && /Previewing Claude's proposal · \+34 nodes in a new graph tab/.test((await overlay()).banner ?? ""), "a .graph proposal is previewed in a tab of its own", JSON.stringify({ temp, c2, o: await overlay() }));
await ev(() => (window as any).ursaConsole.results.exitPreview());
all = await tabs();
check(!all.some((t) => t.kind === "preview") && all.find((t) => t.selected)?.id === hop.id, "exitPreview closes it, back to the tab you were on", JSON.stringify(all.map((t) => [t.kind, t.selected])));
await ev((id) => (window as any).ursaConsole.results.previewProposal((window as any).ursaConsole.paired.proposals.get(id)), pid2);
const r2 = await ev((id) => (window as any).ursaConsole.results.applyProposal((window as any).ursaConsole.paired.proposals.get(id)).then((r: any) => r.graph), pid2);
await until(() => (window as any).ursaConsole.results.pane()?.view()?.info()?.nodes === 34, undefined, 30_000);
all = await tabs();
const made = all.find((t) => t.graph === r2);
check(Boolean(made) && made.kind === "graph" && made.owner === "you" && made.selected && !all.some((t) => t.kind === "preview"), "applied, it is a new graph tab, yours", JSON.stringify(made));

// ---------------------------------------------------------------- 8 tabs

for (let i = 0; i < 5; i++) await agentCall("graph.open", { text: "karate", new: true, title: `more ${i}` });
const closedSaid = await until((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id)?.graphTab === null && /was closed in the session/.test(document.querySelector(".rs-message")?.textContent ?? ""), pr.id, 15_000);
check(closedSaid, "a ninth graph tab closes the least recently used one, and its tab says so", await ev(() => document.querySelector(".rs-message")?.textContent ?? ""));
await ev((id) => (window as any).ursaConsole.results.tabs().find((t: any) => t.id === id).show("graph"), pr.id);
check(await until((id) => (window as any).ursaConsole.results.drawn()?.id === id && (window as any).ursaConsole.results.pane()?.view()?.info()?.nodes === 34 && /^g\d+$/.test((window as any).ursaConsole.results.drawn()?.graphTab ?? ""), pr.id, 30_000), "its result draws again, in a new graph tab");

check(errors.length === 0, "no page errors", errors.join(" | "));
agent.close();
await browser.close();
if (failures.length) {
  console.log(`\n${failures.length} failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("\nall passed");
process.exit(0);
