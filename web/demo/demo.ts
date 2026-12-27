// The hosted Console (console.ursagraph.dev): the Console's own page over the
// engine in this tab, with example data loaded. scripts/demo.ts bundles this
// into dist/console/demo.js, which the page loads before console.js; `ursa
// serve`'s page has none of it.
//
// - It adds two menus: which dataset is open (datasets.ts), and examples on
//   it. The rest is the Console, the same for each. It opens in the stage
//   layout (console/stage.js), where the menus are in the page's one bar; in
//   the others they are a row under the header.
// - The address says which dataset, `?dataset=`. Picking one is a page load, so
//   each starts a session of its own, and a reload starts the same one again.
// - A scripted agent (agent.ts) is in the session, to show what one does there.
//   The person and the agent share the tab's one engine (hub.ts).
// - Everything runs here. Nothing typed, drawn or dropped leaves the page.
import { connect, setDefaultTransport, WorkerTransport } from "/engine-client.js";
import { session } from "/console/session.js";
import { paired } from "/console/paired.js";
import { run as runScript } from "../scripts/agent-script";
import { AGENT, agentFor } from "./agent";
import { DATASETS, datasetOf, setupAt } from "./datasets";
import { Hub } from "./hub";

const params = new URLSearchParams(location.search);
const dataset = datasetOf(location.search);
/** What the agent waits between steps, in ms: long enough to follow. Tests ask for less. */
const stepMs = Math.min(5_000, Number(params.get("step-ms") ?? 600) || 0);

// ---------------------------------------------------------------- before the Console starts

const hub = new Hub(() => new WorkerTransport());
setDefaultTransport(() => hub.port());
// What the page opens in, for whoever has chosen no layout or tab in this
// browser (console/layout.js): the graph, and the agent to ask.
document.documentElement.dataset.defaultLayout = "stage";
document.documentElement.dataset.defaultTab = "ask";

// ---------------------------------------------------------------- the row

const el = <K extends keyof HTMLElementTagNameMap>(tag: K, className = "", words = "", attrs: Record<string, string> = {}) => {
  const node = document.createElement(tag);
  node.className = className;
  node.textContent = words;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
};

/** A button that opens a list under it (a popover: Escape, or a click elsewhere, closes it). */
function menu(id: string, label: string) {
  const button = el("button", "demo-menu", "", { type: "button", popovertarget: id, id: `${id}-button` });
  button.append(...(label ? [el("span", "demo-label", label)] : []));
  const list = el("div", "demo-list", "", { id, popover: "", role: "group", "aria-labelledby": `${id}-button` });
  list.addEventListener("beforetoggle", () => {
    const box = button.getBoundingClientRect();
    list.style.top = `${box.bottom + 4}px`;
    list.style.left = `${Math.max(8, Math.min(box.left, innerWidth - 8 - Math.min(380, innerWidth - 16)))}px`;
  });
  return { button, list };
}

const bar = el("section", "demo", "", { "aria-label": "Example data" });
const data = menu("demo-datasets", "Dataset");
data.button.append(el("b", "", dataset.title));
for (const d of DATASETS) {
  const item = el("a", "demo-item", "", { href: `?dataset=${d.id}`, ...(d === dataset ? { "aria-current": "page" } : {}) });
  item.append(el("b", "", d.title), el("span", "", d.note));
  data.list.append(item);
}
const examples = menu("demo-examples", "");
examples.button.append("Examples");
examples.button.disabled = true;
/** An example in the menu: what it says, and what it does. */
function offer(title: string, note: string, does: () => unknown) {
  const item = el("button", "demo-item", "", { type: "button" });
  item.append(el("b", "", title), ...(note ? [el("span", "", note)] : []));
  item.addEventListener("click", async () => {
    examples.list.hidePopover();
    examples.button.disabled = true;
    if (bar.dataset.state === "problem") {
      bar.dataset.state = "ready";
      say(dataset.note);
    }
    try {
      await does();
    } catch (e: any) {
      bar.dataset.state = "problem";
      say(`That did not work: ${e?.message ?? e}`);
    }
    examples.button.disabled = bar.dataset.state === "stopped";
  });
  examples.list.append(item);
}
for (const e of dataset.examples) offer(e.title, "", () => type(e.sql));
offer(`Ask the agent: what if ${dataset.ask.name} were gone?`, "A script, not a model. It answers this one question, about anything you select.", askAgent);

const note = el("p", "demo-note", "Loading the engine…", { role: "status" });
const install = el("a", "demo-install", "Use it on your data", { href: "https://ursagraph.dev/docs/get-started/", target: "_blank", rel: "noopener" });
// (Where the bar has no room for the link, it is the last thing in the menu.)
const own = install.cloneNode(true) as HTMLElement;
own.className = "demo-own";
data.list.append(own);
bar.append(data.button, examples.button, note, install, data.list, examples.list);
bar.dataset.state = "loading";
/** The menus stand in the stage's one bar, or in a row under the header; and move when the layout changes. */
const place = () => {
  const slot = document.getElementById("head-slot")!;
  const inBar = document.documentElement.dataset.layout === "stage";
  if (inBar ? bar.parentElement !== slot : bar.parentElement !== document.body) inBar ? slot.append(bar) : document.querySelector(".console-head")!.after(bar);
};
document.documentElement.dataset.layout ??= "stage";
place();
new MutationObserver(place).observe(document.documentElement, { attributeFilter: ["data-layout"] });

const say = (words: string) => void (note.textContent = note.title = words);

hub.onStop = (why) => {
  bar.dataset.state = "stopped";
  examples.button.disabled = true;
  say(`The engine stopped (${why}). It runs in this tab, with a browser's memory. Reload the page for a fresh session.`);
};

// ---------------------------------------------------------------- the session

const ui = () => (window as any).ursaConsole;
const inLog = () => ui().layout.layout() === "log";
/** Run a statement as if typed: in the editor (the stage's is in its SQL tab), or in the log layout's composer. */
const type = (sql: string): Promise<unknown> => (inLog() ? ui().record.compose(sql, { run: true }) : ui().editor.insert(sql, { statement: true, run: true, focus: false }));
/** Resolves once `ok()`, asked at each of the session's events. */
const when = (ok: () => unknown) =>
  new Promise<void>((done) => {
    const stops: (() => void)[] = [];
    const look = () => {
      if (!ok()) return;
      for (const stop of stops.splice(0)) stop();
      done();
    };
    for (const name of ["presence", "graphs", "selection", "finding"]) stops.push(paired.on(name, () => setTimeout(look)));
    look();
  });

let started = false;
session.on("connect", async () => {
  // Once: the session lasts as long as the page.
  if (started) return;
  started = true;
  try {
    // (The editor's module is the page's last.)
    if (document.readyState === "loading") await new Promise((done) => document.addEventListener("DOMContentLoaded", done, { once: true }));
    await when(() => paired.me && ui()?.editor);
    say(`Loading ${dataset.title}…`);
    await session.run("query", { sql: setupAt(dataset, new URL(`/usecases/console-${dataset.id}`, location.origin).href), rows: 0 }, { label: "loading the data" });
    await paired.setTitle(dataset.title);
    await type(dataset.open);
    await join();
    say(dataset.note);
    bar.dataset.state = "ready";
    examples.button.disabled = false;
    document.documentElement.dataset.demo = "ready";
  } catch (e: any) {
    bar.dataset.state = "problem";
    say(`${dataset.title} did not load: ${e?.message ?? e}. Reload the page to try again.`);
  }
});

/** The agent joins, says what it can do, and waits for a note. */
async function join() {
  const agent = connect(hub.port(), { name: AGENT, kind: "agent" }, { session: "shared" });
  const hello: any = await agent.ready;
  const steps: string[] = (window as any).ursaDemo.steps;
  // No polling (`pollMs`): this session ends only with the page.
  runScript({ session: agent, hello, me: hello.client }, agentFor(dataset), { stepMs, events: false, pollMs: 0, log: (line) => void steps.push(line) }).catch((e) => console.warn(e));
}

/** The menu's question for the agent: its node selected on the person's first graph, and the note posted. */
async function askAgent() {
  const mine = paired.graphs.find((g: any) => paired.isMe(g.owner));
  if (!mine) await type(dataset.open);
  // In the stage, where the answer will be read.
  if (ui().layout.layout() === "stage") ui().layout.showTab("ask", { keep: false });
  const { key, name } = dataset.ask;
  // The person's first graph on stage, and its node found. An example run just before may still be
  // drawing: its graph takes the stage when it is done, and the search would then be on that one,
  // or on none. So: show the graph and search, until the selection is there.
  const selected = () => [...paired.selections.values()].some((by: any) => by.get(paired.me?.id)?.length);
  for (let tries = 0; tries < 20 && !selected(); tries++) {
    if (mine) await ui().results.showGraph(mine.id);
    // (What the search said, for the tests' report of a failure.)
    await ui().results.command(`.find WHERE ${dataset.key} = ${typeof key === "number" ? key : `'${key}'`}`).then(
      (r: unknown) => void ((window as any).ursaDemo.found = { tries, ok: r ?? true }),
      (e: any) => void ((window as any).ursaDemo.found = { tries, error: String(e?.message ?? e) }),
    );
    await Promise.race([when(selected), new Promise((done) => setTimeout(done, 1000))]);
  }
  if (!selected()) throw new Error(`${name} could not be selected on the graph`);
  const answers = () => [...paired.findings.values()].filter((f: any) => f.state !== "drafting" && f.by?.kind !== "human").length;
  const before = answers();
  await ui().record.compose(`What if ${name} were gone?`, { run: true, withSelection: true });
  // The search brought its node to the middle: the answer is about all of the graph.
  if (ui().layout.layout() === "stage") ui().results.pane()?.fit();
  // Bring its answer into view, but don't hold the menu for it.
  when(() => answers() > before).then(() => setTimeout(() => [...document.querySelectorAll("#history .hx-finding")].at(-1)?.scrollIntoView({ block: "nearest" }), 150));
}

/** For the tests. */
(window as any).ursaDemo = { hub, dataset, steps: [] };
