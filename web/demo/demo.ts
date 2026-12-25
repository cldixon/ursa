// The hosted Console (console.ursagraph.dev): the Console's own page over the
// engine in this tab, opened on a story, with a bar that says what to do next.
// scripts/demo.ts bundles this into dist/console/demo.js, which the page loads
// before console.js; `ursa serve`'s page has none of it.
//
// - The address says what to open: `?story=` (stories.ts), or `?example=` for
//   one of the Shell's examples (public/examples.js). Each is a page load, so
//   each starts a session of its own, and a reload starts the same one again.
// - The person and the agent share the tab's one engine (hub.ts). The agent is
//   a script, the airline demo's (scripts/agent-airlines.json), and is named
//   so: it reads the selection and the note, and every answer is a query it
//   runs, but no model writes it.
// - Everything runs here. Nothing typed, drawn or dropped leaves the page.
import { connect, setDefaultTransport, WorkerTransport } from "/engine-client.js";
import { session } from "/console/session.js";
import { paired } from "/console/paired.js";
import { DATASETS, EXAMPLES, findExample } from "/examples.js";
import SETUP from "../../usecases/airlines/console-demo/setup.sql" with { type: "text" };
import SCRIPT from "../scripts/agent-airlines.json";
import { run as runScript, type Script } from "../scripts/agent-script";
import { Hub } from "./hub";
import { setupAt, STORIES, storyOf } from "./stories";

export const AGENT = "Scripted agent";
const LAYOUT_KEY = "ursa-console-layout";

const params = new URLSearchParams(location.search);
const example = params.has("example") ? findExample(params.get("example")) : null;
const story = storyOf(location.search);
/** What the agent waits between steps, in ms: long enough to follow. Tests ask for less. */
const stepMs = Math.min(5_000, Number(params.get("step-ms") ?? 600) || 0);

// ---------------------------------------------------------------- before the Console starts

const hub = new Hub(() => new WorkerTransport());
setDefaultTransport(() => hub.port());
// The stories are told in the log layout: open in it, whatever this browser kept.
try {
  localStorage.setItem(LAYOUT_KEY, JSON.stringify({ ...JSON.parse(localStorage.getItem(LAYOUT_KEY) ?? "{}"), layout: "log" }));
} catch {}

// ---------------------------------------------------------------- the bar

const el = <K extends keyof HTMLElementTagNameMap>(tag: K, className = "", words = "", attrs: Record<string, string> = {}) => {
  const node = document.createElement(tag);
  node.className = className;
  node.textContent = words;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
};

const bar = el("section", "demo", "", { "aria-label": "Demo" });
const nav = el("nav", "demo-stories", "", { "aria-label": "Stories" });
for (const s of STORIES) nav.append(el("a", "demo-story", s.title, { href: `?story=${s.id}`, ...(!example && s === story ? { "aria-current": "page" } : {}) }));
const menu = el("select", "demo-examples", "", { "aria-label": "More examples" });
menu.append(new Option("More examples", "", true, !example));
for (const group of new Set(EXAMPLES.map((e: any) => e.group))) {
  const box = el("optgroup", "", "", { label: String(group ?? "Start here") });
  for (const e of EXAMPLES) if (e.group === group) box.append(new Option(e.title, e.id, false, e.id === example?.id));
  menu.append(box);
}
menu.addEventListener("change", () => menu.value && location.assign(`?example=${encodeURIComponent(menu.value)}`));
nav.append(menu);

const step = el("p", "demo-step", "Loading the engine…", { role: "status" });
const act = el("button", "demo-act", "", { type: "button", hidden: "" });
const again = el("button", "demo-again", "Start over", { type: "button", title: "A fresh session, on the same story" });
again.addEventListener("click", () => location.reload());
const install = el("a", "demo-install", "Run it on your data", { href: "https://ursagraph.dev/docs/get-started/", target: "_blank", rel: "noopener" });
bar.append(nav, step, act, again, install);
document.querySelector(".console-head")!.after(bar);

/** Say what to do next, with a button that does it. */
function say(words: string, label = "", does: (() => unknown) | null = null) {
  step.textContent = words;
  act.hidden = !does;
  act.textContent = label;
  act.disabled = false;
  act.onclick = does && (async () => {
    act.disabled = true;
    try {
      await does();
    } catch (e: any) {
      failed(e);
    }
  });
}
const failed = (e: any) => say(`That did not work: ${e?.message ?? e}. Start over for a fresh session.`);

hub.onStop = (why) => {
  bar.dataset.state = "stopped";
  say(`The engine stopped (${why}). It runs in this tab, with a browser's memory. Start over for a fresh session.`);
};

// ---------------------------------------------------------------- the stories

const ui = () => (window as any).ursaConsole;
/** Run `text` as if it were typed in the composer. */
const type = (text: string, options = {}) => ui().record.compose(text, { run: true, ...options });
/** Resolves once `ok()`, asked at each of the session's events. */
const when = (ok: () => unknown) =>
  new Promise<void>((done) => {
    const stops: (() => void)[] = [];
    const look = () => {
      if (!ok()) return;
      for (const stop of stops.splice(0)) stop();
      done();
    };
    for (const name of ["presence", "graphs", "selection", "finding", "proposal"]) stops.push(paired.on(name, () => setTimeout(look)));
    look();
  });

/** Run statements that set the session up, as one entry of the log. */
const setUp = (sql: string, label: string) => session.run("query", { sql, rows: 0 }, { label });

let started = false;
session.on("connect", async () => {
  // Once: the session lasts as long as the page.
  if (started) return;
  started = true;
  try {
    await when(() => paired.me && ui());
    if (example) await openExample();
    else await openStory();
    document.documentElement.dataset.demo = "ready";
  } catch (e) {
    failed(e);
  }
});

async function openStory() {
  say("Loading a year of US air traffic…");
  await setUp(setupAt(SETUP, new URL("/usecases/airlines-year", location.origin).href), "loading the airline data");
  await paired.setTitle(story.question);
  await type(story.sql);
  if (!story.agent) return say(story.say);
  await join();
  await airport();
}

/** The agent joins, and waits for a note. */
async function join() {
  const agent = connect(hub.port(), { name: AGENT, kind: "agent" }, { session: "shared" });
  const hello: any = await agent.ready;
  const steps: string[] = ((window as any).ursaDemo.steps = []);
  // No polling (`pollMs`): this session ends only with the page.
  runScript({ session: agent, hello, me: hello.client }, SCRIPT as unknown as Script, { stepMs, events: false, pollMs: 0, log: (line) => void steps.push(line) }).catch((e) => console.warn(e));
}

/** Select an airport on the map shown, as the graph's search does. */
async function select(code: string) {
  await ui().results.command(`.find WHERE code = '${code}'`);
  await when(() => [...paired.selections.values()].some((by: any) => by.get(paired.me?.id)?.length));
}

/** Resolves once the drawing rests: laid out, the camera still (or in five seconds). */
async function rested() {
  const end = Date.now() + 5_000;
  while (Date.now() < end) {
    const i = ui().results.pane()?.view()?.info();
    if (i && i.frames > 0 && i.layoutDone && !i.pending && !i.fitting) return;
    await new Promise((done) => setTimeout(done, 50));
  }
}

const findings = () => [...paired.findings.values()].filter((f: any) => f.state !== "drafting");
const pending = () => [...paired.proposals.values()].some((p: any) => p.state === "pending");

/** "What if this airport closed?", beat by beat; whatever else the person does, it waits for what comes next. */
async function airport() {
  await rested();
  await select("DEN");
  // The search went to Denver: back out to the whole map, by the view's own key.
  await rested();
  document.querySelector("#results-graph-stage canvas")?.dispatchEvent(new KeyboardEvent("keydown", { key: "0", bubbles: true }));
  await ui().record.compose("What if this closed?", { withSelection: true });
  say("Denver is selected, and the question is typed. Ask it, or click another airport first.", "Ask", () => document.querySelector<HTMLFormElement>("#history .hx-compose")!.requestSubmit());
  const asked = () => ui().record.entries().filter((e: any) => e.op === "note" && e.client?.kind === "human").length;
  await when(asked);
  say("The scripted agent works in a graph of its own. Your map stays as it is.");
  await when(() => findings().length);
  await when(() => pending() || !ui().paired.agents.some((a: any) => a.state === "running"));
  // The proposal follows the finding by a step or two.
  await Promise.race([when(pending), new Promise((done) => setTimeout(done, 4 * stepMs + 1_000))]);
  if (pending()) {
    say("Open the finding for its evidence. Preview and Apply draw the towns on your map.");
    await when(() => !pending());
  }
  say("Now a second one: some towns survive either closing, but not both.", "Add O'Hare", async () => {
    await showMine();
    await select("ORD");
    await type("And this one too?", { withSelection: true });
  });
  const before = findings().length;
  await when(() => findings().length > before);
  say("Together they strand more than each does alone. Try others, or the next story.");
}

/** Back to the person's own map: the first drawing. */
async function showMine() {
  const mine = paired.graphs.find((g: any) => paired.isMe(g.owner));
  if (mine) await ui().results.showGraph(mine.id);
}

/** One of the Shell's examples: its dataset set up, then its commands, as typed. */
async function openExample() {
  say(`Loading ${example.title}…`);
  await paired.setTitle(example.title);
  const usecase = example.usecase;
  const place = (sql: string) => (usecase ? sql.replaceAll("{data}", `${location.origin}/usecases/${usecase.id}`) : sql);
  const setup: string[] = usecase ? usecase.setup : (DATASETS.find((d: any) => d.id === example.dataset)?.setup ?? []);
  if (setup.length) await setUp(place(setup.join("\n")), "loading the data");
  for (const command of example.commands) await type(place(command));
  const rest = usecase ? usecase.queries.slice(1) : [];
  const next = () => {
    const q = rest.shift();
    if (!q) return say("Now yours: type SQL in the box below the log.");
    say(`Next: ${q.question}`, "Run", async () => {
      await type(place(q.sql));
      next();
    });
  };
  next();
}

/** For the test. */
(window as any).ursaDemo = { hub, story: example?.id ?? story.id, steps: [] };
