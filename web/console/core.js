// The Console's core (design/console.md §6.1), the page at /console/: four
// things and one loop.
//
//   data       the session's tables and graphs, read from its catalog
//   query      one box of SQL, and Run
//   result     what came back, as a graph and as a table
//   selection  the node, edge or row picked in either, with its values
//
// The result has the whole window. The rest lies over it and can be put away
// (core-layout.js): the query, the data and what ran before (core-history.js)
// at the left, the selection at the right.
//
// Everything else the full Console has (/console/full/) comes back on top of
// this, a layer at a time.
//
// - It is the same for any data, and says nothing about the data that the
//   session did not: what is listed is `catalog`'s. A table or graph in the
//   list, pressed, is queried (look()). Example data, and the menu it is
//   picked from, are a layer around this page (demos.js), which starts it.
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
import { encoding } from "./encoding.js";
import { createLayout } from "./core-layout.js";
import { bare, newHistory, onHistory, ran, readHistory, when } from "./core-history.js";

export { session };

const $ = (id) => document.getElementById(id);
export const el = (tag, className = "", words = "", attrs = {}) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (words) node.textContent = words;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
};
const number = (n) => n.toLocaleString("en-US");
const count = (n, one) => `${number(n)} ${n === 1 ? one : `${one}s`}`;

// ---------------------------------------------------------------- the views

/** The last result: {reply, sql, view, graph (as drawn: "drawn", "failed", or null), rowOf, table}, or null. */
let shown = null;
/** The view asked for, kept from one result to the next that has it. */
let wanted = "graph";
/** The view what look() runs opens as, whatever is wanted: a table as a table. */
let once = null;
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

const layout = createLayout({ pane });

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
  about();
  history();
  // (Its canvas has its size back a frame after it is shown.)
  if (view === "graph") requestAnimationFrame(() => requestAnimationFrame(layout.measure));
  else layout.measure();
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
    say(error.kind === "cancelled" ? "Stopped" : "That did not run", error.kind !== "cancelled");
    // (The editor says why, at the statement.)
    if (error.kind !== "cancelled") layout.set("query", true);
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
  window.ursaConsole.runs++;
  shown = { sql, reply, view: null, graph: null, table: null, rows: new Map(), read: 0 };
  if (was?.reply.result) session.run("close", { result: was.reply.result }).catch(() => {});
  $("table").replaceChildren();
  picked = null;
  $("show-table").disabled = false;
  $("show-graph").disabled = !reply.graph;
  $("show-graph").title = reply.graph ? "" : "A graph needs rows that are nodes, edges or paths";
  say(`${count(reply.rows, "row")} · ${reply.ms < 1 ? "under 1" : number(Math.round(reply.ms))} ms`);
  show(reply.graph && (once ?? wanted) === "graph" && !guessed(reply) ? "graph" : "table");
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
  if (mine.graph) return void requestAnimationFrame(() => requestAnimationFrame(() => shown === mine && mine.view === "graph" && markInGraph()));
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
  layout.peek();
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
  layout.peek();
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
  deselect();
});
/** Nothing is selected, in either view. */
function deselect() {
  picked = null;
  marking = true;
  pane.view()?.clearSelection();
  shown?.table?.clearRow();
  marking = false;
  about();
}

// ---------------------------------------------------------------- the panels

/** What is selected, at the right, while something is. */
function about() {
  $("picked").hidden = !picked;
  if (!picked) {
    $("picked").replaceChildren();
    return layout.pickedAt(null);
  }
  const list = el("dl");
  const add = (name, text, type) => {
    const dd = el("dd", text === null ? "null" : "", text === null ? "NULL" : type ? shownNumber(text, type) : text);
    if (text !== null && dd.textContent !== text) dd.title = text;
    list.append(el("dt", "", name), dd);
  };
  for (const f of picked.fields) if (!(picked.kind === "node" && f.text === picked.title)) add(f.name, f.text ?? null, f.type);
  const edges = picked.edges ?? (picked.key != null && shown.graph === "drawn" ? pane.view().degreeAt(nodeOf(picked.key)?.slot) : null);
  if (edges != null) add("edges shown", String(edges), "Int64");
  const close = el("button", "core-close", "", { type: "button", "aria-label": "Close", title: "Close (Esc)" });
  close.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 4 8 8m0-8-8 8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>';
  close.addEventListener("click", deselect);
  const head = el("div", "core-picked-head");
  head.append(el("h2", `core-picked ${picked.kind}`, picked.title), close);
  $("picked").replaceChildren(head, list);
  layout.pickedAt(picked.from === "graph" && picked.key != null ? pane.view().nodePlace(picked.key) : null);
}

/** The session's tables and graphs, as the last `catalog` said: [{name, path, of, graph?, error?}]; and whether it has said. */
let here = [];
let known = false;

/** The data: the session's graphs, then its tables. */
function data() {
  const parts = [];
  for (const [name, all] of [["Graphs", here.filter((t) => t.graph)], ["Tables", here.filter((t) => !t.graph)]]) {
    if (all.length) parts.push(el("h2", "", name), ...all.map(entry));
  }
  if (!here.length && known) parts.push(el("h2", "", "No tables or graphs yet"));
  $("data").replaceChildren(...parts);
}

/** What ran, newest first: one pressed goes back in the query box. */
function history() {
  const all = ran();
  const text = bare(window.ursaConsole.editor?.text ?? "");
  const current = all.find((e) => bare(e.summary) === text);
  const how = (e) => {
    if (e.state === "running") return "running";
    if (e.error) return e.error === "cancelled" ? "stopped" : "did not run";
    return e.rows == null ? "done" : count(e.rows, "row");
  };
  const list = all.map((e) => {
    const sql = bare(e.summary);
    const button = el("button", "", "", { type: "button", title: sql, ...(e === current ? { "aria-current": "true" } : {}) });
    const words = [when(e), how(e)];
    if (e.client?.kind === "agent") words.push(e.client.name);
    if (e.result && e.result === shown?.reply.result && e.client?.id === session.hello?.client?.id) words.push("on screen");
    button.append(el("b", "", sql.split("\n").slice(0, 2).join("\n")), el("span", e.error && e.error !== "cancelled" ? "wrong" : "", words.join(" · ")));
    button.disabled = Boolean(e.truncated);
    button.addEventListener("click", () => {
      written.add(sql);
      window.ursaConsole.editor.setText(sql);
      layout.set("query", true);
      say(`Ran at ${when(e)} · ${how(e)}`);
      if (layout.phone()) layout.set("history", false);
    });
    return button;
  });
  // (What has the keyboard keeps it.)
  const had = [...$("history").querySelectorAll("button")].indexOf(document.activeElement);
  $("history").replaceChildren(el("h2", "", list.length ? "History" : "Nothing has run yet"), ...list);
  if (had >= 0) $("history").querySelectorAll("button")[had]?.focus();
}
onHistory(history);

/** The query's first line, for when it is minimized. */
function line() {
  const lines = window.ursaConsole.editor.text.trim().split("\n");
  $("query-line").textContent = lines[0] ? lines[0] + (lines.length > 1 ? " …" : "") : "Write a query";
}
$("editor-body").addEventListener("ursa:change", () => {
  line();
  history();
});

/** A table or graph in the list: press it to query it. */
function entry(t) {
  const button = el("button", "", "", { type: "button", title: t.error ?? sqlOf(t) });
  button.append(el("b", "", t.name), el("span", t.error ? "wrong" : "", t.error ?? t.of));
  button.disabled = Boolean(t.error);
  button.addEventListener("click", () => look(t));
  return button;
}

/** The query of a table or graph in the list: its first rows, or its first edges, which draw. */
const sqlOf = ({ path, graph }) => `SELECT *\nFROM ${[...path, ...(graph ? ["edges"] : [])].map(quoted).join(".")}\nLIMIT ${graph ? PAGE : 100}`;

/** The queries look() wrote: one of them in the box gives way to the next; what a person wrote does not. */
const written = new Set([""]);

/** Query a table or graph in the list, in the query box. */
async function look(t) {
  if (!t || running) return;
  const { editor } = window.ursaConsole;
  const sql = sqlOf(t);
  once = t.graph ? "graph" : "table";
  const replaces = written.has(editor.text.trim());
  written.add(sql);
  try {
    if (replaces) {
      editor.setText(sql);
      await editor.runCurrent();
    } else {
      // (What is there needs its end marked, to be a statement of its own.)
      const text = editor.text.trimEnd();
      if (!text.endsWith(";")) editor.setText(`${text}${text.split("\n").at(-1).includes("--") ? "\n" : ""};`);
      await editor.insert(sql, { statement: true, run: true, focus: false });
    }
  } finally {
    once = null;
  }
  // (On a phone the list covers the result.)
  if (layout.phone()) layout.set("data", false);
}

async function describe() {
  const { databases, graphs } = await session.run("catalog");
  here = [
    ...graphs.map((g) => ({ name: g.name, path: [g.name], graph: true, error: g.error, of: [...new Set([...(g.vertices ?? []), ...(g.edges ?? [])].map((t) => t.table))].join(", ") })),
    // (`explorer` is the drawing's own, for the full Console: not data.)
    ...databases.flatMap((d) => d.schemas).filter((s) => s.name !== "explorer").flatMap((s) =>
      s.tables.map((t) => {
        const path = s.name === "public" || s.name === "main" ? [t.name] : [s.name, t.name];
        return { name: path.join("."), path, of: t.columns.map((c) => c.name).join(", ") };
      }),
    ),
  ];
  known = true;
  data();
}

// ---------------------------------------------------------------- with nothing to show

function empty(what, note = "") {
  if (shown) return;
  $("empty").replaceChildren(el("h1", "", what), ...(note ? [el("p", "", note)] : []));
  $("empty").hidden = false;
}

// ---------------------------------------------------------------- start

const editorReady = new Promise((done) => $("editor-body").addEventListener("ursa:editor", done, { once: true }));

let opened = false;
/**
 * Start on the session every client shares, or with `own` on one of this
 * page's own. `load` is run at each connection, before anything else, to put
 * data in it; `open({here, look})` once, when the page is ready.
 */
export function start({ own = false, load = null, open = null } = {}) {
  $("editor-body").dataset.keep = String(!own);
  $("run").disabled = true;
  empty(load ? "Loading" : "Connecting");
  session.on("connect", async () => {
    try {
      newHistory();
      await load?.();
      await readHistory({ loaded: Boolean(load) });
      await describe();
      await editorReady;
      line();
      history();
      if (!opened && open) await open({ here, look });
      empty("No result yet", here.length ? "Write a query, or open Data and pick a graph or table." : "Write a query to see its result.");
      opened = true;
      if (!running) $("run").disabled = false;
      document.documentElement.dataset.console = "ready";
    } catch (e) {
      empty("The data did not load", `${e.message}. Reload the page to try again.`);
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
    if (opened) describe().catch(() => {});
  });
  session.start({ own });
}

window.ursaConsole = {
  session,
  run,
  pane,
  /** How many results there have been. */
  runs: 0,
  /** What the page shows, for the tests: {view, graph, rows, picked, legend}. */
  state: () => ({ view: shown?.view ?? null, graph: shown?.graph ?? null, rows: shown?.reply.rows ?? null, picked, legend: shown?.graph === "drawn" ? pane.view().legendOf() : null }),
};
