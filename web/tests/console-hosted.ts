// End-to-end test of the hosted full Console (demo/), in
// headless Chromium: the engine in the page, and the scripted agent beside the
// person in its one session. It needs no `ursa serve`.
//
//   bun tests/console-hosted.ts [url] [screenshot dir]
//   bun run test:console-hosted http://localhost:8788/console/full/
//
// The page at /console/ is the Console's core: tests/console-core.ts. The URL
// here is /console/full/ on scripts/preview.ts (after `bun run
// build`) or a preview, or on https://console.ursagraph.dev. It checks:
//
// - every dataset (demo/datasets.ts): it opens drawn, each of its examples
//   runs, the scripted agent answers its question about it, rightly, and the
//   page has the same controls as for every other;
// - the person's own work: SQL in the editor, and a question about a node they
//   chose; a note with nothing selected gets what the agent can answer;
// - Pause holds the agent's work, and Resume runs it;
// - it opens in the stage layout, whatever the width (tests/console-stage.ts
//   has that layout's own checks): the graph has most of the screen, an agent's
//   SQL is behind its line; and the workspace, asked for, has every panel;
// - the log layout, where an example goes through the composer;
// - opened again in the same browser (a reload, then a second tab), when it may
//   have kept the data files;
// - on a phone nothing is wider than the screen, and the menus work;
// - and on every page: no error, no refused request (the Content Security
//   Policy), and no request to another origin.
import { chromium, type Page } from "playwright";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const base = Bun.argv[2] ?? "http://localhost:8788/console/full/";
const shots = Bun.argv[3];
/** Just these, by name: ONLY=karate,phone. */
const only = process.env.ONLY?.split(",");
if (shots) mkdirSync(shots, { recursive: true });
const failures: string[] = [];
const check = (ok: boolean, label: string, detail: unknown = "") => {
  const said = `${label}${detail === "" ? "" : `: ${typeof detail === "string" ? detail : JSON.stringify(detail)}`}`;
  console.log(`${ok ? "ok  " : "FAIL"} ${said}`);
  if (!ok) failures.push(said);
};

const browser = await chromium.launch();

/** Open the page at `query`, run `drive` on it, and check that nothing went wrong on it. */
async function visit(name: string, query: string, drive: (page: Page) => Promise<void>, viewport = { width: 1440, height: 900 }) {
  const context = await browser.newContext({ viewport, deviceScaleFactor: shots ? 2 : 1, colorScheme: "dark" });
  const page = await context.newPage();
  const wrong: string[] = [];
  page.on("pageerror", (e) => wrong.push(`page error: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && wrong.push(`console error: ${m.text()}`));
  // The engine's HTTP client (reqwest) aborts a request whenever it lets go of
  // its response, read to the end or not, and the browser may report that as
  // a failure, by its own timing. So a request that was answered and then
  // aborted by the page is not one. A refusal, by the server or the policy, or
  // a lost connection has another reason, and a file that did not arrive shows
  // in what each visit checks: the drawing, the answer and the Record's errors.
  const answered = new Set<unknown>();
  page.on("response", (r) => r.ok() && answered.add(r.request()));
  page.on("requestfailed", (r) => {
    const why = r.failure()?.errorText;
    if (!(answered.has(r) && why === "net::ERR_ABORTED")) wrong.push(`failed: ${r.method()} ${why} ${r.url()}`);
  });
  page.on("request", (r) => new URL(r.url()).origin !== new URL(base).origin && wrong.push(`left the origin: ${r.url()}`));
  try {
    await page.goto(new URL(query, base).href);
    await drive(page);
    if (shots) {
      await page.waitForTimeout(800);
      await page.screenshot({ path: join(shots, `${name}.png`) });
    }
  } catch (e: any) {
    // What the page was at, for whoever reads the failure.
    const at = await page
      .evaluate(() => {
        const w = window as any;
        const entries = w.ursaConsole?.record?.entries?.() ?? [];
        return {
          menuBusy: document.querySelector<HTMLButtonElement>("#demo-examples-button")?.disabled ?? null,
          said: w.ursaConsole?.results?.pane?.()?.view?.()?.info?.()?.said ?? null,
          selected: w.ursaConsole?.results?.pane?.()?.view?.()?.info?.()?.selection?.length ?? null,
          last: entries.slice(-4).map((e: any) => `${e.client?.kind}:${e.op}:${e.state ?? ""}:${String(e.summary ?? e.note?.text ?? "").slice(0, 60)}`),
          agent: (w.ursaDemo?.steps ?? []).slice(-3),
          found: w.ursaDemo?.found ?? null,
          note: document.querySelector(".demo-note")?.textContent ?? null,
          shown: w.ursaConsole?.results?.shownGraph?.()?.id ?? w.ursaConsole?.results?.shownGraph?.() ?? null,
          graphs: (w.ursaConsole?.paired?.graphs ?? []).map((g: any) => `${g.id}:${g.owner?.kind}:v${g.version}:${g.nodes}`),
          selections: [...(w.ursaConsole?.paired?.selections ?? new Map()).entries()].map(([g, by]: any) => `${g}:${[...by.entries()].map(([c, n]: any) => `${c}=${n?.length}`)}`),
          me: w.ursaConsole?.paired?.me?.id ?? null,
          graphSaid: document.querySelector(".graph-said")?.textContent ?? null,
          status: document.querySelector("#graph-status, .graph-status")?.textContent ?? null,
        };
      })
      .catch((x) => `no page: ${x.message.split("\n")[0]}`);
    check(false, `${name}: it ran to its end`, `${e.message.split("\n")[0]} ${JSON.stringify(at)}`);
    if (shots) await page.screenshot({ path: join(shots, `${name}-failed.png`) });
  }
  check(wrong.length === 0, `${name}: no error, and nothing leaves the page`, wrong.slice(0, 3).join(" | "));
  await context.close();
}

const ready = (page: Page) => page.waitForFunction(() => document.documentElement.dataset.demo === "ready", null, { timeout: 60_000 });
const entries = (page: Page): Promise<any[]> => page.evaluate(() => (window as any).ursaConsole.record.entries());
const errors = async (page: Page) => (await entries(page)).map((e) => e.error).filter(Boolean);
const claims = async (page: Page): Promise<string[]> => (await entries(page)).filter((e) => e.op === "finding" && e.finding.state !== "drafting").map((e) => e.finding.claim);
const said = (page: Page, n: number) =>
  page.waitForFunction((n) => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "finding" && e.finding.state !== "drafting").length >= n, n, { timeout: 60_000 });
/** Pick the menu's `n`th example (-1: the last, the question for the agent), and wait until it has run. */
const pick = async (page: Page, n: number) => {
  await page.locator("#demo-examples-button").click();
  const items = page.locator("#demo-examples .demo-item");
  await (n < 0 ? items.last() : items.nth(n)).click();
  await page.waitForFunction(() => !document.querySelector<HTMLButtonElement>("#demo-examples-button")!.disabled, null, { timeout: 60_000 });
};
/** Post a note, as typed in the Record's composer. */
const post = async (page: Page, words: string) => {
  await page.locator("#history .hx-input").fill(words);
  await page.locator("#history .hx-input").press("Enter");
};
const notes = async (page: Page) => (await entries(page)).filter((e) => e.op === "note" && e.client?.kind === "agent").length;
/** The drawing shown: how many nodes, once it rests. */
const drawn = async (page: Page) => {
  await page.waitForFunction(() => {
    const i = (window as any).ursaConsole?.results.pane()?.view()?.info();
    return i && i.frames > 0 && i.layoutDone && !i.pending && !i.fitting;
  }, null, { timeout: 60_000 });
  return page.evaluate(() => {
    const { results, paired } = (window as any).ursaConsole;
    return paired.graph(results.drawn().graphTab).nodes as number;
  });
};

/** What the agent finds on each: checked against articulation_points by hand. */
const ANSWERS: Record<string, string> = {
  karate: "Without member 0, 6 members would be cut off from the rest",
  lesmis: "Without Valjean, 15 characters would be cut off from the rest",
  florentine: "Without Medici, 3 families would be cut off from the rest",
  airlines: "Without DEN (Denver, CO), 15 airports would be cut off from the rest",
  ownership: "Without STANDARD CHARTERED HOLDINGS LIMITED, 120 companies would be cut off from the rest",
  crates: "Without serde, 11 packages would be cut off from the rest",
};
let controls = "";

const dataset = (id: string) => () =>
  visit(id, `?dataset=${id}&step-ms=0`, async (page) => {
    await ready(page);
    const { title, examples } = await page.evaluate(() => (window as any).ursaDemo.dataset);
    check((await page.locator("#demo-datasets-button b").innerText()) === title && (await drawn(page)) > 10, `${id}: it opens drawn`, `${title}, ${await drawn(page)} nodes`);
    if (shots) await page.screenshot({ path: join(shots, `${id}-opened.png`) });
    // The tool is the same whatever the data: the same controls, by id. (The menus' items are the dataset's own.)
    const now = await page.evaluate(() => [...document.querySelectorAll("header button:not(.demo-item), .demo > button, .demo > a, #editor-body button, #rail button, .panel-toggle")].map((b) => b.id || b.textContent!.trim()).join());
    controls ||= now;
    check(now === controls, `${id}: the page has the controls every dataset has`, now === controls ? "" : now);
    const stage = await page.evaluate(() => { const b = document.querySelector("#results-graph-stage canvas")!.getBoundingClientRect(); return { layout: document.documentElement.dataset.layout, tab: (window as any).ursaConsole.stage.state().tab, area: Math.round((100 * b.width * b.height) / innerWidth / innerHeight) }; });
    check(stage.layout === "stage" && stage.tab === "ask" && stage.area >= 60, `${id}: in the stage, on Ask, the graph on 60% of the screen or more`, stage);
    const before = (await entries(page)).length;
    for (let i = 0; i < examples.length; i++) await pick(page, i);
    const ran = (await entries(page)).length - before;
    check(ran >= examples.length && !(await errors(page)).length, `${id}: its examples run`, (await errors(page)).join(" | ") || `${ran} statements`);
    await pick(page, -1);
    await said(page, 1);
    check((await claims(page))[0] === ANSWERS[id], `${id}: the agent answers about it`, (await claims(page))[0]);
    await page.waitForFunction(() => { const f = [...document.querySelectorAll("#history .hx-finding")].at(-1)?.getBoundingClientRect(); return f && f.top < innerHeight && f.bottom > 100; }, null, { timeout: 5_000 });
    const steps = page.locator("#history .hx-did-line:not(.hx-did-earlier)");
    check((await steps.count()) >= 3 && (await page.locator("#history .hx-sql").count()) === 0, `${id}: what it ran is lines of words, their SQL out of sight`, (await steps.allInnerTexts()).join(" | ").replace(/\s+/g, " "));
    await steps.first().click();
    check(/SELECT/.test(await page.locator("#history .hx-sql-code").innerText()), `${id}: and one opens to it`);
    const bad = (await page.evaluate(() => (window as any).ursaDemo.steps as string[])).filter((l) => /← [a-z]+: |names nothing/.test(l));
    check(bad.length === 0 && !(await errors(page)).length, `${id}: every step of the agent's ran`, bad.join(" | "));
  });

const own = () =>
  visit("own", "?step-ms=0", async (page) => {
    await ready(page);
    await page.locator("#tab-sql").click();
    await page.locator("#editor .cm-content").click();
    await page.keyboard.press("Control+End");
    await page.keyboard.type("SELECT count(*) AS answer FROM friendships;");
    await page.keyboard.press("Control+Enter");
    await page.waitForFunction(() => (window as any).ursaConsole.record.entries().some((e: any) => /count\(\*\) AS answer/.test(e.summary) && e.state === "done"), null, { timeout: 10_000 });
    check(!(await errors(page)).length, "own: SQL typed in the editor runs");
    await page.waitForFunction(() => (window as any).ursaConsole.record.entries().some((e: any) => e.op === "note" && e.client?.kind === "agent"));
    await page.locator("#tab-ask").click();
    check((await notes(page)) === 1 && /a script, not a model, and I answer one question/.test(await page.locator("#history").innerText()), "own: the agent has said what it can answer");
    await post(page, "Which member should I invite to dinner?");
    await page.waitForFunction(() => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "note" && e.client?.kind === "agent").length === 2, null, { timeout: 20_000 });
    check((await claims(page)).length === 0, "own: asked with nothing selected, it says so again, and claims nothing");
    // Two nodes of the person's choosing, neither the example's.
    await page.evaluate(async () => {
      const { results, paired, record } = (window as any).ursaConsole;
      await results.showGraph(paired.graphs.find((g: any) => paired.isMe(g.owner)).id);
      await results.command(".find WHERE id IN (11, 12)");
      await new Promise((done) => setTimeout(done, 500));
      await record.compose("and without these?", { run: true, withSelection: true });
    });
    await said(page, 1);
    check((await claims(page))[0] === "Without member 11 and member 12, nothing would be cut off", "own: asked about two others, it answers about them", (await claims(page))[0]);
  });

const pause = () =>
  visit("pause", "?step-ms=300", async (page) => {
    await ready(page);
    await page.locator(".presence-pause").click();
    await page.locator(".presence-pause", { hasText: "Resume" }).waitFor();
    const ran = async () => (await entries(page)).filter((e) => e.client?.kind === "agent" && !["read", "note"].includes(e.op)).length;
    await pick(page, -1);
    await page.waitForTimeout(2_000);
    check((await ran()) === 0, "pause: paused, the agent does nothing");
    // The person's own work still runs.
    await pick(page, 0);
    check(!(await errors(page)).length && (await ran()) === 0, "pause: the person's work still runs");
    check((await page.locator(".presence-cancel:visible").count()) === 0, "pause: no Cancel, which this engine has not got");
    await page.locator(".presence-pause").click();
    await said(page, 1);
    check((await claims(page))[0] === ANSWERS.karate, "pause: resumed, it answers");
  });

/** The workspace, as `ursa serve` opens it: every panel at once. */
const workspace = () =>
  visit("workspace", "?dataset=lesmis&layout=workspace&step-ms=0", async (page) => {
    await ready(page);
    const panels = await page.evaluate(() => ["#catalog", "#editor", "#results", "#inspector", "#history"].filter((s) => (document.querySelector(s) as HTMLElement).checkVisibility()).length);
    check((await page.evaluate(() => document.documentElement.dataset.layout)) === "workspace" && panels === 5 && (await drawn(page)) === 77, "workspace: a dataset opens there too, with its five panels", panels);
    await pick(page, 0);
    await pick(page, -1);
    await said(page, 1);
    check((await claims(page))[0] === ANSWERS.lesmis && !(await errors(page)).length, "workspace: its examples and the agent work there", (await errors(page)).join(" | "));
  });

const log = () =>
  visit("log", "?dataset=lesmis&layout=log&step-ms=0", async (page) => {
    await ready(page);
    check((await page.evaluate(() => document.documentElement.dataset.layout)) === "log" && (await drawn(page)) === 77, "log: a dataset opens in the log layout too");
    await pick(page, 0);
    await pick(page, -1);
    await said(page, 1);
    check((await claims(page))[0] === ANSWERS.lesmis && !(await errors(page)).length, "log: its examples and the agent work there", (await errors(page)).join(" | "));
  });

/** A browser that has read the data before: on the live Shell, a second read of a kept sample stopped the engine. */
const again = () =>
  visit("again", "?dataset=airlines", async (page) => {
    const opened = async (p: Page, how: string) => {
      const ok = await ready(p).then(() => true, () => false);
      const bad = ok ? await errors(p) : [];
      const nodes = ok && !bad.length ? await drawn(p) : 0;
      check(nodes > 0, `again: ${how}, it is set up and drawn`, bad.join(" | ") || `${nodes} nodes`);
    };
    await opened(page, "opened");
    await page.reload();
    await opened(page, "loaded again");
    const second = await page.context().newPage();
    const wrong: string[] = [];
    second.on("pageerror", (e) => wrong.push(e.message));
    second.on("console", (m) => m.type() === "error" && wrong.push(m.text()));
    await second.goto(page.url());
    await opened(second, "in a second tab");
    check(wrong.length === 0, "again: no error in the second tab", wrong.slice(0, 3).join(" | "));
  });

const phone = () =>
  visit("phone", "?dataset=nope&step-ms=0", async (page) => {
    await ready(page);
    check((await page.locator("#demo-datasets-button b").innerText()) === "Karate club", "phone: a dataset the page does not know is the first");
    const wide = () => page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    const seen = await page.evaluate(() => ["#results-graph-stage canvas", ".entry-peek", "#demo-examples-button"].map((s) => { const b = document.querySelector(s)!.getBoundingClientRect(); return Math.round(Math.min(b.bottom, innerHeight) - b.top); }));
    check((await wide()) <= 0 && seen[0] >= 0.55 * 844 && seen[1] >= 44 && seen[2] >= 44, "phone: the graph has 55% of the height or more, the panel's bar and the menus are under a finger, and nothing is wider", seen);
    if (shots) await page.screenshot({ path: join(shots, "phone-opened.png") });
    await page.locator("#demo-datasets-button").click();
    const list = (await page.locator("#demo-datasets").boundingBox())!;
    check(list.x >= 0 && list.x + list.width <= 390 && list.y + list.height <= 844 && (await page.locator("#demo-datasets .demo-item").count()) === 6, "phone: the menu of datasets fits", list);
    if (shots) await page.screenshot({ path: join(shots, "phone-datasets.png") });
    await page.locator("#demo-datasets .demo-item", { hasText: "Florentine" }).click();
    await page.waitForURL(/dataset=florentine/);
    await ready(page);
    await pick(page, -1);
    await said(page, 1);
    check((await page.evaluate(() => (window as any).ursaConsole.stage.state().sheet)) === "half" && (await page.locator("#history .hx-finding").last().isVisible()), "phone: the answer is read in the sheet, over half the screen");
    check((await claims(page))[0] === ANSWERS.florentine && (await wide()) <= 0, "phone: another dataset, picked there, and the agent on it");
  }, { width: 390, height: 844 });

// Two at a time: each is an engine of its own.
const all: Record<string, () => Promise<void>> = { ...Object.fromEntries(Object.keys(ANSWERS).map((id) => [id, dataset(id)])), own, pause, workspace, log, again, phone };
const visits = Object.entries(all).filter(([name]) => !only || only.includes(name)).map(([, v]) => v);
await Promise.all([0, 1].map(async () => { for (let v; (v = visits.shift()); ) await v(); }));
await browser.close();
console.log(failures.length ? `\n${failures.length} failed:\n${failures.join("\n")}` : "\nall passed");
process.exit(failures.length ? 1 : 0);
