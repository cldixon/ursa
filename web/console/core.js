// The Console's core (design/console.md §6.1), the page at /console/: four
// things and one loop.
//
//   data       what is here: the dataset's (or the session's) tables and
//              graphs, and a few ready-made questions about an example
//   query      one box of SQL, and Run
//   result     what came back, as a graph and as a table
//   selection  the node, edge or row picked in either, with its values
//
// Everything else the full Console has (/console/full/) comes back on top of
// this, a layer at a time.
//
// - The data. `?dataset=karate` opens an example (examples.js, built from
//   demo/datasets.ts): in a session of this page's own, so that its tables
//   never mix with yours, with its files put in the session (`addFile`) and
//   its first question run. Picking another is a page load. Under `ursa
//   serve`, the address with no dataset is your data: the server's shared
//   session. The hosted page (ursa-examples in its head) has no such session,
//   and opens the first example.
// - The query is the full Console's editor (editor.js), told it is the
//   core's. It runs SQL through `ursaConsole.run`.
// - The graph is the graph pane (graph-pane.js) with `explore: false`. The
//   engine says by which rule a result is a graph (`query`'s `graph`). For
//   rows that are nodes, encoding() says what sizes, colours and names them.
// - The selection is one, whichever view it was made in: a node's row is
//   marked in the table, and a row's node in the graph.
import { session } from "./session.js";
import { createTable, PAGE } from "./table.js";
import { tableFromIPC } from "./vendor/arrow.mjs";
import { shownNumber } from "./numbers.js";
import { createPane } from "/graph-pane.js";
import { DATASETS } from "./examples.js";
import { encoding } from "./encoding.js";

const $ = (id) => document.getElementById(id);
const el = (tag, className = "", words = "", attrs = {}) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (words) node.textContent = words;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
};
const number = (n) => n.toLocaleString("en-US");
const count = (n, one) => `${number(n)} ${n === 1 ? one : `${one}s`}`;

// ---------------------------------------------------------------- which data

const HOSTED = Boolean(document.querySelector('meta[name="ursa-examples"]'));
const asked = new URLSearchParams(location.search).get("dataset");
const dataset = DATASETS.find((d) => d.id === asked) ?? (HOSTED ? DATASETS[0] : null);
$("editor-body").dataset.keep = String(!dataset);

const menu = $("data-menu");
// Under its button, wherever the name before it ends.
menu.addEventListener("beforetoggle", () => menu.style.setProperty("--menu-left", `${$("data-button").offsetLeft}px`));
$("data-title").textContent = dataset?.title ?? "Your data";
const item = (title, note, href, here) => {
  const a = el("a", "", "", { href, ...(here ? { "aria-current": "page" } : {}) });
  a.append(el("b", "", title), el("span", "", note));
  return a;
};
if (!HOSTED) menu.append(item("Your data", "What this session has: your files and tables", location.pathname, !dataset));
menu.append(...DATASETS.map((d) => item(d.title, d.note, `?dataset=${d.id}`, d === dataset)));

// ---------------------------------------------------------------- the views

/** The last result: {reply, sql, view, graph (as drawn: "drawn", "failed", or null), rowOf, table}, or null. */
let shown = null;
/** The view asked for, kept from one result to the next that has it. */
let wanted = "graph";
/** What is selected: {from: "graph" | "table", key, row, title, fields}, or null. */
let picked = null;

const pane = createPane({
  container: $("graph"),
  engine: { call: (op, args) => session.run(op, args) },
  commands: async () => {},
  status: (message) => say(message, true),
  selection: () => pickedInGraph(),
  explore: false,
});

$("show-graph").addEventListener("click", () => show("graph", true));
$("show-table").addEventListener("click", () => show("table", true));

/** Show the result as `view`; `chosen` by the person, who then gets it again next time. */
function show(view, chosen = false) {
  if (!shown) return;
  if (chosen) wanted = view;
  shown.view = view;
  for (const name of ["graph", "table"]) {
    $(name).hidden = name !== view;
    $(`show-${name}`).setAttribute("aria-pressed", String(name === view));
  }
  $("empty").hidden = true;
  if (view === "graph") drawGraph();
  else drawTable();
  showKey();
  if (!picked) about();
}

// ---------------------------------------------------------------- running

let running = null;
/** Run `sql` and show what comes back: resolves to the reply, or to {error}, which the editor shows at the statement. */
async function run(sql) {
  const started = performance.now();
  const reply = session.run("query", { sql, rows: PAGE });
  running = reply;
  busy(started);
  try {
    const got = await reply;
    if (got.columns?.length) await take(sql, got);
    else {
      say("Done");
      describe();
    }
    return got;
  } catch (error) {
    say(error.kind === "cancelled" ? "Stopped" : "That did not run");
    return { error };
  } finally {
    if (running === reply) {
      running = null;
      idle();
    }
  }
}

let ticking = 0;
/** While a query runs: how long it has, and Stop where the engine can (not in a browser). */
function busy(started) {
  clearInterval(ticking);
  const tick = () => {
    const s = (performance.now() - started) / 1000;
    if (s >= 0.3) say(`Running, ${s.toFixed(1)} s`);
  };
  ticking = setInterval(tick, 100);
  $("run").disabled = !session.canCancel;
  if (session.canCancel) $("run-word").textContent = "Stop";
  document.body.dataset.running = "true";
}
function idle() {
  clearInterval(ticking);
  $("run").disabled = false;
  $("run-word").textContent = "Run";
  delete document.body.dataset.running;
}
$("run").addEventListener("click", () => {
  if (running) session.cancel(running);
  else window.ursaConsole.editor?.runCurrent();
});
$("run-keys").textContent = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent) ? "⌘↵" : "Ctrl ↵";

function say(words, wrong = false) {
  $("said").textContent = words;
  $("said").classList.toggle("wrong", wrong);
}

/** A result with columns takes the place of the last one. */
async function take(sql, reply) {
  const was = shown;
  shown = { sql, reply, view: null, graph: null, table: null, rows: new Map(), read: 0 };
  if (was?.reply.result) session.run("close", { result: was.reply.result }).catch(() => {});
  $("table").replaceChildren();
  picked = null;
  $("show-table").disabled = false;
  $("show-graph").disabled = !reply.graph;
  $("show-graph").title = reply.graph ? "" : "A graph needs rows that are nodes, edges or paths";
  say(`${count(reply.rows, "row")} · ${reply.ms < 1 ? "under 1" : number(Math.round(reply.ms))} ms`);
  show(reply.graph && wanted === "graph" && !guessed(reply) ? "graph" : "table");
}

const KEYS = new Set(["node", "src", "dst", "seed"]);
const ENDS = /^(src|dst|source|target|from|to|seed|id|node)$/i;
/**
 * Whether a result is a graph only by a guess: two columns that could be
 * nodes' ids, though nothing says they are (a city and its country). It opens
 * as a table, and Graph is there to press.
 */
const guessed = ({ graph, columns }) => graph === "edges" && !columns.some((c) => KEYS.has(c.metadata?.["ursa.role"]) || ENDS.test(c.name));

// ---------------------------------------------------------------- the result as a graph

/** `name` in a clause: quoted only where it has to be, since the drawing calls the column by what the clause says. */
const quoted = (name) => (/^[a-z_][a-z0-9_]*$/.test(name) ? name : `"${name.replace(/"/g, '""')}"`);

async function drawGraph() {
  const mine = shown;
  if (mine.graph) return markInGraph();
  mine.graph = "drawing";
  const { reply } = mine;
  const by = reply.graph === "nodes" ? encoding(reply.columns, tableFromIPC(reply.arrow)) : {};
  const text = [by.size && `SIZE BY ${quoted(by.size)}`, by.color && `COLOR BY ${quoted(by.color)}`, by.label && `LABEL BY ${quoted(by.label)}`].filter(Boolean).join(" ");
  const open = (args) => session.run("graph.open", args);
  let sent;
  try {
    // What the columns were read as may be more than the engine can draw by (a column twice, say): then as it draws it.
    sent = await open({ text, result: reply.result }).catch((e) => (text && e.kind !== "crash" ? open({ result: reply.result }) : Promise.reject(e)));
  } catch (e) {
    if (shown !== mine) return;
    mine.graph = "failed";
    $("show-graph").disabled = true;
    $("show-graph").title = e.message;
    show("table");
    say(`${count(reply.rows, "row")}, not drawn: ${e.message}`);
    return;
  }
  if (shown !== mine) return;
  const drawn = await pane.showSent(sent);
  if (shown !== mine) return;
  mine.graph = drawn.ok ? "drawn" : "failed";
  if (!drawn.ok && drawn.error) say(drawn.error, true);
  showKey();
  markInGraph();
}

/** What the drawing's colours and sizes mean, in words, and how much of it there is. */
function showKey() {
  const legend = shown?.view === "graph" && shown.graph === "drawn" ? pane.view()?.legendOf() : null;
  $("key").hidden = !legend;
  if (!legend) return;
  const means = el("div", "core-key-means");
  const colors = el("ul", "", "", { "aria-label": `Colour: ${legend.color}` });
  for (const { swatch, label } of legend.colors) {
    const li = el("li");
    li.append(el("span", `swatch ${swatch}`, "", { "aria-hidden": "true" }), el("span", "", label));
    colors.append(li);
  }
  // Groups an algorithm numbered: the numbers say nothing, that they are groups does.
  const numbered = legend.colors.length && legend.colors.every((c) => c.swatch === "other" || /^\d+$/.test(c.label));
  if (numbered) means.append(el("span", "core-key-size", `Each colour is one ${legend.color}`));
  else if (legend.colors.length) means.append(colors);
  if (legend.size) means.append(el("span", "core-key-size", `Bigger means higher ${legend.size}`));
  if (legend.weight) means.append(el("span", "core-key-size", `Thicker means higher ${legend.weight}`));
  $("key").replaceChildren(means, el("span", "core-key-count", `${count(legend.nodes, "node")} · ${count(legend.edges, "edge")}`));
}

// ---------------------------------------------------------------- the result as a table

function drawTable() {
  const mine = shown;
  if (!mine.table) {
    const { reply } = mine;
    const fetch = (offset, rows) => session.run("fetch", { result: reply.result, offset, rows }).then((r) => r.arrow);
    mine.table = createTable({ container: $("table"), columns: reply.columns, rows: reply.rows, first: reply.arrow, fetch, label: "Result" });
    mine.table.on("row", (row) => shown === mine && pickedInTable(row));
    mine.table.on("error", (e) => say(e.kind === "not_found" ? "These rows have gone from memory. Run the query again." : e.message, true));
  }
  markInTable();
}

// ---------------------------------------------------------------- the selection

/** The column that says which node a row is, where rows are nodes: its index, or -1. */
const keyColumn = ({ reply }) => (reply.graph === "nodes" ? keyOf(reply.columns) : -1);
const keyOf = (columns) => {
  const role = columns.findIndex((c) => c.metadata?.["ursa.role"] === "node");
  if (role >= 0) return role;
  const named = columns.findIndex((c) => c.name.toLowerCase() === "id");
  return named >= 0 ? named : columns.findIndex((c) => c.name.toLowerCase() === "node");
};

/** The row of the node `key`, or null: read as far as it takes. */
async function rowOf(result, key) {
  const c = keyColumn(result);
  if (c < 0) return null;
  while (!result.rows.has(key) && result.read < result.reply.rows) {
    const part = result.read === 0 ? result.reply.arrow : (await session.run("fetch", { result: result.reply.result, offset: result.read, rows: 10 * PAGE })).arrow;
    const rows = tableFromIPC(part);
    const keys = rows.getChildAt(c);
    for (let i = 0; i < rows.numRows; i++) {
      const at = String(keys.get(i));
      if (!result.rows.has(at)) result.rows.set(at, { row: result.read + i, values: rows.get(i) });
    }
    if (!rows.numRows) break;
    result.read += rows.numRows;
  }
  return result.rows.get(key) ?? null;
}

/** Set while the page itself marks a view, which then says what it was told. */
let marking = false;

async function pickedInGraph() {
  if (marking) return;
  const mine = shown;
  const { nodes, edge } = pane.view().selected();
  const node = nodes.at(-1);
  if (!node && !edge) {
    picked = null;
    return about();
  }
  if (!node) {
    picked = { from: "graph", key: null, row: null, title: `${edge.from} – ${edge.to}`, kind: "edge", fields: edge.values.map(([name, text]) => ({ name, text })) };
    return about();
  }
  const pick = { from: "graph", key: node.key, row: null, title: node.name ?? node.key, kind: "node", edges: node.degree, fields: node.values.map(([name, text]) => ({ name, text })) };
  picked = pick;
  about();
  // Its row in the result; or, where rows are not nodes, in the graph's own tables.
  try {
    const row = await rowOf(mine, node.key);
    if (picked !== pick) return;
    if (row) {
      pick.row = row.row;
      pick.fields = mine.reply.columns.map((c) => ({ name: c.name, type: c.type, text: plain(row.values[c.name]) }));
    } else {
      const { columns, rows } = await session.run("graph.inspect", { node: node.slot, key: node.key });
      if (picked !== pick || !rows?.length) return;
      pick.fields = columns.map((c, i) => ({ name: c.name, type: c.numeric ? "Float64" : null, text: rows[0][i] }));
    }
    about();
  } catch (e) {
    // (The drawing's own values stay.)
    console.warn(e);
  }
}

const plain = (v) => (v === null || v === undefined ? null : String(v));

function pickedInTable({ row, ready, fields }) {
  if (marking || !ready) return;
  const c = keyColumn(shown);
  const key = c < 0 ? null : fields[c].text;
  picked = { from: "table", key, row, title: key ?? `Row ${number(row + 1)}`, kind: key === null ? "row" : "node", fields: fields.map((f) => ({ name: f.name, type: f.fullType, text: f.text })) };
  const node = key !== null && shown.graph === "drawn" ? nodeOf(key) : null;
  if (node) picked.title = node.name ?? key;
  about();
}
const nodeOf = (key) => pane.view()?.nodesOf([key]).get(key) ?? null;

/** The selection made in the table, in the graph. */
function markInGraph() {
  const view = pane.view();
  if (!view || shown.graph !== "drawn") return;
  const at = picked?.key == null ? null : nodeOf(picked.key);
  const now = view.selected();
  if (at ? now.nodes.length === 1 && now.nodes[0].slot === at.slot : !now.nodes.length && !now.edge) return;
  if (!at && picked?.from === "graph") return;
  marking = true;
  if (at) view.selectFound([at.slot]);
  else view.clearSelection();
  marking = false;
}
/** The selection made in the graph, in the table. */
function markInTable() {
  marking = true;
  if (picked?.row != null) shown.table.showRow(picked.row);
  else shown.table.clearRow();
  marking = false;
}
document.querySelector(".core-result").addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || shown?.view !== "table" || !picked) return;
  picked = null;
  shown.table.clearRow();
  about();
});

// ---------------------------------------------------------------- what is selected, or what is here

/** The session's tables and graphs, as the last `catalog` said: [{name, columns} | {name, graph: true}]. */
let here = [];

/** Under the query: the selection's values; with none, the data and what to try. */
function about() {
  const box = $("about");
  if (picked) {
    const head = el("h2", `core-picked ${picked.kind}`, picked.title);
    const list = el("dl");
    const add = (name, text, type) => {
      const dd = el("dd", text === null ? "null" : "", text === null ? "NULL" : type ? shownNumber(text, type) : text);
      if (text !== null && dd.textContent !== text) dd.title = text;
      list.append(el("dt", "", name), dd);
    };
    for (const f of picked.fields) if (!(picked.kind === "node" && f.text === picked.title)) add(f.name, f.text ?? null, f.type);
    const edges = picked.edges ?? (picked.key != null && shown.graph === "drawn" ? pane.view().degreeAt(nodeOf(picked.key)?.slot) : null);
    if (edges != null) add("edges shown", String(edges), "Int64");
    box.replaceChildren(head, list);
    return;
  }
  const parts = [];
  if (dataset) parts.push(el("p", "core-note", `${dataset.note}.`));
  if (here.length) {
    const list = el("dl", "core-tables");
    for (const t of here) list.append(el("dt", "", t.name), el("dd", t.graph ? "graph" : "", t.graph ? t.of : t.columns.join(", "), t.graph ? {} : { title: t.columns.join(", ") }));
    parts.push(list);
  } else if (!dataset && session.state === "connected") {
    const p = el("p", "core-note", "No tables yet. Name a file where a table would go, and it is read from the folder ");
    p.append(el("code", "", "ursa serve"), " runs in: ", el("code", "", "FROM 'edges.csv'"));
    parts.push(p);
  }
  if (dataset) {
    const list = el("div", "core-examples", "", { role: "group", "aria-labelledby": "try" });
    list.append(el("h2", "", "Try one", { id: "try" }));
    for (const q of dataset.questions) {
      const button = el("button", "", q.title, { type: "button" });
      if (window.ursaConsole.editor?.text.trim() === q.sql.trim()) button.setAttribute("aria-current", "true");
      button.addEventListener("click", () => ask(q));
      list.append(button);
    }
    parts.push(list);
  }
  if (shown) parts.push(el("p", "core-note", shown.view === "graph" ? "Or select a node to see its row here." : "Or select a row to see it here."));
  box.replaceChildren(...parts);
}

async function describe() {
  const { databases, graphs } = await session.run("catalog");
  here = [
    ...databases.flatMap((d) => d.schemas).flatMap((s) => s.tables.map((t) => ({ name: s.name === "public" || s.name === "main" ? t.name : `${s.name}.${t.name}`, columns: t.columns.map((c) => c.name) }))),
    ...graphs.map((g) => ({ name: g.name, graph: true, of: g.error ?? `graph of ${[...new Set([...(g.vertices ?? []), ...(g.edges ?? [])].map((t) => t.table))].join(" and ")}` })),
  ];
  if (dataset?.tables) here = dataset.tables.map((name) => here.find((t) => t.name === name)).filter(Boolean);
  if (!picked) about();
}

/** Put a ready-made question in the query box, and run it. */
async function ask(question) {
  // Each question is shown as what it is best seen as, whatever the last was.
  wanted = "graph";
  const { editor } = window.ursaConsole;
  editor.setText(question.sql);
  await editor.runCurrent();
  // (On a phone the result is above: bring it back.)
  if (matchMedia("(max-width: 760px)").matches) $("result").scrollIntoView({ block: "start", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
}

// ---------------------------------------------------------------- with nothing to show

function empty(what, note, examples = false) {
  if (shown) return;
  const box = $("empty");
  box.replaceChildren(el("h1", "", what), ...(note ? [el("p", "", note)] : []));
  if (examples) {
    const list = el("nav", "core-start", "", { "aria-label": "Examples" });
    list.append(...DATASETS.map((d) => item(d.title, d.note, `?dataset=${d.id}`, false)));
    box.append(list);
  }
  box.hidden = false;
}

// ---------------------------------------------------------------- start

const editorReady = new Promise((done) => $("editor-body").addEventListener("ursa:editor", done, { once: true }));

/** Put `dataset`'s files and definitions in the session. */
async function load() {
  await Promise.all(
    dataset.files.map(async (name) => {
      const response = await fetch(`/usecases/console-${dataset.id}/${name}`);
      if (!response.ok) throw new Error(`${name}: ${response.status}`);
      await session.run("addFile", { name }, { parts: [{ name: "file", kind: "bytes", bytes: await response.arrayBuffer() }] });
    }),
  );
  await session.run("query", { sql: dataset.setup, rows: 0 });
}

let opened = false;
session.on("connect", async () => {
  try {
    if (dataset) await load();
    await describe();
    await editorReady;
    if (!opened && dataset) await ask(dataset.questions[0]);
    else if (!dataset) empty("Your data, as a graph", "Write a query and run it, or start with an example.", true);
    opened = true;
    if (!running) $("run").disabled = false;
    document.documentElement.dataset.console = "ready";
  } catch (e) {
    empty(`${dataset?.title ?? "The session"} did not load`, `${e.message}. Reload the page to try again.`);
    document.documentElement.dataset.console = "problem";
  }
});
session.on("state", ({ state, reason }) => {
  if (state === "reconnecting") {
    $("run").disabled = true;
    say(`Not connected: ${reason ?? "trying again"}`, true);
  } else if (state === "connected") say("");
});
session.onEvent("catalog", () => {
  if (opened && !dataset) describe().catch(() => {});
});

window.ursaConsole = {
  session,
  run,
  dataset,
  pane,
  /** What the page shows, for the tests: {view, graph, rows, picked, size, color}. */
  state: () => ({ view: shown?.view ?? null, graph: shown?.graph ?? null, rows: shown?.reply.rows ?? null, picked, legend: shown?.graph === "drawn" ? pane.view().legendOf() : null }),
};
$("run").disabled = true;
empty(dataset ? `Loading ${dataset.title}` : "Connecting", "");
about();
session.start({ own: Boolean(dataset) });
