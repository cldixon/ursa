// End-to-end test of the hosted Console (console.ursagraph.dev; demo/), in
// headless Chromium: the engine in the page, and the scripted agent beside the
// person in its one session. It needs no `ursa serve`.
//
//   bun tests/console-hosted.ts [url] [screenshot dir]
//   bun run test:console-hosted http://localhost:8788/console/
//
// The URL is the hosted page's: /console/ on scripts/preview.ts (after `bun run
// build`) or a preview, or https://console.ursagraph.dev/. It checks:
//
// - "An airport closes", start to finish by the bar's own buttons: Denver
//   selected and the question typed; the finding (15 towns, 216,439 passengers:
//   the demo README's numbers, from BTS); its proposal applied; O'Hare added
//   (24 towns, 359,296); no step of the agent's failed;
// - Pause holds the agent's work, and Resume runs it;
// - the month slider and the freight toggle draw another month and measure;
// - an example of the Shell's runs, and a story the address does not name is
//   the first;
// - opened again in the same browser (a reload, then a second tab), when it may
//   have kept the data files, a story and the airlines example still draw;
// - on a phone nothing is wider than the screen;
// - and on every page: no error, no refused request (the Content Security
//   Policy), and no request to another origin.
import { chromium, type Page } from "playwright";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const base = Bun.argv[2] ?? "http://localhost:8788/console/";
const shots = Bun.argv[3];
/** Just these, by name: ONLY=airport,phone. */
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
  page.on("requestfailed", (r) => wrong.push(`failed: ${r.url()}`));
  page.on("request", (r) => new URL(r.url()).origin !== new URL(base).origin && wrong.push(`left the origin: ${r.url()}`));
  try {
    await page.goto(new URL(query, base).href);
    await drive(page);
    if (shots) {
      await page.waitForTimeout(800);
      await page.screenshot({ path: join(shots, `${name}.png`) });
    }
  } catch (e: any) {
    check(false, `${name}: it ran to its end`, e.message.split("\n")[0]);
    if (shots) await page.screenshot({ path: join(shots, `${name}-failed.png`) });
  }
  check(wrong.length === 0, `${name}: no error, and nothing leaves the page`, wrong.slice(0, 3).join(" | "));
  await context.close();
}

const step = (page: Page) => page.locator(".demo-step").innerText();
const act = (page: Page, label: string) => page.locator(".demo-act", { hasText: label }).click({ timeout: 60_000 });
const claims = (page: Page): Promise<string[]> =>
  page.evaluate(() => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "finding" && e.finding.state !== "drafting").map((e: any) => e.finding.claim));
const said = (page: Page, n: number) =>
  page.waitForFunction((n) => (window as any).ursaConsole.record.entries().filter((e: any) => e.op === "finding" && e.finding.state !== "drafting").length >= n, n, { timeout: 60_000 });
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

const airport = () =>
  visit("airport", "?step-ms=50", async (page) => {
    await page.locator(".demo-act", { hasText: "Ask" }).waitFor({ timeout: 60_000 });
    const before = await drawn(page);
    check(before === 609, "airport: the map is drawn", before);
    check((await page.locator("#history .hx-input").inputValue()) === "What if this closed?" && /Denver/.test(await page.locator("#history .hx-attach").innerText()), "airport: Denver is selected, and the question typed");
    check((await page.locator(".presence-name").innerText()) === "Scripted agent", "airport: the agent is named as the script it is");
    if (shots) await page.screenshot({ path: join(shots, "airport-opened.png") });
    await act(page, "Ask");
    await said(page, 1);
    check((await claims(page))[0] === "Closing DEN strands 15 towns and 216,439 passengers a year", "airport: the finding is right", (await claims(page))[0]);
    const proposal = page.locator("#history .hx-proposal").last();
    await proposal.getByRole("button", { name: "Preview", exact: true }).click({ timeout: 30_000 });
    await page.waitForFunction(() => (window as any).ursaConsole.results.pane()?.previewCounts()?.nodes > 0, null, { timeout: 20_000 });
    if (shots) await page.waitForTimeout(1000).then(() => page.screenshot({ path: join(shots, "airport-previewed.png") }));
    await page.locator(".rs-preview button", { hasText: "Apply" }).click();
    await page.locator(".demo-act", { hasText: "O'Hare" }).waitFor({ timeout: 30_000 });
    const applied = await page.waitForFunction((n) => (window as any).ursaConsole.paired.graphs.some((g: any) => g.nodes === n && g.owner.kind === "human"), before + 15, { timeout: 10_000 }).then(() => true, () => false);
    check(applied, "airport: Apply draws the 15 towns on the map", await drawn(page));
    await act(page, "O'Hare");
    await said(page, 2);
    check((await claims(page))[1] === "Closing DEN and ORD strands 24 towns and 359,296 passengers a year", "airport: with O'Hare closed too, 24", (await claims(page))[1]);
    const steps: string[] = await page.evaluate(() => (window as any).ursaDemo.steps);
    const bad = steps.filter((l) => /← [a-z]+: |names nothing/.test(l));
    check(steps.length > 20 && bad.length === 0, "airport: every step of the agent's ran", bad.join(" | "));
    await page.waitForFunction(() => /next story/.test(document.querySelector(".demo-step")!.textContent!), null, { timeout: 10_000 });
  });

const pause = () =>
  visit("pause", "?step-ms=300", async (page) => {
    await page.locator(".demo-act", { hasText: "Ask" }).waitFor({ timeout: 60_000 });
    await page.locator(".presence-pause").click();
    await page.locator(".presence-pause", { hasText: "Resume" }).waitFor();
    await act(page, "Ask");
    await page.waitForTimeout(2_000);
    const ran = () => page.evaluate(() => (window as any).ursaConsole.record.entries().filter((e: any) => e.client?.kind === "agent" && e.op !== "read").length);
    check((await ran()) === 0, "pause: paused, the agent does nothing");
    // The person's own work still runs.
    await page.locator("#history .hx-input").fill("SELECT 6 * 7 AS answer;");
    await page.locator("#history .hx-input").press("Control+Enter");
    await page.waitForFunction(() => (window as any).ursaConsole.record.entries().some((e: any) => /6 \* 7/.test(e.summary) && e.state === "done"), null, { timeout: 10_000 });
    check((await page.locator(".presence-cancel:visible").count()) === 0, "pause: no Cancel, which this engine has not got");
    await page.locator(".presence-pause").click();
    await said(page, 1);
    check((await claims(page))[0]?.startsWith("Closing DEN strands 15 towns"), "pause: resumed, it answers");
  });

const params = (story: "seasons" | "freight") =>
  visit(story, `?story=${story}`, async (page) => {
    await page.waitForFunction(() => document.documentElement.dataset.demo === "ready", null, { timeout: 60_000 });
    const nodes = await drawn(page);
    const values = () => page.evaluate(() => `${document.querySelector(".params-value")?.textContent} ${document.querySelector(".params-toggle input:checked + span")?.textContent}`);
    check(nodes > 400 && (await values()) === "2026-01 passengers", `${story}: January's passengers are drawn`, `${nodes} airports, ${await values()}`);
    if (story === "seasons") {
      const slider = page.locator("input[data-param='month']");
      await slider.focus();
      for (let i = 0; i < 6; i++) await slider.press("ArrowRight");
    } else await page.locator(".params-toggle label", { hasText: "freight" }).click();
    const want = story === "seasons" ? "2026-07" : "freight";
    const ok = await page.waitForFunction((want) => (window as any).ursaConsole.record.entries().some((e: any) => e.op === "graph.open" && e.state === "done" && e.id > 3 && JSON.stringify(e).includes(want)), want, { timeout: 30_000 }).then(() => true, () => false);
    await drawn(page);
    check(ok && (await values()).includes(want), `${story}: and then ${want}'s`, await values());
    check((await page.locator(".presence-name").count()) === 0, `${story}: with no agent in it`);
  });

const example = () =>
  visit("example", "?example=ownership", async (page) => {
    await page.waitForFunction(() => document.documentElement.dataset.demo === "ready", null, { timeout: 60_000 });
    const entries: any[] = await page.evaluate(() => (window as any).ursaConsole.record.entries());
    check(entries.length >= 2 && entries.every((e) => !e.error), "example: it is set up, and its first query runs", entries.map((e) => e.error).filter(Boolean));
    const n = entries.length;
    await act(page, "Run");
    await page.waitForFunction((n) => (window as any).ursaConsole.record.entries().length > n, n, { timeout: 30_000 });
    check(/Next: /.test(await step(page)), "example: and the next one", await step(page));
  });

/** A browser that has read the data before: on the live Shell, a second read of a kept sample stopped the engine. */
const again = (name: string, query: string) => () =>
  visit(name, query, async (page) => {
    const opened = async (p: Page, how: string) => {
      const ready = await p.waitForFunction(() => document.documentElement.dataset.demo === "ready", null, { timeout: 60_000 }).then(() => true, () => false);
      const entries: any[] = ready ? await p.evaluate(() => (window as any).ursaConsole.record.entries()) : [];
      const bad = entries.map((e) => e.error).filter(Boolean);
      const nodes = ready && !bad.length ? await drawn(p) : 0;
      check(entries.length > 0 && nodes > 0, `${name}: ${how}, it is set up and drawn`, bad.join(" | ") || `${nodes} nodes`);
    };
    await opened(page, "opened");
    await page.reload();
    await opened(page, "loaded again");
    const second = await page.context().newPage();
    const errors: string[] = [];
    second.on("pageerror", (e) => errors.push(e.message));
    second.on("console", (m) => m.type() === "error" && errors.push(m.text()));
    await second.goto(page.url());
    await opened(second, "in a second tab");
    check(errors.length === 0, `${name}: no error in the second tab`, errors.slice(0, 3).join(" | "));
  });

const phone = () =>
  visit("phone", "?story=nope&step-ms=50", async (page) => {
    await page.locator(".demo-act", { hasText: "Ask" }).waitFor({ timeout: 60_000 });
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    check(wide <= 0, "phone: nothing is wider than the screen", wide);
    const seen = await page.evaluate(() => ["#results-graph-stage canvas", "#history .hx-input", ".demo-act"].map((s) => { const b = document.querySelector(s)!.getBoundingClientRect(); return Math.round(Math.min(b.bottom, innerHeight) - b.top); }));
    check(seen[0] >= 200 && seen[1] > 10 && seen[2] > 10, "phone: the map, the composer and the button are on it", seen);
    await act(page, "Ask");
    await said(page, 1);
  }, { width: 390, height: 844 });

// Two at a time: each is an engine of its own.
const all: Record<string, () => Promise<void>> = { airport, pause, seasons: () => params("seasons"), freight: () => params("freight"), example, again: again("again", "?story=seasons"), "again-example": again("again-example", "?example=airlines"), phone };
const visits = Object.entries(all).filter(([name]) => !only || only.includes(name)).map(([, v]) => v);
await Promise.all([0, 1].map(async () => { for (let v; (v = visits.shift()); ) await v(); }));
await browser.close();
console.log(failures.length ? `\n${failures.length} failed:\n${failures.join("\n")}` : "\nall passed");
process.exit(failures.length ? 1 : 0);
