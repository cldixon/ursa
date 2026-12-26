// End-to-end test of the console's stage layout (web/console/stage.js,
// design/console.md §6): the graph has the page, and one panel has the two
// ways in, Ask and SQL. Over `ursa serve`, in headless Chromium, once at
// 1440x900 and once at 390x664 (a phone's, by touch). The human works in the
// page; the agent is scripts/agent.ts, running its demo
// (scripts/agent-demo.json) in the same session.
//
//   bun tests/console-stage.ts [port] [ursa binary] [screenshot dir]
//   bun run test:console-stage -- 9172
//
// It starts `ursa serve` on a root of its own (data/ with the karate club's
// Parquet files from web/.data) with this checkout's pages (`bun run build`
// first; the binary as tests/console.ts finds it), and checks, at each size:
//
// - what opens: this layout by itself under 1024px (the workspace above it),
//   its parts in place, no drawer open;
// - the canvas's share of the screen: 60% of its area at a desktop's size, 55%
//   of its height at a phone's;
// - the two tabs, by pointer and by the arrow keys;
// - a statement run from SQL is drawn and listed; rows take the stage as a
//   table; one that fails says so; a note posted from Ask lands;
// - the agent's work leaves the canvas as it was, its steps are a line each, and
//   the SQL of each shows once opened, with a Copy that copies it; a proposal's
//   too; the unread dot while Ask is out of sight;
// - the drawers (Data, Inspector, Record) open and close, one at a time, by
//   their button, by Esc and by the rail, and give the keyboard back;
// - on the phone, the sheet: closed it covers none of the canvas; half and
//   full, by its buttons and by dragging it; controls are 44px;
// - F6 goes round the regions, at a desktop's size;
// - the layout is kept across a reload, and the workspace is a press away;
// - nothing scrolls sideways at any point, and there are no page errors.
//
// With a screenshot dir, at twice the pixels: stage-<size>-*.png.
import { chromium, type Page } from "playwright";
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cargoTargetDir, DATA_DIR, WEB } from "../scripts/common";
import { joinSession, readScript, run as runScript } from "../scripts/agent";

const port = Number(Bun.argv[2] ?? 9172);
const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
const shots = Bun.argv[4];
if (shots) mkdirSync(shots, { recursive: true });
const failures: string[] = [];
const check = (ok: boolean, label: string, detail: unknown = "") => {
  const said = `${label}${detail === "" ? "" : `: ${(typeof detail === "string" ? detail : JSON.stringify(detail)).replace(/\s+/g, " ")}`}`;
  console.log(`${ok ? "ok  " : "FAIL"} ${said}`);
  if (!ok) failures.push(said);
};

/** `ursa serve` on a root of its own: a session, a Record and an agent for each size. */
async function serve(port: number) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "ursa-stage-")));
  mkdirSync(join(root, "data"), { recursive: true });
  for (const f of ["karate_nodes.parquet", "karate_edges.parquet"]) copyFileSync(join(DATA_DIR, f), join(root, "data", f));
  const server = Bun.spawn([bin, "serve", root, "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
  const stop = () => {
    server.kill();
    rmSync(root, { recursive: true, force: true });
  };
  process.on("exit", stop);
  let printed = "";
  const reader = server.stdout.getReader();
  for (;;) {
    const { value, done } = await reader.read();
    if (done) throw new Error(`ursa serve stopped:\n${printed}`);
    printed += new TextDecoder().decode(value);
    const link = printed.match(/http:\/\/127\.0\.0\.1:\d+\/\S*\?token=[A-Za-z0-9_-]+/)?.[0];
    if (link && /once the link has opened\.\n/.test(printed)) {
      reader.releaseLock();
      return { link, stop, root };
    }
  }
}

const browser = await chromium.launch();
const SETUP = `CREATE VIEW members AS SELECT * FROM 'data/karate_nodes.parquet';
CREATE VIEW ties AS SELECT * FROM 'data/karate_edges.parquet';
CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id));`;
const HOP = "SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both')";

async function drive(size: "desktop" | "phone", port: number) {
  const phone = size === "phone";
  const say = (ok: boolean, label: string, detail: unknown = "") => check(ok, `${size}: ${label}`, detail);
  const { link, stop, root } = await serve(port);
  const context = await browser.newContext({
    viewport: phone ? { width: 390, height: 664 } : { width: 1440, height: 900 },
    deviceScaleFactor: shots ? 2 : 1,
    colorScheme: "dark",
    ...(phone ? { isMobile: true, hasTouch: true } : {}),
  });
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: new URL(link).origin });
  const page: Page = await context.newPage();
  page.setDefaultTimeout(20_000);
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(`page error: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && !/WebSocket|Failed to load resource/.test(m.text()) && errors.push(`console error: ${m.text()}`));

  const ev = <T, A = undefined>(fn: (arg: A) => T | Promise<T>, arg?: A): Promise<T> => page.evaluate(fn as any, arg);
  const until = <A>(fn: (arg: A) => unknown, arg?: A, timeout = 20_000) =>
    page.waitForFunction(fn as any, arg, { timeout, polling: 50 }).then(() => true, () => false);
  const connected = () => page.waitForFunction(() => (window as any).ursaConsole?.session.state === "connected" && (window as any).ursaConsole?.paired.me, null, { timeout: 30_000 });
  const layout = () => ev(() => document.documentElement.dataset.layout);
  const seen = (selector: string) => ev((s) => (document.querySelector(s) as HTMLElement)?.checkVisibility?.() ?? false, selector);
  const stage = (): Promise<{ tab: string; sheet: string | null; drawer: string | null; unread: boolean; peek: string }> => ev(() => (window as any).ursaConsole.stage.state());
  const canvas = (): Promise<{ entry: number | null; kind: string; title: string; view: string | null; can: string[] }> => ev(() => (window as any).ursaConsole.log.state());
  const press = (selector: string) => (phone ? page.locator(selector).tap() : page.locator(selector).click());
  const frames = () => ev(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const settled = async () => {
    await until(() => {
      const i = (window as any).ursaConsole.results.pane()?.view()?.info();
      return i && i.frames > 0 && i.layoutDone && !i.pending && !i.fitting && !i.room.waits;
    }, undefined, 60_000);
    await frames();
  };
  const sideways = () => ev(() => document.documentElement.scrollWidth - innerWidth);
  const shot = async (name: string) => {
    if (!shots) return;
    await page.waitForTimeout(700);
    await page.screenshot({ path: join(shots, `stage-${size}-${name}.png`) });
  };
  /** The drawing's canvas on the screen: its box, and its share of the screen's area and height, in %. */
  const share = () =>
    ev(() => {
      const b = document.querySelector(".graph-stage canvas")!.getBoundingClientRect();
      const [w, h] = [Math.max(0, Math.min(b.right, innerWidth) - Math.max(b.left, 0)), Math.max(0, Math.min(b.bottom, innerHeight) - Math.max(b.top, 0))];
      return { width: w, height: h, area: Math.round((1000 * w * h) / (innerWidth * innerHeight)) / 10, tall: Math.round((1000 * h) / innerHeight) / 10 };
    });
  /** What the user sees of the drawing: its tab, its positions. (Not its camera: the sheet moves it.) */
  const look = () =>
    ev(() => {
      const { results } = (window as any).ursaConsole;
      const s = results.pane().snapshotState();
      return JSON.stringify({ tab: results.drawn()?.graphTab, nodes: s.nodes, pos: Array.from(s.positions as Float32Array, (v) => Math.round(v * 100)).join() });
    });
  /** Put `text` in the editor and run all of it, as a person does. */
  const runSql = async (text: string) => {
    const before = await ev(() => Math.max(0, ...(window as any).ursaConsole.record.entries().map((e: any) => e.id)));
    await page.locator("#editor .cm-content").click();
    await page.keyboard.press("Control+a");
    await page.keyboard.insertText(text);
    await press("#editor .editor-run.all");
    await until((id) => (window as any).ursaConsole.record.entries().some((e: any) => e.id > id) && !(window as any).ursaConsole.session.requests.length, before);
    await frames();
  };
  const openRail = async (button: string) => {
    if (phone) await press("#stage-menu");
    await press(button);
  };

  // ---------------------------------------------------------------- what opens

  await page.goto(link);
  await connected();
  if (phone) say((await layout()) === "stage", "a narrow window opens the stage by itself");
  else {
    say((await layout()) === "workspace", "a wide window opens the workspace, as before");
    await press("#to-stage");
    say((await layout()) === "stage", "and the header's button goes to the stage");
  }
  say(!(await stage()).drawer && !(await seen("#left")) && !(await seen("#record")) && !(await seen("#inspector-body")) && (await seen("#tab-ask")) && (await seen("#tab-sql")), "the two tabs show, and no drawer", await stage());
  say((await stage()).tab === "sql" && (await seen("#editor")) === !phone, "with no agent asked for, SQL is the tab");
  if (phone) say((await stage()).sheet === "peek" && (await page.locator(".entry-peek").innerText()) === "Write SQL" && !(await seen("#editor")), "the sheet is closed: a bar with the tabs and what to do");

  // ---------------------------------------------------------------- SQL, and the canvas's share

  if (phone) {
    await press(".entry-peek");
    say((await stage()).sheet === "half" && (await seen("#editor")), "a press on the bar opens it to half, with the editor");
  }
  await runSql(SETUP);
  await runSql(HOP);
  await settled();
  let state = await canvas();
  say(state.view === "graph" && state.title === HOP && (await seen(".graph-stage canvas")), "a statement run from SQL is drawn on the stage", state);
  const yours = page.locator("#yours .hx-row");
  say((await yours.count()) === 4 && /hop\(karate/.test(await yours.first().innerText()) && /rows · drawn as 17 nodes/.test(await yours.first().innerText()) && (await yours.first().getAttribute("aria-current")) === "true", "and listed first under the editor, marked as shown", await yours.first().innerText());
  await shot("sql");
  if (phone) {
    const half = await ev(() => document.querySelector("#right")!.getBoundingClientRect().height / innerHeight);
    say(half > 0.35 && half < 0.6, "the sheet is about half the screen", half.toFixed(2));
    // What is drawn stands above it.
    const under = await ev(() => {
      const view = (window as any).ursaConsole.results.pane().view();
      const box = document.querySelector(".graph-stage canvas")!.getBoundingClientRect();
      const top = document.querySelector("#right")!.getBoundingClientRect().top;
      return view.expandable(17).filter((n: any) => box.top + n.y > top).length;
    });
    say(under === 0, "and the drawing is fitted above it", `${under} nodes under it`);
    await press("#entry-size");
    say((await stage()).sheet === "full" && (await sideways()) <= 0, "it opens to all of the screen");
    await press("#entry-close");
    say((await stage()).sheet === "peek", "and closes to its bar");
    await settled();
  }
  const at = await share();
  if (phone) say(at.tall >= 55, "the canvas has 55% of the height or more", at);
  else say(at.area >= 60, "the canvas has 60% of the screen or more", at);
  if (phone) {
    const clear = await ev(() => document.querySelector("#right")!.getBoundingClientRect().top - document.querySelector(".graph-stage canvas")!.getBoundingClientRect().bottom);
    say(clear >= 0, "and the closed sheet covers none of it", clear);
  }
  say((await sideways()) <= 0, "nothing scrolls sideways");
  await shot("default");
  if (phone) {
    // The bar, dragged up: half, then all.
    const drag = async (by: number) => {
      const bar = (await page.locator("#entry-head").boundingBox())!;
      const [x, y] = [bar.x + bar.width - 130, bar.y + 12];
      await page.mouse.move(x, y);
      await page.mouse.down();
      for (let i = 1; i <= 6; i++) await page.mouse.move(x, y + (by * i) / 6);
      await page.mouse.up();
      await page.waitForTimeout(350);
    };
    const went = [];
    for (const by of [-200, -260, 260, 260]) {
      await drag(by);
      went.push((await stage()).sheet);
    }
    say(went.join() === "half,full,half,peek", "dragged, it rests at half, all, and closed", went.join());
    const small = await ev(() => [...document.querySelectorAll<HTMLElement>(".console-head button, #entry-head button, .canvas-view, .canvas-about, .canvas-key")].filter((b) => b.checkVisibility()).map((b) => [b.id || b.className || b.textContent, Math.round(b.getBoundingClientRect().height)]).filter(([, h]) => (h as number) < 42));
    say(small.every(([name]) => /presence-pause/.test(String(name))), "what one presses is a finger's size", small);
    await press(".entry-peek");
  }

  // Rows take the stage as a table.
  await runSql("SELECT club, count(*) AS members FROM members GROUP BY club");
  state = await canvas();
  say(state.view === "table" && !state.can.includes("graph") && (await seen(".rs-panel:not([hidden]) .rt")) && !(await seen(".graph-stage canvas")), "rows take the stage as a table", state);
  await runSql("SELECT nothing FROM nowhere");
  say(/nowhere/.test(await page.locator("#yours .hx-item").first().innerText()) && (await page.locator("#yours .hx-item.failed").count()) === 1, "a statement that fails says why in the list", await page.locator("#yours .hx-item").first().innerText());
  await page.locator("#yours .hx-row", { hasText: "hop(karate" }).click();
  await until(() => (window as any).ursaConsole.log.state().view === "graph");
  await settled();
  say((await canvas()).title === HOP, "choosing one shows its result again");
  await press('.canvas-view[data-view="table"]');
  say((await canvas()).view === "table" && (await seen(".rs-panel:not([hidden]) .rt")), "Table shows the drawing's rows");
  await press('.canvas-view[data-view="sql"]');
  say((await page.locator(".canvas-code").innerText()) === HOP, "SQL its statement");
  await press('.canvas-view[data-view="graph"]');
  await settled();

  // ---------------------------------------------------------------- the tabs, and a note

  await press("#tab-ask");
  say((await stage()).tab === "ask" && (await seen("#history .hx-input")) && !(await seen("#editor")) && (await page.locator("#tab-ask").getAttribute("aria-selected")) === "true", "Ask takes the panel's place of SQL");
  say(!/hop\(karate/.test(await page.locator("#history").innerText()), "what you ran is not in the conversation");
  await page.locator("#tab-ask").focus();
  await page.keyboard.press("ArrowRight");
  const right = await ev(() => document.activeElement?.id);
  await page.keyboard.press("ArrowLeft");
  say(right === "tab-sql" && (await stage()).tab === "ask" && (await ev(() => document.activeElement?.id)) === "tab-ask", "the arrow keys go between the tabs");
  await page.locator("#history .hx-input").fill("Who ties the two sides together?");
  await press("#history .hx-send");
  say(await until(() => (window as any).ursaConsole.record.entries().some((e: any) => e.op === "note" && e.note.text === "Who ties the two sides together?")) && /Who ties the two sides together\?/.test(await page.locator("#history .hx-note").last().innerText()), "a note posted from Ask is in the Record and the conversation");
  await page.locator("#history .hx-input").fill("SELECT count(*) AS n FROM ties");
  say(/^Run/.test((await page.locator("#history .hx-send").innerText()).trim()), "SQL typed there is taken for SQL");
  await page.locator("#history .hx-input").fill("");

  // ---------------------------------------------------------------- the agent

  await press("#tab-sql");
  const before = { entry: (await canvas()).entry, look: await look() };
  const agent = await joinSession(link, { name: "Claude", kind: "agent" });
  const { failed } = await runScript(agent, readScript(join(WEB, "scripts", "agent-demo.json")), { stepMs: shots ? 300 : 30, log: () => {}, events: false });
  say(failed.length === 0, "the agent's demo runs", failed.join("; "));
  await until(() => (window as any).ursaConsole.record.entries().some((e: any) => e.op === "proposal"));
  await frames();
  say((await canvas()).entry === before.entry && (await look()) === before.look, "and leaves the canvas as it was");
  say((await stage()).unread, "with Ask out of sight, its tab says there is something to read", await stage());
  await press("#tab-ask");
  await until(() => !(window as any).ursaConsole.stage.state().unread);
  say(!(await stage()).unread, "and no longer once it is read");
  const lines = page.locator("#history .hx-did-line:not(.hx-did-earlier)");
  const first = lines.first();
  const words = await lines.allInnerTexts();
  say(words.length >= 3 && words.every((w) => !/^\s*(select|with)\b/i.test(w) && /\d ?m?s\b/.test(w)), "each thing it ran is a line of words, with its time", words.join(" | "));
  say((await page.locator("#history .hx-sql").count()) === 0 && !/SELECT/.test(await page.locator("#history .hx-list").innerText()), "none shows its SQL");
  await first.scrollIntoViewIfNeeded();
  await first.click();
  const code = page.locator("#history .hx-sql-code");
  const ran = await ev(() => (window as any).ursaConsole.record.entries().filter((e: any) => e.client?.kind === "agent").map((e: any) => (e.summary ?? "").trim()));
  const shown = (await code.count()) === 1 ? (await code.evaluate((n) => n.textContent!)) : "";
  say(shown.length > 10 && ran.includes(shown) && (await first.getAttribute("aria-expanded")) === "true", "opened, one shows exactly what it ran", shown);
  await page.locator("#history .hx-sql button", { hasText: "Copy" }).click();
  await until(() => /Copied/.test(document.querySelector("#history .hx-sql")?.textContent ?? ""));
  say((await ev(() => navigator.clipboard.readText())) === shown, "its Copy copies it");
  await shot("ask");
  await first.click();
  say((await code.count()) === 0, "and it closes again");
  const proposal = page.locator("#history .hx-proposal").last();
  const command = await ev(() => (window as any).ursaConsole.record.entries().findLast((e: any) => e.op === "proposal").proposal.command);
  say(!(await proposal.innerText()).includes(command), "a proposal's command is tucked away too");
  await proposal.locator(".hx-sql-toggle").click();
  say((await proposal.locator(".hx-sql-code").innerText()) === command, "behind its SQL button", command);
  await proposal.locator("button", { hasText: "Preview" }).click();
  say(await until(() => (document.querySelector(".rs-preview") as HTMLElement)?.checkVisibility()), "Preview shows it on the stage, under a banner");
  await proposal.locator("button", { hasText: /^Apply/ }).click();
  say(await until(() => (window as any).ursaConsole.record.entries().findLast((e: any) => e.op === "proposal").proposal.state === "applied"), "and Apply applies it");
  await settled();
  agent.session.close();

  // ---------------------------------------------------------------- the drawers

  if (phone) {
    await press("#entry-close");
    await settled();
  }
  for (const [button, name, panel] of [["#rail-files", "left", "#catalog"], ["#rail-inspector", "inspector", "#inspector-body"], ["#rail-record", "record", "#record-body .hx-copy"]] as const) {
    await openRail(button);
    say((await stage()).drawer === name && (await seen(panel)) && (await sideways()) <= 0, `${button} opens its drawer`, await stage());
    await shot(`drawer-${name}`);
    const box = (await page.locator(name === "left" ? "#left" : `#${name}`).boundingBox())!;
    say(phone ? box.x >= 0 && box.x + box.width <= 390 - 40 : box.x === 48 && box.width <= 340, "beside the rail, or over all but an edge of a phone", box);
    if (name === "inspector") say(await page.locator("#inspector").getByText("Rank by").first().isVisible(), "the Inspector has Rank by");
    if (name === "record") say(/hop\(karate/.test(await page.locator("#record-body").innerText()) && (await page.locator("#record-body .hx-filter").count()) === 4, "the Record has all that ran, and its filters");
    if (name === "record") await press(`#${name} .drawer-close`);
    else await page.keyboard.press("Escape");
    say((await stage()).drawer === null && !(await seen(panel)), name === "record" ? "its × closes it" : "Esc closes it");
  }
  if (!phone) {
    await press("#rail-files");
    await press("#rail-record");
    say((await stage()).drawer === "record" && !(await seen("#left")), "one at a time");
    const within = await ev(() => {
      const view = (window as any).ursaConsole.results.pane().view();
      const box = document.querySelector(".graph-stage canvas")!.getBoundingClientRect();
      return { left: box.left, drawer: document.querySelector("#record")!.getBoundingClientRect().right, nodes: view.expandable(17).map((n: any) => Math.round(box.left + n.x)) };
    });
    await settled();
    say(within.left === 48, "the canvas keeps its size under a drawer", within);
    await press("#rail-record");
    say((await stage()).drawer === null, "and the rail's button closes what it opened");
    await press("#toggle-right");
    const wider = await share();
    say(!(await seen("#right")) && wider.area > 85, "the panel closes, and the canvas has its place", wider);
    await press("#toggle-right");
    // F6 goes round.
    await page.locator("#main").focus();
    const round = [];
    for (let i = 0; i < 3; i++) {
      await page.keyboard.press("F6");
      round.push(await ev(() => ["rail", "main", "right"].find((id) => document.getElementById(id)!.contains(document.activeElement)) ?? document.activeElement?.id));
    }
    say(new Set(round).size === 3, "F6 goes round the rail, the canvas and the panel", round.join());
  }

  // ---------------------------------------------------------------- kept, and left

  await press("#tab-sql");
  const plain = new URL("/console/", link).href;
  await page.goto(plain);
  await connected();
  say((await layout()) === "stage" && (await stage()).tab === "sql" && (await stage()).drawer === null, "opened again, it is the stage, on the tab it had", await stage());
  await openRail("#rail-graph");
  say((await layout()) === "workspace" && (await seen("#editor")) && !(await seen("#rail")) && !(await seen("#entry-head")), "the rail's last button goes to the workspace");
  const order = await ev(() => [...document.querySelectorAll("#right > section:not([hidden])")].map((n) => n.id).join() + "|" + document.querySelector("#editor")!.parentElement!.id);
  say(order === "inspector,history|main", "with every panel back in its place", order);
  if (!phone) {
    await page.goto(plain);
    await connected();
    say((await layout()) === "workspace", "which is kept too");
  }
  say((await sideways()) <= 0, "and nothing scrolls sideways");
  say(errors.length === 0, "no page errors", errors.slice(0, 3).join(" | "));
  await context.close();
  stop();
  void root;
}

// (One after the other: each has its server, on a port the suites of console-all.ts do not use.)
for (const [i, size] of (["desktop", "phone"] as const).entries()) {
  try {
    await drive(size, i ? port + 1000 : port);
  } catch (e: any) {
    check(false, `${size}: it ran to its end`, e.stack.split("\n").slice(0, 30).join(" ").slice(-1800));
  }
}
await browser.close();
console.log(failures.length ? `\n${failures.length} failed:\n${failures.join("\n")}` : "\nall passed");
process.exit(failures.length ? 1 : 0);
