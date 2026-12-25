// End-to-end test of the Console demo "Who really controls this company?"
// (usecases/ownership/console-demo/README.md) over `ursa serve`, in headless
// Chromium: a person at the console's own controls, and the scripted agent
// (scripts/agent.ts running scripts/agent-ownership.json) in one session. The
// story is driven in the log layout (`?layout=log`, dark: the README's) and in
// the workspace, each on a server of its own; DEMO_LAYOUT=log (or workspace)
// drives one.
//
//   bun tests/console-demo-ownership.ts [port] [ursa binary] [screenshot dir]
//   bun run test:console-demo-ownership -- 9163
//
// It builds the demo's database with console-demo/prepare.py (python3), in a
// directory of its own. What is expected is computed from the parents, by a plain
// walk that shares nothing with the agent's SQL. Build the pages first (`bun run
// build`). It checks:
//
// - the README's query draws the map, under its @title, which has no @param; in
//   the log layout, the line about the graph is clear of a legend of three lines;
// - "who really controls this?", with the fund attached, gets a finding with the
//   right top and number of steps, that number on the agent's graph, and a
//   proposal, `.path`, on the person's tab, which stays as it was until then;
// - Preview draws the companies in between as ghosts; Apply adds them;
// - Hide others keeps the way up, and Undo brings the rest back; they can be
//   pinned from the menu;
// - "what if this one were gone?" gets the number of companies whose chain runs
//   through it, and a proposal to hide it, which takes one node away;
// - the Inspector's Rank by: the holding company is second by betweenness;
// - a company with no parent, a ring, a wrong filing and a note with no company
//   each get their own answer;
// - the level slider and the direct / ultimate toggle draw what the parents say
//   (log layout);
// - the agent's script ran with no failed step, and the page with no error.
//
// With a screenshot dir it saves each beat, LAYOUT-NN-*.png, at 1440x900 (twice the
// pixels). AGENT_STEP_MS paces the agent (0 here; the demo's is 800).
import { chromium } from "playwright";
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { cargoTargetDir, REPO, WEB } from "../scripts/common";
import { joinSession, readScript, run } from "../scripts/agent";

const port = Number(Bun.argv[2] ?? 9163);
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

const DEMO = join(REPO, "usecases", "ownership", "console-demo");
const root = realpathSync(mkdtempSync(join(tmpdir(), "ursa-demo-ownership-")));
process.on("exit", () => rmSync(root, { recursive: true, force: true }));
const made = Bun.spawnSync(["python3", join(DEMO, "prepare.py"), "--out", root, "--ursa", bin]);
console.log(made.stdout.toString().trim());
if (made.exitCode !== 0) throw new Error(`prepare.py failed:\n${made.stderr.toString()}`);
const database = join(root, "ownership.ursa");

// What to expect, read with the CLI, so that the Record shows only the demo.
const read = (sql: string) => {
  const r = Bun.spawnSync([bin, "--readonly", database, "--no-init", "--format", "json", `--command=${sql}`]);
  if (r.exitCode !== 0) throw new Error(r.stderr.toString());
  return JSON.parse(r.stdout.toString()) as Record<string, any>[];
};
const FUND = "549300DRD7CCI4IJTS90";
const HOLDING = "549300CMZRKFV0TJGO90";
const PLC = "U4LOSYZ7YG4W3S5F2G91";
const named = new Map(read("SELECT lei, name FROM companies").map((r) => [r.lei as string, r.name as string]));
const country = new Map(read("SELECT lei, country FROM companies").map((r) => [r.lei as string, r.country as string]));
const links = read("SELECT src, dst, parent FROM parents");
const direct = new Map(links.filter((l) => l.parent === "direct").map((l) => [l.src as string, l.dst as string]));
const ultimate = new Map(links.filter((l) => l.parent === "ultimate").map((l) => [l.src as string, l.dst as string]));
/** Everyone above `lei`, the nearest first; it stops where a ring closes. */
function above(lei: string): string[] {
  const way: string[] = [];
  for (let at = direct.get(lei); at !== undefined && at !== lei && !way.includes(at); at = direct.get(at)) way.push(at);
  return way;
}
const under = (lei: string) => [...named.keys()].filter((c) => c !== lei && above(c).includes(lei));
const chain = above(FUND);
const hanging = under(HOLDING);
const group = under(PLC);
check(named.size === 840 && direct.size === 679, "the database opens", `${named.size} companies, ${direct.size} direct parents`);
check(chain.length === 8 && chain.at(-1) === PLC && hanging.length === 120 && group.length === 220, "the walk finds what the README says", `${chain.length} steps; ${hanging.length} of ${group.length}`);
check(new Set(hanging.map((c) => country.get(c))).size === 35 && [...direct.values()].filter((p) => p === HOLDING).length === 2, "in 35 countries, held through two companies");

const readme = await Bun.file(join(DEMO, "README.md")).text();
const statement = (mark: string) => readme.match(new RegExp(`<!-- ${mark} -->\\s*\`\`\`sql\\n([\\s\\S]*?)\`\`\``))![1].replace(/^ {3}/gm, "").trim();
const MAP = statement("the map");
const LEVELS = statement("the levels");

/** The demo, start to finish, in `layout`, on a server of its own. */
async function story(layout: Layout) {
  driven = `${layout}: `;
  const log = layout === "log";
  console.log(`\n--- the ${layout} layout\n`);
  const server = Bun.spawn([bin, "serve", database, "--read-only", "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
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
  await page.goto(log ? `${link}&layout=log` : link);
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
  /** A screenshot of a beat of the demo. */
  async function beat(name: string) {
    const n = String(++beats).padStart(2, "0");
    if (!shots) return;
    mkdirSync(shots, { recursive: true });
    await page.mouse.move(1010, 68);
    await page.waitForTimeout(900);
    await page.screenshot({ path: join(shots, `${layout}-${n}-${name}.png`) });
  }
  const entries = (): Promise<any[]> => ev(() => (window as any).ursaConsole.record.entries());
  const nodes = (g: string) => ev((g) => (window as any).ursaConsole.paired.graph(g)?.nodes as number, g);
  /** A query's first column, in the page's own session (its last drawing). */
  const read_ = (sql: string): Promise<string[]> =>
    ev(async (sql) => {
      const load = (path: string) => import(path);
      const { tableFromIPC } = await load("/console/vendor/arrow.mjs");
      const r = await (window as any).ursaConsole.session.client.call("query", { sql, rows: 10_000 });
      return Array.from(tableFromIPC(r.arrow).getChildAt(0), String);
    }, sql);
  const canvas = page.locator("#results-graph-stage canvas");
  const showGraph = async (g: string) => {
    await ev((g) => (window as any).ursaConsole.results.showGraph(g), g);
    await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), g);
    await settled();
  };
  /** Type a statement where the layout takes it, and run it. */
  async function runStatement(text: string) {
    if (log) {
      await page.locator("#history .hx-input").fill(text);
      await page.locator("#history .hx-input").press("Control+Enter");
    } else {
      await page.locator(".cm-content").click();
      await page.keyboard.press("Control+a");
      await page.keyboard.insertText(text);
      await page.keyboard.press("Control+Enter");
    }
  }
  /** Select nothing. (Esc with nothing selected closes the workspace's graph.) */
  async function clear() {
    if (await ev(() => (window as any).ursaConsole.results.pane().view().info().selection.length > 0)) await canvas.press("Escape");
  }
  /** Select one company with the graph's search. */
  async function pick(lei: string): Promise<boolean> {
    await clear();
    await page.locator(log ? "#rail-search" : "#results-graph-find").click();
    await page.keyboard.insertText(`WHERE lei = '${lei}'`);
    await page.keyboard.press("Enter");
    const ok = await until((lei) => {
      const { paired, results } = (window as any).ursaConsole;
      const shown = results.pane().view().info().selection as { index: number; id: string }[];
      const told = paired.selections.get(results.drawn()?.graphTab)?.get(paired.me.id) ?? [];
      return shown.length === 1 && shown[0].id === lei && told.length === 1 && told[0] === shown[0].index;
    }, lei, 10_000);
    await settled();
    return ok;
  }
  async function ask(text: string, attach: boolean) {
    if (attach) {
      const chip = page.locator("#history .hx-attach");
      await chip.waitFor({ state: "visible" });
      await chip.click();
    }
    await page.locator("#history .hx-input").fill(text);
    await page.locator("#history .hx-input").press("Enter");
  }
  /** The `n`th finding, once it is there. */
  const finding = async (n: number) => {
    await until((n) => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "finding").length >= n, n, 60_000);
    return (await entries()).filter((e) => e.op === "finding")[n - 1]?.finding;
  };
  const proposal = async (n: number) => {
    await until((n) => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "proposal").length >= n, n, 30_000);
    return (await entries()).filter((e) => e.op === "proposal")[n - 1]?.proposal;
  };

  // ---------------------------------------------------------------- the map

  await runStatement(MAP);
  const drawn = await until(() => {
    const { results, paired } = (window as any).ursaConsole;
    return paired.graph(results.drawn()?.graphTab) && results.pane()?.view()?.info()?.frames > 0;
  }, undefined, 60_000);
  await settled();
  const myTab = await ev(() => (window as any).ursaConsole.results.drawn()?.graphTab as string);
  const before = await nodes(myTab);
  check(drawn && before === 118, "the README's query draws the map", `${before} companies in ${myTab}`);
  const title = "Four countries, and the head of every group";
  const titled = await (log ? page.locator("#canvas-head .canvas-title") : page.locator('.rs-tab[aria-selected="true"]')).innerText();
  check(titled.startsWith(title.slice(0, 20)), "under its @title, with no @param", titled);
  if (log) {
    const [about, legend] = [(await page.locator(".canvas-about").boundingBox())!, (await page.locator(".graph-legend").boundingBox())!];
    check(legend.height > 50 && about.y + about.height <= legend.y, "the line about the graph is clear of a legend of three lines", `${about.y + about.height} ${legend.y}, ${legend.height} high`);
  }
  await beat("map");

  const agent = await joinSession(link, { name: "Claude", kind: "agent" });
  const transcript: string[] = [];
  const QUESTIONS = 6;
  const running = run(agent, readScript(join(WEB, "scripts", "agent-ownership.json")), { stepMs, rounds: QUESTIONS, events: false, log: (l) => transcript.push(l) });
  check(await until(() => (window as any).ursaConsole.presence.state().agents[0]?.name === "Claude"), "Claude is in the session");
  await ask("tell me something", false);
  check(await until(() => (window as any).ursaConsole.record.entries().some((e: any) => e.op === "note" && e.client.kind === "agent" && /Which company\?/.test(e.note.text))), "a note with no company: the agent says how to ask");

  // ---------------------------------------------------------------- who controls it

  check(await pick(FUND), "the fund is selected");
  await beat("selected");
  await ask("who really controls this?", true);
  let f = await finding(1);
  check(f?.claim === `${named.get(PLC)} is at the top, ${chain.length} steps above ${named.get(FUND)}`, "the finding has the right top, and the steps", f?.claim);
  check(f?.figure?.value === `${chain.length} steps` && f.figure.nodes.join() === `${FUND},${PLC}` && ultimate.get(FUND) === PLC && /files the same ultimate parent/.test(f.body), "its number, and what the register files", `${JSON.stringify(f?.figure)} ${f?.body}`);
  let p = await proposal(1);
  const onMap = await ev((keys) => [...(window as any).ursaConsole.results.pane().view().nodesOf(keys).keys()] as string[], chain);
  const missing = chain.filter((c) => !onMap.includes(c));
  check(p?.command === `.path ${FUND} ${PLC} out` && p.graph === myTab && p.summary.startsWith(`Show the ${missing.length} missing companies`), "and the proposal is the way up, on the person's tab", JSON.stringify(p));
  check((await nodes(myTab)) === before, "which is as it was");
  check((await ev(() => (window as any).ursaConsole.paired.title as string)) === `Who really controls ${named.get(FUND)}?`, "the session has its question as a title");
  await page.locator("#history .hx-finding").last().locator(".hx-open").click();
  await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), f.graph);
  await settled();
  const figure = (await until(() => (window as any).ursaConsole.results.overlay().figure !== null, undefined, 10_000)) && (await ev(() => (window as any).ursaConsole.results.overlay().figure));
  check(figure && figure.value === "8 steps" && (await nodes(f.graph)) === chain.length + 1, "Open shows the chain, with its number", JSON.stringify(figure));
  await beat("finding");

  await showGraph(myTab);
  await page.locator("#history .hx-proposal").last().getByRole("button", { name: "Preview", exact: true }).click();
  await until(() => (window as any).ursaConsole.results.pane()?.previewCounts()?.nodes > 0);
  const ghosts = await ev(() => (window as any).ursaConsole.results.pane().previewCounts()?.nodes);
  check(ghosts === missing.length && (await nodes(myTab)) === before, "Preview draws them as ghosts, and applies nothing", String(ghosts));
  await page.waitForTimeout(shots ? 900 : 100);
  await beat("preview");
  await page.locator(".rs-preview button", { hasText: "Apply" }).click();
  const applied = await until(([g, n]: any) => (window as any).ursaConsole.paired.graph(g).nodes === n, [myTab, before + missing.length] as const);
  check(applied && chain.every((c, i, all) => i === all.length - 1 || direct.get(c) === all[i + 1]), "Apply adds them", `${before} + ${missing.length}`);
  await settled();
  await beat("applied");

  // ---------------------------------------------------------------- the graph's own menu

  const info = (): Promise<{ nodes: number; pinned: string[] }> => ev(() => (window as any).ursaConsole.results.pane().view().info());
  const chosen = await ev((keys) => {
    const view = (window as any).ursaConsole.results.pane().view();
    view.selectFound([...view.nodesOf(keys).values()].map((n: any) => n.slot));
    return view.info().selection.length;
  }, [FUND, ...chain]);
  await canvas.press("Shift+H");
  const alone = await until(([g, n]: any) => (window as any).ursaConsole.paired.graph(g).nodes === n, [myTab, chain.length + 1] as const, 10_000);
  check(chosen === chain.length + 1 && alone, "Hide others keeps the way up", `${chosen} selected, ${await nodes(myTab)} left`);
  await settled();
  await beat("hide-others");
  const at = await ev((id) => (window as any).ursaConsole.results.pane().view().nodePlace(id), PLC);
  const box = (await canvas.boundingBox())!;
  await page.mouse.click(box.x + at.x, box.y + at.y, { button: "right" });
  await page.locator('.graph-menu [data-action="pin"]').click();
  check(await until((n) => (window as any).ursaConsole.results.pane().view().info().pinned.length === n, chain.length + 1, 10_000), "the menu pins them where they are");
  await canvas.press("u");
  await until(() => (window as any).ursaConsole.results.pane().view().info().pinned.length === 0, undefined, 10_000);
  await canvas.press("u");
  check(await until(([g, n]: any) => (window as any).ursaConsole.paired.graph(g).nodes === n, [myTab, before + missing.length] as const, 10_000), "Undo brings the rest back", String(await nodes(myTab)));
  await settled();

  // ---------------------------------------------------------------- without it

  check(await pick(HOLDING), "the holding company, now on the map, is selected");
  await ask("what if this one were gone?", true);
  f = await finding(2);
  check(f?.claim === `Without ${named.get(HOLDING)}, ${hanging.length} of the ${group.length} companies under ${named.get(PLC)} lose their link to it`, "the finding counts who hangs on it", f?.claim);
  check(/in 35 countries/.test(f?.body) && /only 2 directly/.test(f?.body) && f.figure.value === "120 of 220", "in how many countries, and how few it holds itself", `${f?.body} ${JSON.stringify(f?.figure)}`);
  const evidence = (await entries()).find((e) => e.id === f.steps[0]);
  check(/exclude => \['549300CMZRKFV0TJGO90'\]/.test(evidence?.summary ?? ""), "its evidence leaves it out for one call");
  p = await proposal(2);
  check(p?.command === `.hide ${HOLDING}` && p.graph === myTab && p.state === "pending", "and the proposal hides it on the person's tab", JSON.stringify(p));
  await page.locator("#history .hx-finding").last().locator(".hx-open").click();
  await until((g) => (window as any).ursaConsole.results.drawn()?.graphTab === g && (window as any).ursaConsole.results.pane()?.isOpen(), f.graph);
  await settled();
  await until(() => (window as any).ursaConsole.results.overlay().figure !== null, undefined, 10_000);
  check((await nodes(f.graph)) === hanging.length + 2, "the agent's graph has them all", String(await nodes(f.graph)));
  await beat("without");
  await showGraph(myTab);
  await page.locator("#history .hx-proposal").last().getByRole("button", { name: "Apply", exact: true }).click();
  check(await until(([g, n]: any) => (window as any).ursaConsole.paired.graph(g).nodes === n, [myTab, before + missing.length - 1] as const, 10_000), "Apply takes it off the map");
  await canvas.press("u");
  check(await until(([g, n]: any) => (window as any).ursaConsole.paired.graph(g).nodes === n, [myTab, before + missing.length] as const, 10_000), "and Undo puts it back");
  await settled();

  // ---------------------------------------------------------------- Rank by

  await clear();
  if (log) await page.locator(".canvas-about").click();
  const ranked = async (metric: string) => {
    await page.locator(".rk-select").selectOption(metric);
    await page.locator(".rk-run").click();
    await until((m) => document.querySelector(".rk-title")?.textContent?.startsWith(m), { degree: "Degree", betweenness: "Betweenness" }[metric]!);
    return page.locator(".rk-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("aria-label") ?? ""));
  };
  const byDegree = await ranked("degree");
  check(byDegree.length === 10 && !byDegree.some((r) => r.includes(HOLDING)), "by degree the holding company is not among the first ten", byDegree.slice(0, 3).join(" | "));
  const byPaths = await ranked("betweenness");
  check(byPaths[0]?.includes(PLC) && byPaths[1]?.startsWith("2. ") && byPaths[1].includes(HOLDING), "by betweenness it is second", byPaths.slice(0, 3).join(" | "));
  const cut = await page.locator(".rk-row").evaluateAll((rows) => rows.map((r) => (r.querySelector(".rk-name") as HTMLElement).offsetWidth > (r.querySelector(".rk-key") as HTMLElement).offsetWidth));
  check(cut.every(Boolean), "with room for the names beside 20-character keys", String(await page.locator(".rk-name").first().evaluate((e: HTMLElement) => e.offsetWidth)));
  await beat("rank");
  if (log) await page.locator(".canvas-about").click();

  // ---------------------------------------------------------------- three more

  const SKANSKA = [...named].find(([, n]) => n === "Skanska Central Europe Holding AB")![0];
  await pick(SKANSKA);
  await ask("who controls this?", true);
  f = await finding(3);
  const file = under(SKANSKA).filter((c) => named.get(ultimate.get(c) ?? "") === "Skanska AB").length;
  check(!direct.has(SKANSKA) && f?.claim === `Skanska Central Europe Holding AB has no parent on file, but ${file} companies under it name Skanska AB as their ultimate parent`, "a company with no parent, whose companies name one", f?.claim);
  const ODD = "549300T5E2EY0P3STK81";
  await pick(ODD);
  await ask("who controls this?", true);
  f = await finding(4);
  check(above(ODD).at(-1) === PLC && ultimate.get(ODD) !== PLC && f?.figure.value === "2 steps" && f.body.includes(`But the register files ${named.get(ultimate.get(ODD)!)} as its ultimate parent`), "a company that files another ultimate parent", `${f?.claim} ${f?.body}`);
  await clear();
  await ask("who controls Impact?", false);
  f = await finding(5);
  check(/^Nobody is at the top of IMPACT/.test(f?.claim) && f.figure.value === "2 in a ring", "a ring, asked by name", f?.claim);

  const ran = await running;
  check(ran.failed.length === 0, "no step of the agent's failed", ran.failed.join("; "));

  if (!log) {
    const now = await page.locator(".rs-tab .rs-tab-text, .rs-tab").first().innerText();
    check(now.startsWith(title.slice(0, 20)), "the map's tab still has its @title", now);
  }
  const failed = (await entries()).filter((e) => e.error);
  check(failed.length === 0, "nothing in the Record failed", failed.map((e) => `${e.summary}: ${e.error}`).join("; "));

  // ---------------------------------------------------------------- level by level

  if (log) {
    await runStatement(LEVELS);
    await page.locator("#canvas-head .params").waitFor();
    const drawnAt = async () => {
      await page.waitForTimeout(350);
      await until(() => document.querySelector<HTMLElement>(".params")?.dataset.state === "drawn" && !document.querySelector(".params-still"));
      await settled();
      return await info();
    };
    /** The companies within `n` steps under the PLC. */
    const within = (n: number) => group.filter((c) => above(c).indexOf(PLC) < n).length;
    const one = await drawnAt();
    const slider = page.locator('input[data-param="levels"]');
    await beat("level-1");
    const counts = [one.nodes - 1];
    await slider.focus();
    for (const press of [["ArrowRight", "ArrowRight"], ["End"]]) {
      for (const key of press) await page.keyboard.press(key);
      counts.push((await drawnAt()).nodes - 1);
    }
    check(counts.join() === [within(1), within(3), within(9)].join() && counts.join() === "15,118,220", "the slider goes down the levels", counts.join());
    const table = readme.match(/\| Companies \|(.*)\|/)![1].split("|").map(Number);
    check(table.every((n, i) => n === within(i + 1)), "and the README's table is right", table.join());
    await beat("level-9");
    await page.locator(".params-toggle label", { hasText: "ultimate" }).click();
    const star = await drawnAt();
    await beat("star");
    const ends = await read_(`SELECT DISTINCT dst FROM explorer.edges WHERE graph = '${await ev(() => (window as any).ursaConsole.results.drawn().graphTab as string)}'`);
    const filed = new Set(group.map((c) => ultimate.get(c)!));
    check(star.nodes === 221 && ends.length === 2 && ends.every((e) => filed.has(e)), "by ultimate parent it is a star, but for one", ends.map((e) => named.get(e)).join(" | "));
  }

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
