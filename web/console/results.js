// The Results panel (URSA-14, design/console.md §6): each result in a tab of
// its own, as a table, as a graph when its columns say it can be one, and as
// its plan.
//
//   import { createResults } from "/console/results.js";
//   const results = createResults({ mount: panels.results, session });
//   await results.run("SELECT * FROM pagerank(karate)");   // the editor's Run
//   results.setCommandsSink(fn);                            // History (URSA-17)
//
// - run(sql) sends `query {sql, rows}`. A result with columns opens a tab,
//   labelled with its statement (shortened) and its row count; a statement
//   with none (CREATE, SET) says its notices over the tabs instead. A tab
//   is closed with its ×, or Delete on it, which sends `close {result}`:
//   the session frees it.
// - The tabs are the ARIA tabs pattern: one focus stop, the arrow keys, Home
//   and End move between them (and show the one they reach), Delete closes.
//   Each tab's own tabs show the result as a Table (table.js: paged with
//   `fetch`, typed, sortable, copyable), a Graph and a Plan (`explain`).
// - The Graph view is offered when `query` says by which rule the result is
//   a graph (its `graph`: the engine decides, from the columns). The page has
//   one graph pane (graph-pane.js: graph.js draws one view at a time), which
//   moves to the tab whose Graph view is shown, and draws its result there
//   with `graph.open {result}`. Its commands (a double-click's `.expand 33`)
//   go to the commands sink: History (history.js) takes it (setCommandsSink)
//   and lists them, grouped under their drawing; without History, a small
//   list under the graph keeps them. Either way they run in the pane.
// - The Inspector (URSA-23, inspector.js) takes the selection:
//   setInspector(element) docks the graph pane's inspector there (given before
//   the first drawing), and on("row", fn) hears a table's selected row,
//   fn({tab, row, view, ready, fields}), and on("close", fn) a tab's closing,
//   fn(tab). on("drawing", fn) hears that the graph shown may be another, or
//   changed: a drawing, a step, another tab or view (its metrics, URSA-30).
// - Export writes the whole result with `export {format, result}`, as CSV,
//   Parquet, JSON or Arrow, downloaded as a file.
// - The session keeps 16 results, within 256 MB: a tab whose result has gone
//   (`not_found`, from fetch, export or graph.open) says so and offers to run
//   its statement again, in its place.
// - Paired mode (§4.8, C4: a human and an agent in one session), with the
//   session's `graphs` capability: a result's first drawing opens a graph
//   tab of its own (`graph.open {result, new: true}`), whose id the tab
//   keeps and names in every graph op (explore, find, inspect, notShown,
//   close), and `graph.focus` when it is shown. Leaving a tab keeps its
//   drawing (the pane's snapshotState: positions, camera, selections), and
//   coming back puts it back with no engine call (showSent, restoreState).
//   An agent's graph tabs are tabs here too, with a mint dot (yours are
//   violet), drawn with `graph.open {graph}`. Another client's change to a
//   tab never redraws it: a shown tab says "Claude changed this graph ·
//   Update", a hidden one gets an unread dot. A tab the session closed (it
//   keeps 8) says so. The agent's selection is drawn as dashed mint halos,
//   with "Claude is looking at 3" beside it and a legend; the user's own
//   selection goes to the session (`selection.set`).
// - Proposals (URSA-94), for the Record: previewProposal(p) shows its tab
//   and draws its delta as ghosts, with a banner (Apply, Exit preview; Esc
//   leaves it); a `.graph` proposal's new graph is shown in a tab of its own
//   meanwhile. exitPreview(), applyProposal(p) (the change is drawn: the one
//   agent change the human chose), showGraph(id), and on("preview", fn).
// - For the log layout (URSA-95): openResult(entry) opens a tab on a result
//   the session keeps that this page did not run (an agent's, or this page's
//   before a reload), and command(line) runs a graph command (`.graph …` in a
//   tab of its own; `.expand 2` and the rest on the graph drawn).
// - Query parameters (URSA-166, params.js): runParams(text) runs a statement
//   with `-- @param` lines, and gives its tab their controls; a change runs it
//   again and draws it in the same graph tab, with the nodes and the camera
//   where they were. "redrawn" is heard after each, fn(tab).
import { tableFromIPC } from "./vendor/arrow.mjs";
import { createTable, PAGE } from "./table.js";
import { createPane, PANE_COMMANDS } from "/graph-pane.js";
import { besideBox } from "/graph-labels.js";
import { paired } from "./paired.js";
import { filled, firstValues, holdPicture, holdPlaces, loadChoices, mountParams, parseParams, valuesText } from "./params.js";
import { drawingOf } from "/graph-data.js";
import { readResult } from "/ugr.js";

const FORMATS = [
  { format: "csv", name: "CSV", ext: "csv", type: "text/csv" },
  { format: "parquet", name: "Parquet", ext: "parquet", type: "application/vnd.apache.parquet" },
  { format: "json", name: "JSON", ext: "json", type: "application/json" },
  { format: "arrow", name: "Arrow", ext: "arrow", type: "application/vnd.apache.arrow.stream" },
];

/** What each rule draws, for the Graph view's tooltip. */
const RULES = {
  nodes: "its rows as nodes, with the graph's edges among them",
  edges: "each row as an edge",
  path: "its rows as paths",
  rings: "rings around the seeds, by distance",
  pattern: "the matches of its pattern",
  graph: "a property graph",
};

const oneLine = (s) => String(s ?? "").replace(/\s+/g, " ").trim();
const count = (n, one, many = `${one}s`) => `${n.toLocaleString("en-US")} ${n === 1 ? one : many}`;

/** A row count, short, for a tab: 34, 1,000, 100k, 1.2M. */
function compact(n) {
  if (n < 10_000) return n.toLocaleString("en-US");
  if (n < 1_000_000) return `${Math.round(n / 1000)}k`;
  return `${(n / 1_000_000).toFixed(n < 10_000_000 ? 1 : 0)}M`;
}

/** `sql`'s last statement on one line, without its comments: a tab's label. */
export function shorten(sql, max = 34) {
  const statements = sql
    .replace(/--[^\n]*/g, " ")
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .split(";")
    .map((s) => s.replace(/\s+/g, " ").trim())
    .filter(Boolean);
  const last = statements.at(-1) ?? sql.trim();
  return last.length > max ? `${last.slice(0, max - 1).trimEnd()}…` : last;
}

const ICON = {
  close: '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>',
  table: '<svg viewBox="0 0 16 16" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.3"><rect x="2" y="3" width="12" height="10" rx="1.5"/><path d="M2 6.5h12M6 6.5V13"/></g></svg>',
  graph: '<svg viewBox="0 0 16 16" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.3"><path d="M4.5 11 8 4.5l3.5 6.5M4.5 11h7"/></g><g fill="currentColor"><circle cx="8" cy="4.5" r="1.9"/><circle cx="4.5" cy="11" r="1.9"/><circle cx="11.5" cy="11" r="1.9"/></g></svg>',
  plan: '<svg viewBox="0 0 16 16" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"><path d="M3 3.5h7M5 7h7M7 10.5h6M3 3.5v3.5h2M5 7v3.5h2"/></g></svg>',
  download: '<svg viewBox="0 0 16 16" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2.5v8M4.8 7.5 8 10.7l3.2-3.2M3 13.5h10"/></g></svg>',
  chevron: '<svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3 4.5 6 7.5 9 4.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  again: '<svg viewBox="0 0 16 16" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 8a4.5 4.5 0 1 1-1.3-3.2M12.5 2.8v2.4h-2.4"/></g></svg>',
};

const el = (tag, className, attrs = {}, html) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  if (html !== undefined) node.innerHTML = html;
  return node;
};

/**
 * The ARIA tabs pattern on `list`'s `[role=tab]`s: one focus stop, the arrow
 * keys and Home and End move to a tab and show it (`show(tab)`).
 */
function rovingTabs(list, show, { remove } = {}) {
  list.addEventListener("keydown", (e) => {
    const tabs = [...list.querySelectorAll('[role="tab"]:not([hidden])')];
    const at = tabs.indexOf(document.activeElement);
    if (at < 0) return;
    let next = null;
    if (e.key === "ArrowRight") next = tabs[(at + 1) % tabs.length];
    else if (e.key === "ArrowLeft") next = tabs[(at - 1 + tabs.length) % tabs.length];
    else if (e.key === "Home") next = tabs[0];
    else if (e.key === "End") next = tabs.at(-1);
    else if ((e.key === "Delete" || e.key === "Backspace") && remove) {
      e.preventDefault();
      remove(tabs[at]);
      return;
    } else return;
    e.preventDefault();
    show(next);
    next.focus();
  });
}

/** The Results panel in `mount`: see the top of this file. */
export function createResults({ mount, session }) {
  // What other panels hear: "row" (a table's selected row), "close" (a tab closed),
  // "redrawn" and "drawing" (the graph shown may be another, or changed).
  const listeners = { row: new Set(), close: new Set(), redrawn: new Set(), drawing: new Set() };
  const emit = (name, value) => listeners[name].forEach((fn) => fn(value));
  /** Where the graph pane docks its inspector (setInspector), or null: it floats. */
  let inspectorDock = null;

  // ---------------------------------------------------------------- markup

  mount.replaceChildren();
  const root = el("div", "rs");
  const bar = el("div", "rs-bar");
  const tablist = el("div", "rs-tabs", { role: "tablist", "aria-label": "Results" });
  bar.append(tablist);
  const message = el("div", "rs-message", { hidden: "" });
  const messageText = el("span", "rs-message-text");
  const messageClose = el("button", "rs-icon", { type: "button", "aria-label": "Dismiss", title: "Dismiss" }, ICON.close);
  messageClose.addEventListener("click", () => showMessage(null));
  message.append(el("span", "rs-message-mark", { "aria-hidden": "true" }), messageText, messageClose);
  const panels = el("div", "rs-panels");
  const empty = el("div", "rs-empty");
  empty.innerHTML = `
    <div class="rs-empty-art" aria-hidden="true">${ICON.table}${ICON.graph}${ICON.plan}</div>
    <p class="rs-empty-what">No results yet</p>
    <p>Run a query, and its result opens here in a tab of its own: a table of every row, its graph when its columns make one, and its plan.</p>`;
  const live = el("span", "visually-hidden", { role: "status" });
  root.append(bar, message, panels, empty, live);
  mount.append(root);

  const say = (text) => {
    live.textContent = "";
    // A change a screen reader hears, though the words repeat.
    requestAnimationFrame(() => (live.textContent = text));
  };

  /** The line over the tabs: a statement's notices, or what went wrong. */
  function showMessage(m) {
    message.hidden = !m;
    if (!m) return;
    message.dataset.kind = m.kind;
    // The whole of it is shown beside this panel: the stage layout says it once (stage.css).
    message.toggleAttribute("data-elsewhere", Boolean(m.elsewhere));
    messageText.textContent = m.text;
    message.setAttribute("role", m.kind === "error" ? "alert" : "status");
  }

  // ---------------------------------------------------------------- tabs

  /** The open tabs, in order. */
  const tabs = [];
  let selected = null;
  let made = 0;

  function update() {
    empty.hidden = tabs.length > 0;
    bar.hidden = tabs.length === 0;
  }

  /** A tab for `sql`'s result (`reply`, query's result), before `before`. */
  function addTab(sql, reply, before = null) {
    const n = ++made;
    const tab = { n, kind: "result", sql, reply, id: reply.result, view: "table", dropped: false, plan: null, graph: null, owner: paired.me, saved: null, sent: null, behind: null, unread: false };
    const label = shorten(sql);
    tab.label = label;

    // The tab in the tablist.
    const button = el("div", "rs-tab", { role: "tab", id: `rs-tab-${n}`, "aria-controls": `rs-panel-${n}`, "aria-selected": "false", tabindex: "-1", "aria-keyshortcuts": "Delete" });
    button.setAttribute("aria-label", `${label}, ${count(reply.rows, "row")}`);
    button.title = `${sql.trim()}\n${count(reply.rows, "row")} · ${tab.id}`;
    const text = el("span", "rs-tab-label");
    text.textContent = label;
    const rows = el("span", "rs-tab-count");
    rows.textContent = compact(reply.rows);
    tabControls(tab, button, text, rows);

    // Its panel: the views' tabs, the result's numbers, Export; then the views.
    const panel = el("div", "rs-panel", { role: "tabpanel", id: `rs-panel-${n}`, "aria-labelledby": `rs-tab-${n}`, hidden: "" });
    const tools = el("div", "rs-tools");
    const views = el("div", "rs-views", { role: "tablist", "aria-label": `Show ${label} as` });
    const viewTab = (name, title, icon) => {
      const b = el("button", "rs-view-tab", { type: "button", role: "tab", id: `rs-${n}-${name}`, "aria-controls": `rs-${n}-${name}-view`, "aria-selected": "false", tabindex: "-1" }, `${icon}<span>${title}</span>`);
      b.dataset.view = name;
      b.addEventListener("click", () => showView(tab, name));
      views.append(b);
      return b;
    };
    tab.viewTabs = {
      table: viewTab("table", "Table", ICON.table),
      graph: reply.graph ? viewTab("graph", "Graph", ICON.graph) : null,
      plan: viewTab("plan", "Plan", ICON.plan),
    };
    if (reply.graph) tab.viewTabs.graph.title = `Draw it as a graph: ${RULES[reply.graph] ?? reply.graph} (rule: ${reply.graph})`;
    rovingTabs(views, (b) => showView(tab, b.dataset.view));

    const meta = el("span", "rs-meta");
    const ms = reply.ms < 10 ? reply.ms.toFixed(1) : Math.round(reply.ms).toLocaleString("en-US");
    meta.innerHTML = `<b></b> <span class="sep">·</span> <span></span> <span class="sep">·</span> <span></span> <span class="sep">·</span> <span class="rs-id"></span>`;
    const [b, s1, s2, idText] = meta.querySelectorAll("b, span:not(.sep)");
    b.textContent = count(reply.rows, "row");
    s1.textContent = count(reply.columns.length, "column");
    s2.textContent = `${ms} ms`;
    idText.textContent = tab.id;
    idText.title = "The session keeps this result by this id, for fetch, export and graph.open";

    // Export: a button that opens its four formats.
    const exporter = el("div", "rs-export");
    const toggle = el("button", "rs-button", { type: "button", "aria-expanded": "false", "aria-controls": `rs-${n}-formats`, "aria-haspopup": "true" }, `${ICON.download}<span>Export</span>${ICON.chevron}`);
    const menu = el("div", "rs-formats", { id: `rs-${n}-formats`, role: "group", "aria-label": "Export as", hidden: "" });
    for (const f of FORMATS) {
      const item = el("button", "rs-format", { type: "button" });
      item.dataset.format = f.format;
      item.innerHTML = `<span>${f.name}</span><span class="ext">.${f.ext}</span>`;
      item.addEventListener("click", () => {
        openMenu(false);
        toggle.focus();
        exportAs(tab, f);
      });
      menu.append(item);
    }
    const openMenu = (open) => {
      menu.hidden = !open;
      toggle.setAttribute("aria-expanded", String(open));
      if (open) menu.querySelector("button").focus();
    };
    toggle.addEventListener("click", () => openMenu(menu.hidden));
    exporter.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !menu.hidden) {
        e.preventDefault();
        e.stopPropagation();
        openMenu(false);
        toggle.focus();
      }
      if ((e.key === "ArrowDown" || e.key === "ArrowUp") && !menu.hidden) {
        const items = [...menu.querySelectorAll("button")];
        const at = items.indexOf(document.activeElement);
        items[(at + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length].focus();
        e.preventDefault();
      }
    });
    exporter.addEventListener("focusout", (e) => {
      if (!exporter.contains(e.relatedTarget)) openMenu(false);
    });
    exporter.append(toggle, menu);
    tools.append(views, meta, exporter);

    // When the session no longer has the result.
    const gone = el("div", "rs-gone", { hidden: "" });
    const goneText = el("p");
    const again = el("button", "rs-button primary", { type: "button" }, `${ICON.again}<span>Run again</span>`);
    again.addEventListener("click", () => runAgain(tab));
    gone.append(el("span", "rs-gone-mark", { "aria-hidden": "true" }, "!"), goneText, again);
    tab.gone = { box: gone, text: goneText, again };

    const tableView = el("div", "rs-view rs-table-view", { role: "tabpanel", id: `rs-${n}-table-view`, "aria-labelledby": `rs-${n}-table` });
    const graphView = el("div", "rs-view rs-graph-view", { role: "tabpanel", id: `rs-${n}-graph-view`, "aria-labelledby": `rs-${n}-graph`, hidden: "" });
    const planView = el("div", "rs-view rs-plan-view", { role: "tabpanel", id: `rs-${n}-plan-view`, "aria-labelledby": `rs-${n}-plan`, hidden: "" });
    tab.views = { table: tableView, graph: graphView, plan: planView };

    // The graph view: the pane, while it is here, or what it is waiting for.
    const idle = el("div", "rs-idle");
    const idleText = el("p");
    const draw = el("button", "rs-button", { type: "button" }, `${ICON.graph}<span>Draw the graph</span>`);
    draw.addEventListener("click", () => drawGraph(tab));
    idle.append(idleText, draw);
    graphView.append(idle);
    tab.idle = { box: idle, text: idleText, draw };

    panel.append(tools, gone, tableView, graphView, planView);
    tab.panel = panel;

    tab.table = createTable({
      container: tableView,
      columns: reply.columns,
      rows: reply.rows,
      first: reply.arrow,
      label: `${label}: ${count(reply.rows, "row")}`,
      fetch: (offset, rows) => direct("fetch", { result: tab.id, offset, rows }).then((r) => r.arrow),
    });
    tab.table.on("error", (e) => failed(tab, e, "read its rows"));
    tab.table.on("row", (selection) => emit("row", { tab: api(tab), ...selection }));

    tablist.insertBefore(button, before?.button ?? null);
    panels.insertBefore(panel, before?.panel ?? null);
    tabs.splice(before ? tabs.indexOf(before) : tabs.length, 0, tab);
    update();
    return tab;
  }

  /**
   * The parts every tab's button has: the owner's dot before its label
   * (violet yours, mint an agent's), the count after it, its ×, and the
   * unread dot an unseen change sets.
   */
  function tabControls(tab, button, text, rows) {
    const owner = el("span", "rs-tab-owner", { "aria-hidden": "true" });
    owner.dataset.owner = ownerKind(tab.owner);
    const unread = el("span", "rs-tab-unread", { hidden: "", title: "Changed since you last looked" });
    const close = el("span", "rs-tab-close", { "aria-hidden": "true", title: "Close (Delete)" }, ICON.close);
    close.addEventListener("pointerdown", (e) => e.stopPropagation());
    close.addEventListener("click", (e) => {
      e.stopPropagation();
      closeTab(tab);
    });
    button.append(owner, text, rows, unread, close);
    button.addEventListener("click", () => select(tab));
    // A middle click closes, as in a browser.
    button.addEventListener("auxclick", (e) => e.button === 1 && closeTab(tab));
    tab.button = button;
    tab.parts = { owner, text, rows, unread };
  }

  /** Whose a tab is, for its dot: "you", "agent" or "other" (another human). */
  function ownerKind(owner) {
    if (!owner || paired.isMe(owner)) return "you";
    return owner.kind === "agent" ? "agent" : "other";
  }

  /**
   * A tab of a graph tab the session has and this page did not draw from a
   * result (`g`, as `graphs` lists it): an agent's, or a proposal's new
   * graph, previewed (`preview`: it has no tab in the session, and nothing
   * in it can be changed). It has the Graph view only.
   */
  function addGraphTab(g, { preview = false } = {}) {
    const n = ++made;
    const tab = { n, kind: preview ? "preview" : "graph", sql: "", reply: { rows: g.nodes ?? 0, columns: [], graph: "graph" }, id: null, view: "graph", dropped: false, plan: null, graph: preview ? null : g.id, owner: g.owner ?? null, saved: null, sent: null, behind: null, unread: false, title: g.title ?? g.id };
    const button = el("div", "rs-tab rs-graph-tab", { role: "tab", id: `rs-tab-${n}`, "aria-controls": `rs-panel-${n}`, "aria-selected": "false", tabindex: "-1", "aria-keyshortcuts": "Delete" });
    if (preview) button.classList.add("preview");
    const text = el("span", "rs-tab-label");
    const rows = el("span", "rs-tab-count");
    tabControls(tab, button, text, rows);
    const panel = el("div", "rs-panel", { role: "tabpanel", id: `rs-panel-${n}`, "aria-labelledby": `rs-tab-${n}`, hidden: "" });
    const tools = el("div", "rs-tools");
    const meta = el("span", "rs-meta");
    tools.append(meta);
    const graphView = el("div", "rs-view rs-graph-view", { role: "tabpanel", "aria-label": "Graph" });
    const idle = el("div", "rs-idle");
    const idleText = el("p");
    const draw = el("button", "rs-button", { type: "button" }, `${ICON.graph}<span>Draw the graph</span>`);
    draw.addEventListener("click", () => drawGraph(tab, { fresh: true }));
    idle.append(idleText, draw);
    graphView.append(idle);
    tab.idle = { box: idle, text: idleText, draw };
    tab.views = { graph: graphView };
    tab.viewTabs = {};
    tab.meta = meta;
    panel.append(tools, graphView);
    tab.panel = panel;
    labelGraphTab(tab, g);
    tablist.append(button);
    panels.append(panel);
    tabs.push(tab);
    update();
    return tab;
  }

  /** A graph tab's label, count and line, from its entry in `graphs` (`g`). */
  function labelGraphTab(tab, g) {
    // (A statement's own @title stays, whatever the session calls the tab.)
    tab.title = tab.params?.template.title ?? g.title ?? tab.title;
    tab.label = shorten(tab.title, 34);
    tab.reply.rows = g.nodes ?? tab.reply.rows;
    tab.parts.text.textContent = tab.label;
    tab.parts.rows.textContent = compact(tab.reply.rows);
    // (A tab this page opened before a reconnect is another client id's, but still "You".)
    const whose = ownerKind(tab.owner) === "you" || tab.owner?.name === "You" ? "Your" : `${tab.owner?.name ?? "Another client"}'s`;
    const what = tab.kind === "preview" ? `${whose} proposed graph, previewed: nothing is applied yet` : `${whose} graph tab ${tab.graph}`;
    tab.button.setAttribute("aria-label", `${tab.label}, ${count(tab.reply.rows, "node")}, ${whose.toLowerCase()} graph`);
    tab.button.title = `${tab.title}\n${count(tab.reply.rows, "node")}${g.edges != null ? `, ${count(g.edges, "edge")}` : ""} · ${what}`;
    tab.meta.innerHTML = "";
    const b = el("b");
    b.textContent = what;
    const rest = el("span");
    rest.textContent = `${count(tab.reply.rows, "node")}${g.edges != null ? ` · ${count(g.edges, "edge")}` : ""}`;
    tab.meta.append(b, " ", el("span", "sep", {}, "·"), " ", rest);
  }

  /**
   * A result tab's count: its rows, or, while it shows its graph, the nodes
   * the graph has now (a step, or a proposal applied, changes them).
   */
  function countTab(tab) {
    if (tab.kind !== "result") return;
    const nodes = tab.view === "graph" && tab.graph ? paired.graph(tab.graph)?.nodes : undefined;
    tab.parts.rows.textContent = compact(nodes ?? tab.reply.rows);
    const shown = nodes === undefined ? count(tab.reply.rows, "row") : count(nodes, "node");
    tab.button.setAttribute("aria-label", `${tab.label}, ${shown}`);
    tab.button.title = `${tab.sql.trim()}\n${count(tab.reply.rows, "row")}${nodes === undefined ? "" : ` · drawn as ${shown}`} · ${tab.id}`;
  }

  /** Show `tab`'s result. */
  function select(tab) {
    if (!tab) return;
    selected = tab;
    for (const t of tabs) {
      const on = t === tab;
      t.button.setAttribute("aria-selected", String(on));
      t.button.tabIndex = on ? 0 : -1;
      t.panel.hidden = !on;
    }
    tab.button.scrollIntoView({ block: "nearest", inline: "nearest" });
    showView(tab, tab.view);
    emit("drawing");
  }

  /** Show `tab` as its table, its graph or its plan. */
  function showView(tab, name) {
    if (tab.kind !== "result") {
      tab.view = "graph";
      if (tab === selected) return openGraph(tab);
      return Promise.resolve(false);
    }
    if (!tab.viewTabs[name]) name = "table";
    tab.view = name;
    for (const [view, b] of Object.entries(tab.viewTabs)) {
      if (!b) continue;
      const on = view === name;
      b.setAttribute("aria-selected", String(on));
      b.tabIndex = on ? 0 : -1;
      tab.views[view].hidden = !on;
    }
    countTab(tab);
    if (tab !== selected) return Promise.resolve(false);
    emit("drawing");
    if (name === "plan") showPlan(tab);
    return name === "graph" ? openGraph(tab) : Promise.resolve(false);
  }

  /** Close `tab`: the session frees its result. `next`: the tab to show, if it was shown (by default the one beside it). */
  function closeTab(tab, { next: then = undefined } = {}) {
    const at = tabs.indexOf(tab);
    if (at < 0) return Promise.resolve();
    const hadFocus = root.contains(document.activeElement);
    if (previewing?.tab === tab) exitPreview();
    if (drawnFor === tab) {
      // Its graph tab closes with the pane (graph.close {graph}), if it is this page's.
      const graph = tab.graph;
      const open = pane?.isOpen();
      pane?.close();
      // (A drawing still on its way has no open pane yet to close its graph tab with.)
      if (!open && graph && tabbed() && ownerKind(tab.owner) === "you") direct("graph.close", { graph }).catch(() => {});
      drawnFor = null;
      parking.append(paneWrap);
    } else if (tab.graph && ownerKind(tab.owner) === "you") {
      direct("graph.close", { graph: tab.graph }).catch(() => {});
    }
    // An agent's graph tab is the agent's: closing it here only stops showing it.
    if (tab.graph && tab.kind === "graph") dismissed.add(tab.graph);
    tab.graph = null;
    tab.saved = null;
    tabs.splice(at, 1);
    tab.button.remove();
    tab.panel.remove();
    tab.closed = true;
    // A result another client ran (openResult) is theirs: only its tab goes.
    const freed = tab.dropped || !tab.id || tab.borrowed ? Promise.resolve() : direct("close", { result: tab.id }).catch(() => {});
    if (selected === tab) {
      selected = null;
      const next = then === undefined ? tabs[Math.min(at, tabs.length - 1)] : then;
      if (next && !next.closed) select(next);
    }
    if (hadFocus) (selected?.button ?? document.getElementById("results"))?.focus();
    update();
    say(`Closed ${tab.label}`);
    emit("close", api(tab));
    return freed;
  }

  /** The session has no result for `tab`: say so, and offer to run it again. */
  function dropped(tab) {
    if (tab.dropped || tab.closed) return;
    tab.dropped = true;
    tab.button.classList.add("dropped");
    tab.gone.text.innerHTML = "";
    const what = el("b");
    what.textContent = `${tab.id} has gone from the session.`;
    tab.gone.text.append(what, " It was closed, or dropped to keep the session's last 16 results within 256 MB. What is loaded still shows; run the statement again for the rest.");
    tab.gone.box.hidden = false;
    tab.gone.box.setAttribute("role", "alert");
    say(`${tab.id} has gone from the session: run it again`);
  }

  /** An op on `tab`'s result failed. */
  function failed(tab, e, doing) {
    if (e?.kind === "not_found") dropped(tab);
    else if (e?.kind !== "cancelled") showMessage({ kind: "error", text: `Could not ${doing} of ${tab.id}: ${e?.message ?? e}` });
  }

  /** Run `tab`'s statement again, in its place. */
  async function runAgain(tab) {
    const r = await run(tab.sql, { replace: tab });
    return r;
  }

  // ---------------------------------------------------------------- the engine

  const crashed = () => Object.assign(new Error("not connected to the engine"), { kind: "crash", crash: true });
  /** An op straight to the session, not shown in the status bar (a page of rows). */
  const direct = (op, args) => (session.client ? session.client.call(op, args) : Promise.reject(crashed()));

  /**
   * Run `sql`: a tab for its result, or its notices for a statement with no
   * columns. With `replace`, the new tab takes that tab's place. With
   * `errorShownBy` ("editor", or "log"), an error is shown in full there, so the line
   * here only says what failed and where to look (URSA-92). `view` is the
   * one its tab opens in, where the result has it ("graph"). Resolves to
   * {tab} or {notices} or {error}.
   */
  async function run(sql, { replace = null, errorShownBy = null, view = "table", carry = null } = {}) {
    sql = String(sql ?? "");
    if (!sql.trim()) return { error: new Error("nothing to run") };
    const label = shorten(sql, 48);
    let reply;
    try {
      reply = await session.run("query", { sql, rows: PAGE }, { label: `query ${label}` });
    } catch (e) {
      const cancelled = e.kind === "cancelled";
      if (cancelled) showMessage({ kind: "info", text: `Cancelled: ${label}` });
      // (The log is beside this panel, and its entry has the error in full.)
      else if (errorShownBy === "log") showMessage(null);
      else if (errorShownBy) showMessage({ kind: "error", text: `Failed: ${label}. The error is shown in the ${errorShownBy}.`, elsewhere: true });
      else {
        showMessage({ kind: "error", text: e.message });
        say(`Error: ${e.message}`);
      }
      return { error: e };
    }
    const ms = reply.ms < 10 ? reply.ms.toFixed(1) : Math.round(reply.ms).toLocaleString("en-US");
    if (reply.result === null || !reply.columns.length) {
      // CREATE, SET: no columns, no tab; what it said.
      const notices = reply.notices?.length ? reply.notices.join(" · ") : "OK";
      showMessage({ kind: "ok", text: `${label} · ${notices} · ${ms} ms` });
      say(`${notices}: ${label}`);
      return { notices: reply.notices ?? [] };
    }
    showMessage(reply.notices?.length ? { kind: "info", text: reply.notices.join(" · ") } : null);
    const tab = addTab(sql, reply, replace);
    if (replace) {
      await carry?.(tab);
      if (replace === selected) selected = null;
      const was = replace.view;
      closeTab(replace);
      tab.view = was;
    } else if (tab.viewTabs[view]) tab.view = view;
    select(tab);
    say(`${tab.id}: ${count(reply.rows, "row")}, ${count(reply.columns.length, "column")}${reply.graph ? ", and a graph" : ""}`);
    return { tab: api(tab) };
  }

  /**
   * A tab on a result the session keeps that this page has none for: `entry`
   * is its query's entry in the Record ({result, summary, rows, ms, client}).
   * Its columns are read from its first page (`fetch`). Resolves to the tab;
   * rejects with `not_found` once the session has dropped it.
   */
  async function openResult(entry) {
    const have = tabs.find((t) => t.id === entry.result && !t.dropped);
    if (have) return api(have);
    const first = (await direct("fetch", { result: entry.result, offset: 0, rows: PAGE })).arrow;
    const columns = tableFromIPC(first).schema.fields.map((f) => ({ name: f.name, type: String(f.type), nullable: f.nullable, metadata: Object.fromEntries(f.metadata ?? []) }));
    // Another call may have opened it meanwhile.
    const again = tabs.find((t) => t.id === entry.result && !t.dropped);
    if (again) return api(again);
    const tab = addTab(entry.summary ?? "", { result: entry.result, rows: entry.rows ?? 0, columns, ms: entry.ms ?? 0, arrow: first, graph: null });
    tab.owner = entry.client ?? null;
    tab.borrowed = !paired.isMe(entry.client);
    tab.parts.owner.dataset.owner = ownerKind(tab.owner);
    return api(tab);
  }

  /** Whether `line` is a command the graph pane runs (`.graph karate`, `.expand 2`). */
  const isGraphCommand = (line) => PANE_COMMANDS.includes(line.trim().split(/\s+/)[0]);

  /**
   * Run a graph command: `.graph …` draws in a graph tab of its own (a bare
   * `.graph` draws the result shown); the others act on the graph drawn.
   * Resolves to {out}; rejects with what went wrong.
   */
  async function command(line) {
    line = line.trim().replace(/;\s*$/, "");
    const text = line.replace(/^\.graph\b\s*/, "");
    if (/^\.graph\b/.test(line) && !/^(history|detail)\b/i.test(text)) {
      if (!text) {
        const shown = selected?.viewTabs?.graph ? selected : [...tabs].reverse().find((t) => t.viewTabs?.graph && !t.dropped);
        if (!shown) throw new Error("no result to draw: run a query first, or name a graph (.graph karate)");
        select(shown);
        await showView(shown, "graph");
        return { out: "" };
      }
      if (!tabbed()) return stepped(await exec(line));
      const r = await session.run("graph.open", { text, new: true, title: shorten(text) }, { label: shorten(line, 48) });
      const tab = tabOfGraph(r.graph) ?? addGraphTab({ ...(paired.graph(r.graph) ?? {}), id: r.graph, title: r.title ?? shorten(text), owner: r.owner ?? paired.me });
      tab.version = r.version ?? null;
      tab.sent = { ugr: r.ugr, positions: r.positions, skipped: r.skipped };
      select(tab);
      await tab.pending;
      return { out: "" };
    }
    if (!drawnFor || !pane?.isOpen()) throw new Error(`${line.split(/\s+/)[0]} acts on the graph shown: draw one first`);
    return stepped(await exec(line));
  }
  const plain = (s) => String(s ?? "").replace(/\x1b\[[0-9;]*m/g, "").trim();
  function stepped(r) {
    if (!r?.ok) throw new Error(plain(r?.error ?? r?.err) || "it could not run");
    return { out: plain(r.out) };
  }

  // ---------------------------------------------------------------- query parameters (params.js)

  /** A query's first column, for a parameter's choices: {values, numeric}. */
  async function choicesOf(sql) {
    const r = await session.run("query", { sql, rows: 1001 }, { label: `choices: ${shorten(sql, 40)}` });
    const column = tableFromIPC(r.arrow).getChildAt(0);
    if (r.result) direct("close", { result: r.result }).catch(() => {});
    return { values: column ? [...column] : [], numeric: /^(U?Int|Float|Decimal)/i.test(r.columns[0]?.type ?? "") };
  }

  /**
   * Run a statement with `-- @param` lines at its first values, in a tab
   * with their controls. Resolves as run() does; `view` is its tab's.
   */
  async function runParams(text, options = {}) {
    try {
      const template = await loadChoices(parseParams(text), choicesOf);
      const values = firstValues(template);
      const sql = filled(template, values);
      if (sql.startsWith(".") && !/^\.graph\s/.test(sql)) throw new Error("of the dot-commands, only .graph takes parameters");
      if (sql.startsWith(".")) await command(sql);
      else {
        const r = await run(sql, options);
        if (!r.tab) return r;
      }
      giveParams(selected, template, values);
      return { tab: api(selected) };
    } catch (e) {
      if (options.errorShownBy !== "log") showMessage({ kind: "error", text: e.message });
      return { error: e };
    }
  }

  /** Put `template`'s controls on `tab`, at `values`; each change draws it again. */
  function giveParams(tab, template, values) {
    const params = mountParams(template, values, (next) => turn(params, next));
    params.tab = tab;
    /** What each statement it ran had for values: an entry of the Record turns back to it. */
    params.ran = new Map([[oneLine(filled(template, values)), values]]);
    placeParams(tab, params, values);
    emit("redrawn", api(tab));
  }

  /** `params` are `tab`'s now, drawn at `values`. */
  function placeParams(tab, params, values) {
    params.tab = tab;
    tab.params = params;
    // (The log's canvas has them in its head: log.js.)
    if (!params.element.closest("#canvas-head")) tab.panel.querySelector(".rs-tools").prepend(params.element);
    if (params.template.title && tab.kind === "graph") labelGraphTab(tab, { ...(paired.graph(tab.graph) ?? {}), title: params.template.title });
    keepParams(tab, values);
  }

  /** A change of `params`: run its statement at `values`, and draw it where the last was. */
  async function turn(params, values) {
    const { template, tab } = params;
    const sql = filled(template, values);
    const said = valuesText(template, values);
    // Where things are now, for the next drawing to be there too.
    const shown = drawnFor === tab && pane?.isOpen();
    const was = shown ? pane.snapshotState({ result: true }) : tab.saved;
    params.places ??= new Map();
    let picked = new Set();
    if (was?.result) {
      const { ids, n } = drawingOf(readResult(was.result));
      for (let i = 0; i < n; i++) params.places.set(String(ids.get(i)), [was.positions[i], was.positions[n + i]]);
      picked = new Set([...was.selection].map((i) => String(ids.get(i))));
    }
    /** Ask for the drawing in the same graph tab, and put its nodes and the camera where they were. */
    const open = async (to, args) => {
      const r = await session.run("graph.open", { ...args, ...(tabbed() && tab.graph ? { graph: tab.graph } : {}), title: template.title ?? tab.label }, { label: `graph at ${said}` });
      const graph = drawingOf(readResult(r.ugr), r.skipped);
      const positions = r.positions ?? (graph.grouped || graph.layout ? null : holdPlaces(graph, params.places));
      const held = was && positions ? { nodes: graph.n, positions, camera: was.camera, following: false, selection: Uint32Array.from({ length: graph.n }, (_, i) => i).filter((i) => picked.has(String(graph.ids.get(i)))), other: new Uint32Array() } : null;
      to.graph = r.graph ?? tab.graph;
      to.owner = r.owner ?? to.owner;
      to.version = r.version ?? null;
      to.behind = null;
      to.saved = null;
      to.sent = { ugr: r.ugr, positions, skipped: r.skipped, held };
    };
    let lift = () => {};
    const picture = async () => {
      const stage = shown && pane.element.querySelector(".graph-stage");
      // A frame of the drawing as it is, to look at until the next is there.
      if (stage) lift = await holdPicture(stage, root, (fn) => {
        const off = pane.onFrame(() => (off(), fn()));
        pane.view().retheme();
      });
    };
    let to = tab;
    try {
      if (sql.startsWith(".") || tab.kind === "graph") {
        await open(tab, { text: sql.replace(/^\.graph\s+/, "") });
        await picture();
        if (tab === selected) await drawGraph(tab);
      } else {
        const focused = params.element.contains(document.activeElement) ? document.activeElement : null;
        const r = await run(sql, {
          replace: tab,
          errorShownBy: "log",
          carry: async (next) => {
            to = next;
            if (tab.graph && next.viewTabs.graph) {
              await open(next, { result: next.id });
              await picture();
              // Its graph tab is the new result's now.
              tab.graph = null;
            }
            placeParams(next, params, values);
          },
        });
        if (r.error) throw r.error;
        // (Moving to the new tab took the keyboard from it.)
        focused?.focus();
        await to.pending;
      }
      if (shown && pane.isOpen()) await firstFrame();
    } catch (e) {
      lift();
      showMessage({ kind: "error", text: `Could not draw ${said}: ${e.message}` });
      say(`Error: ${e.message}`);
      return false;
    }
    lift();
    params.ran.set(oneLine(sql), values);
    keepParams(to, values);
    say(`Drawn at ${said}`);
    emit("redrawn", api(to));
    return true;
  }

  /** Once the drawing shown has drawn a frame. */
  const firstFrame = () =>
    new Promise((done) => {
      if (pane.view()?.info()?.frames > 0) return done();
      const late = setTimeout(done, 2000);
      const off = pane.onFrame(() => (off(), clearTimeout(late), done()));
    });

  // Kept in the browser by graph tab, for a reload: the session has no word for them.
  const PARAMS_KEY = "ursa-console-params";
  const sessionId = () => session.hello?.session?.id ?? null;
  function keptParams() {
    try {
      const kept = JSON.parse(sessionStorage.getItem(PARAMS_KEY) ?? "null");
      return kept?.session === sessionId() ? kept : { session: sessionId(), graphs: {} };
    } catch {
      return { session: sessionId(), graphs: {} };
    }
  }
  function keepParams(tab, values) {
    if (!tab.graph) return;
    const kept = keptParams();
    kept.graphs[tab.graph] = { template: tab.params.template, values, ran: [...tab.params.ran] };
    try {
      sessionStorage.setItem(PARAMS_KEY, JSON.stringify(kept));
    } catch {}
  }
  function paramsAgain(tab) {
    const kept = keptParams().graphs[tab.graph];
    if (!kept || tab.params) return;
    giveParams(tab, kept.template, kept.values);
    for (const [sql, values] of kept.ran) tab.params.ran.set(sql, values);
    keepParams(tab, kept.values);
  }

  // ---------------------------------------------------------------- export

  /** Write `tab`'s whole result as `f`, and download it. */
  async function exportAs(tab, f) {
    let r;
    try {
      r = await session.run("export", { format: f.format, result: tab.id }, { label: `export ${tab.id} as ${f.name}` });
    } catch (e) {
      failed(tab, e, `export as ${f.name}`);
      return null;
    }
    const name = `ursa-${tab.id}.${f.ext}`;
    const url = URL.createObjectURL(new Blob([r.bytes], { type: f.type }));
    const a = el("a", "", { href: url, download: name });
    a.hidden = true;
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
    say(`Exported ${tab.id} as ${name}, ${count(r.bytes.byteLength, "byte")}`);
    return name;
  }

  // ---------------------------------------------------------------- plan

  async function showPlan(tab) {
    if (tab.plan) return tab.plan;
    const view = tab.views.plan;
    view.replaceChildren(el("p", "rs-plan-wait", {}, "Asking for the plan…"));
    tab.plan = session.run("explain", { sql: tab.sql }, { label: `explain ${tab.label}` }).then(
      (r) => {
        const pre = el("pre", "rs-plan", { tabindex: "0", "aria-label": `The plan of ${tab.label}` });
        pre.textContent = r.plan;
        view.replaceChildren(pre);
        return r.plan;
      },
      (e) => {
        const p = el("p", "rs-plan-error", { role: "alert" });
        p.textContent = `No plan: ${e.message}`;
        view.replaceChildren(p);
        tab.plan = null;
        return null;
      },
    );
    return tab.plan;
  }

  // ---------------------------------------------------------------- graph

  // The page's one graph pane, made on the first Graph view, and the tab
  // whose result it draws. It lives in a wrapper (with the list of its
  // commands) that moves into that tab's Graph view; parked when unused.
  let pane = null;
  let drawnFor = null;
  /** The tab whose result the next graph.open draws, and how the last failed. */
  let target = null;
  let openError = null;
  const parking = el("div", "rs-parking", { hidden: "" });
  root.append(parking);
  const paneWrap = el("div", "rs-pane");
  const stepsList = el("ol", "rs-steps", { "aria-label": "Graph steps" });
  const stepsBox = el("div", "rs-steps-box", { hidden: "" });
  stepsBox.append(el("span", "rs-steps-title", {}, "Steps"), stepsList);
  paneWrap.append(stepsBox);
  parking.append(paneWrap);

  /** Whether the session has graph tabs (§4.8): a result's drawing is a tab of its own. */
  const tabbed = () => paired.capable("graphs");

  /** The ops that act on one graph tab: they name the tab drawn. */
  const ON_GRAPH = new Set(["graph.explore", "graph.find", "graph.notShown", "graph.inspect", "graph.close"]);

  /**
   * The pane's engine. graph.open draws the target tab: a result's first
   * drawing opens a graph tab of its own (`{result, new: true}`), and a tab
   * the session has is sent as it is (`{graph}`). Every other op names the
   * tab drawn (`graph`), so that another client's focus never changes what
   * it acts on.
   */
  const paneEngine = {
    call(op, args = {}) {
      if (op === "graph.open") {
        // Only ever a tab's drawing: a bare graph.open would draw in this
        // client's focused tab, changing it.
        if (!target) return Promise.reject(Object.assign(new Error("no tab to draw"), { kind: "cancelled" }));
        const tab = target;
        const which = !tabbed() ? { result: tab.id } : tab.graph ? { graph: tab.graph } : { result: tab.id, new: true, title: tab.label };
        return session.run(op, { ...args, ...which }, { label: `graph of ${tab.id ?? tab.graph}` }).then(
          (r) => {
            if (tabbed() && r.graph) {
              tab.graph = r.graph;
              tab.owner = r.owner ?? tab.owner;
              tab.version = r.version ?? null;
              tab.behind = null;
            }
            return r;
          },
          (e) => {
            openError = e;
            throw e;
          },
        );
      }
      const tab = drawnFor;
      if (tab?.kind === "preview") {
        // A proposed graph, previewed: it is not in the session.
        if (op === "graph.close") return Promise.resolve({});
        return Promise.reject(Object.assign(new Error("this graph is a proposal, previewed: apply it to explore it"), { kind: "protocol" }));
      }
      if (tabbed() && ON_GRAPH.has(op)) {
        if (op === "graph.close") {
          // Its own tab closes with the pane; an agent's is the agent's, and
          // one the session closed already has nothing to close.
          const graph = tab?.graph;
          if (tab) {
            tab.graph = tab.kind === "graph" ? graph : null;
            tab.saved = null;
          }
          if (!graph || ownerKind(tab.owner) !== "you") return Promise.resolve({});
          return direct(op, { ...args, graph });
        }
        if (!tab?.graph) return Promise.reject(Object.assign(new Error("this graph's tab was closed in the session: draw it again"), { kind: "not_found" }));
        args = { ...args, graph: tab.graph };
        if (op === "graph.explore") {
          if (tab.behind) {
            const who = tab.behind.by?.name ?? "Another client";
            return Promise.reject(Object.assign(new Error(`${who} changed this graph: Update it first, then explore`), { kind: "protocol" }));
          }
          // A step ends a preview of a proposal on this tab: the drawing moves on.
          if (previewing?.tab === tab) exitPreview();
        }
      }
      if (op === "graph.explore") return session.run(op, args, { label: args.command ?? op });
      return direct(op, args);
    },
  };

  /** The graph commands the pane asked for: {command, via, result, answer, dropped}, oldest first. */
  const steps = [];
  function logStep(step) {
    steps.push(step);
    renderSteps();
    return step;
  }
  function renderSteps() {
    stepsBox.hidden = steps.length === 0;
    stepsList.replaceChildren(
      ...steps.slice(-6).map((s) => {
        const li = el("li", s.error ? "error" : s.dropped ? "dropped" : "");
        const code = el("code");
        code.textContent = s.command;
        li.append(code);
        if (s.answer) {
          const a = el("span", "answer");
          a.textContent = s.answer;
          li.append(a);
        }
        li.title = `${s.command}${s.answer ? `\n${s.answer}` : ""}\n(from the ${s.via}, on ${s.result})`;
        return li;
      }),
    );
  }

  /** Run a graph command in the pane: {ok, out, err, error, replay} (graph-pane.js's exec). */
  async function exec(command) {
    try {
      return await pane.exec(command);
    } catch (e) {
      return { ok: false, out: "", err: "", error: e.message, replay: null };
    } finally {
      emit("drawing");
    }
  }

  /**
   * Until History takes them (URSA-17): list each command, and run it in the
   * pane. A view's command for a drawing that has gone is listed, not run.
   */
  async function listCommands(command, { via, current, result, exec }) {
    const step = logStep({ command, via, result, answer: "", dropped: false, error: false });
    if (!current()) {
      step.dropped = true;
      step.answer = "not run: its drawing has gone";
      renderSteps();
      return false;
    }
    const r = await exec(command);
    step.answer = r.error ?? (r.out + r.err).trim().split(/\r?\n/)[0];
    step.error = !r.ok;
    renderSteps();
    return r.ok;
  }
  let sink = listCommands;

  /** Make the pane, the first time a Graph view is shown. */
  function ensurePane() {
    if (pane) return pane;
    pane = createPane({
      container: paneWrap,
      engine: paneEngine,
      prefix: "results-graph",
      inspector: inspectorDock,
      commands: (command, { via, current }) => sink(command, { via, current, result: drawnFor?.id ?? null, graph: drawnFor?.graph ?? null, sql: drawnFor?.sql ?? null, exec }),
      status: (text) => {
        if (drawnFor) idleSay(drawnFor, `The graph view stopped: ${text}`, true);
      },
      focus: () => (drawnFor?.viewTabs.graph ?? selected?.button)?.focus(),
      selection: (slots) => selectionChanged(slots),
    });
    // The steps under the pane, the pane over them.
    paneWrap.prepend(pane.element);
    // Closed by its own button or Esc: the view says so, and how to draw again.
    new MutationObserver(() => {
      if (!pane.element.hidden) return;
      overlayGone();
      if (drawnFor && !drawing) idleSay(drawnFor, closedText ?? "The graph is closed.", false);
      closedText = null;
      emit("drawing");
    }).observe(pane.element, { attributes: true, attributeFilter: ["hidden"] });
    return pane;
  }
  /** What the idle view says once the pane closes, if not that it is closed. */
  let closedText = null;

  function idleSay(tab, text, error) {
    tab.idle.box.hidden = false;
    tab.idle.text.textContent = text;
    tab.idle.box.classList.toggle("error", Boolean(error));
    tab.idle.draw.hidden = false;
  }

  /** The Graph view of `tab` is shown: draw its result, unless the pane already does. */
  function openGraph(tab) {
    if (tab.pending) return tab.pending;
    if (drawnFor === tab && pane?.isOpen()) {
      tab.views.graph.append(paneWrap);
      seen(tab);
      return Promise.resolve(true);
    }
    if (tab.idle.box.classList.contains("error") && drawnFor !== tab && tab.drawnOnce) return Promise.resolve(false);
    return drawGraph(tab);
  }

  /** Keep the drawing of the tab the pane leaves: its positions, camera and selections, to put back. */
  function keep(tab) {
    if (!tab || !pane?.isOpen() || tab.kind === "preview" || tab.closed) return;
    try {
      tab.saved = pane.snapshotState({ result: true });
    } catch (e) {
      tab.saved = null;
    }
  }

  let drawing = null;
  /**
   * Draw `tab`'s graph in the pane, moving the pane to its Graph view. A tab
   * drawn before is put back as it was left (its kept drawing: no engine
   * call, no layout); `fresh` draws the session's graph as it is now
   * (`graph.open {graph}`), as Update does.
   */
  function drawGraph(tab, { fresh = false } = {}) {
    const run = drawTab(tab, fresh).finally(() => {
      if (tab.pending === run) tab.pending = null;
      emit("drawing");
    });
    tab.pending = run;
    return run;
  }

  async function drawTab(tab, fresh) {
    ensurePane();
    if (previewing && previewing.tab !== tab) await exitPreview({ goBack: false });
    if (drawnFor && drawnFor !== tab) {
      keep(drawnFor);
      if (drawnFor.idle) idleSay(drawnFor, tabbed() ? "Shown again as you left it once you come back." : "The graph is drawn in another tab: one graph is drawn at a time.", false);
    }
    overlayGone();
    tab.views.graph.append(paneWrap);
    tab.idle.box.hidden = false;
    tab.idle.box.classList.remove("error");
    tab.idle.text.textContent = "Drawing the graph…";
    tab.idle.draw.hidden = true;
    drawnFor = tab;
    target = tab;
    openError = null;
    tab.drawnOnce = true;
    mine = 0;
    let r;
    let from = "engine";
    const saved = fresh ? null : tab.saved;
    tab.saved = null;
    if (fresh) tab.sent = null;
    const sent = tab.sent;
    if (saved?.result) {
      from = "saved";
      r = await (drawing = pane.showSent({ ugr: saved.result, positions: saved.positions }, saved).catch((e) => ({ ok: false, error: e.message })));
      // A drawing that could not be put back is drawn from the session.
      if (!r.ok && tab.graph) r = null;
      else if (r.ok) mine = saved.selection?.length ?? 0;
    } else if (sent) {
      from = "sent";
      tab.sent = null;
      r = await (drawing = pane.showSent(sent, sent.held).catch((e) => ({ ok: false, error: e.message })));
    }
    // Another tab's drawing took the pane meanwhile.
    if (drawnFor !== tab) return false;
    if (!r) {
      if (fresh) tab.behind = null;
      target = tab;
      r = await (drawing = exec(".graph"));
      // The session closed its graph tab meanwhile: a result draws a new one.
      if (!r.ok && openError?.kind === "not_found" && tab.graph && tab.kind === "result" && drawnFor === tab) {
        tab.graph = null;
        openError = null;
        r = await (drawing = exec(".graph"));
      }
    }
    drawing = null;
    target = null;
    if (drawnFor !== tab) return false;
    if (!r.ok) {
      if (openError?.kind === "not_found" && tab.kind === "result" && !tab.graph) dropped(tab);
      else if (openError?.kind === "not_found" && tab.kind === "graph") graphClosed(tab);
      idleSay(tab, `Not drawn: ${r.error ?? r.err}`, true);
      drawnFor = null;
      return false;
    }
    tab.idle.box.hidden = pane.isOpen();
    if (tab.graph) paired.focus(tab.graph);
    seen(tab);
    overlayBack();
    if (from !== "engine") return true;
    // History, once it has the sink, lists the drawing itself (the session's `activity`).
    if (sink === listCommands) logStep({ command: `.graph`, via: "results", result: tab.id ?? tab.graph, answer: r.out.trim().split(/\r?\n/)[0], dropped: false, error: false });
    say(r.out.trim().split(/\r?\n/)[0]);
    return true;
  }

  // ---------------------------------------------------------------- paired mode (§4.8)

  // Graph tabs: the session keeps up to 8, each with its owner. An agent's
  // are tabs here too; one this page closed is only no longer shown here
  // (`dismissed`), as it is the agent's.
  const dismissed = new Set();

  /** The tab drawing graph tab `id`, or null. */
  const tabOfGraph = (id) => tabs.find((t) => t.graph === id) ?? null;

  /** Whether `tab` is drawn in the pane and shown now. */
  const shownNow = (tab) => tab === selected && tab.view === "graph" && drawnFor === tab && Boolean(pane?.isOpen());

  /** `tab` is looked at: its unread dot goes; a change it has not drawn says so. */
  function seen(tab) {
    tab.unread = false;
    tab.parts.unread.hidden = true;
    tab.button.classList.remove("unread");
    showBehind();
  }

  function markUnread(tab) {
    tab.unread = true;
    tab.parts.unread.hidden = false;
    tab.button.classList.add("unread");
  }

  /** The session's graph tabs changed: an agent's new one is a tab here; a closed one says so. */
  function syncGraphs() {
    if (!tabbed()) return;
    const open = new Set(paired.graphs.map((g) => g.id));
    let mineAgain = null;
    for (const tab of [...tabs]) if (tab.graph && !open.has(tab.graph)) graphClosed(tab);
    for (const g of paired.graphs) {
      const tab = tabOfGraph(g.id);
      if (tab) {
        if (tab.kind === "graph") labelGraphTab(tab, g);
        else countTab(tab);
        continue;
      }
      if (dismissed.has(g.id)) continue;
      if (paired.wasMe(g.owner)) {
        // This page's own, from before a reload: its last is shown again.
        mineAgain = addGraphTab(g);
        paramsAgain(mineAgain);
        continue;
      }
      if (g.owner?.kind !== "agent" || paired.isMe(g.owner)) continue;
      const added = addGraphTab(g);
      markUnread(added);
      say(`${g.owner.name ?? "An agent"} opened a graph tab: ${g.title}`);
    }
    if (mineAgain && !selected && root.checkVisibility()) select(mineAgain);
  }

  /** `tab`'s graph tab is no longer in the session: closed, or the least recently used of 8. */
  function graphClosed(tab) {
    const was = tab.graph;
    tab.graph = null;
    tab.saved = null;
    tab.behind = null;
    const name = tab.kind === "result" ? tab.id : `“${tab.label}”`;
    const text = `The graph of ${name} was closed in the session: it keeps 8 graph tabs open, and closes the least recently used.`;
    if (tab.kind === "graph") {
      tab.button.classList.add("dropped");
      tab.idle.draw.hidden = true;
      tab.meta.querySelector("b").textContent = `Graph tab ${was} was closed`;
    }
    if (drawnFor === tab && pane?.isOpen()) {
      closedText = text;
      pane.close();
    } else if (tab.idle) {
      idleSay(tab, text, false);
      if (tab.kind === "graph") tab.idle.draw.hidden = true;
    }
    showMessage({ kind: "info", text });
  }

  /** A graph tab's drawing changed (a `graph` event): by another client, this page says so and waits. */
  function graphChanged(e) {
    const g = paired.graph(e.graph);
    const tab = tabOfGraph(e.graph);
    if (!tab) return;
    if (tab.kind === "graph" && g) labelGraphTab(tab, g);
    else countTab(tab);
    if (paired.isMe(e.by)) return;
    // The human's view never changes by another's act alone: the tab is
    // behind until its user asks for the change (Update).
    tab.behind = { by: e.by, version: e.version };
    if (shownNow(tab)) {
      showBehind();
      emit("drawing");
    } else markUnread(tab);
  }

  // The layer over the drawing (in the pane's stage): the bar saying the
  // graph changed, the preview's banner, the label beside the agent's
  // selection, and the legend of what the rings mean.
  const overlay = el("div", "rs-paired");
  const behindBar = el("div", "rs-behind", { role: "status", hidden: "" });
  const behindText = el("span");
  const behindUpdate = el("button", "rs-link", { type: "button" }, "Update");
  behindUpdate.addEventListener("click", () => {
    if (drawnFor) drawGraph(drawnFor, { fresh: true });
  });
  behindBar.append(el("span", "rs-behind-mark", { "aria-hidden": "true" }), behindText, el("span", "sep", { "aria-hidden": "true" }, "·"), behindUpdate);
  const banner = el("div", "rs-preview", { role: "status", hidden: "" });
  const bannerText = el("span", "rs-preview-text");
  const bannerApply = el("button", "rs-button agent", { type: "button" }, "Apply");
  const bannerExit = el("button", "rs-button", { type: "button", "aria-keyshortcuts": "Escape", title: "Exit the preview (Esc)" }, "Exit preview");
  bannerApply.addEventListener("click", () => previewing && applyProposal(previewing.proposal).catch((e) => showMessage({ kind: "error", text: `Could not apply the proposal: ${e.message}` })));
  bannerExit.addEventListener("click", () => exitPreview());
  banner.append(el("span", "rs-preview-mark", { "aria-hidden": "true" }), bannerText, bannerApply, bannerExit);
  const looking = el("div", "rs-looking", { hidden: "", "aria-hidden": "true" });
  const legend = el("div", "rs-legend", { hidden: "", "aria-label": "What the rings mean" });
  const figure = el("div", "rs-figure", { hidden: "", role: "note" });
  const figureValue = el("span", "rs-figure-value");
  const figureLabel = el("span", "rs-figure-label");
  figure.append(figureValue, figureLabel);
  overlay.append(behindBar, banner, figure, looking, legend);

  /** How many nodes the user has selected in the drawing shown. */
  let mine = 0;
  let offFrame = () => {};

  /** The drawing is new: the layer goes into its stage, with the others' selection on it. */
  function overlayBack() {
    if (!pane?.isOpen()) return;
    pane.element.querySelector(".graph-stage")?.append(overlay);
    offFrame();
    offFrame = pane.onFrame(() => {
      placeFigure();
      placeLooking();
    });
    showBehind();
    showFigure();
    showOthers();
    showLegend();
  }
  function overlayGone() {
    offFrame();
    offFrame = () => {};
    looking.hidden = true;
    behindBar.hidden = true;
    figure.hidden = true;
  }

  /** The user's selection changed: the page knows at once, the session (selection.set) once it settles. */
  function selectionChanged(slots) {
    mine = slots.length;
    showLegend();
    if (drawnFor?.graph) paired.selecting(drawnFor.graph, slots);
  }

  /** `graph slot` → the node's name, as the drawing gave it when it was selected. */
  const nodeNames = new Map();
  /**
   * The name of node `slot` of graph tab `graph` (its key, where it has no
   * name), or null for one this page has not had selected on its own. The
   * graph view gives a node's name in its status line only.
   */
  function nodeName(graph, slot) {
    const key = `${graph} ${slot}`;
    if (nodeNames.has(key) || drawnFor?.graph !== graph || !pane?.isOpen()) return nodeNames.get(key) ?? null;
    const picked = pane.view()?.info()?.selection ?? [];
    if (picked.length !== 1 || picked[0].index !== slot) return null;
    const id = String(picked[0].id);
    const said = pane.element.querySelector(".graph-status")?.textContent ?? "";
    const from = "Selected node ";
    const at = said.indexOf(` (${id}): `);
    if (said.startsWith(from) && at > 0) nodeNames.set(key, said.slice(from.length, at));
    else if (said.startsWith(`${from}${id}: `)) nodeNames.set(key, id);
    return nodeNames.get(key) ?? id;
  }

  /** The other clients' selections in the tab drawn, as dashed mint halos. */
  function showOthers() {
    const tab = drawnFor;
    if (!pane?.isOpen() || !tab) return;
    const slots = tab.graph && paired.capable("selection") ? paired.othersSelection(tab.graph) : [];
    pane.setOtherSelection(slots);
    placeLooking();
    showLegend();
  }

  /** Who the others' selection is: the first client with one in the tab drawn. */
  function lookerName() {
    const tab = drawnFor;
    for (const [client, nodes] of paired.selections.get(tab?.graph) ?? []) {
      if (paired.isMe(client) || !nodes.length) continue;
      return paired.client(client)?.name ?? "Another client";
    }
    return null;
  }

  /** The label beside the others' selection, where it is drawn now (each frame). */
  function placeLooking() {
    const box = pane?.otherSelectionBox();
    const wide = box && (box.width > overlay.clientWidth / 3 || box.height > overlay.clientHeight / 2);
    // (A finding's graph shows what was found: its legend says so, and how many.)
    // So does its key number, over the same nodes.
    const name = box?.count && !((wide || !figure.hidden) && findingOn(drawnFor?.graph)) ? lookerName() : null;
    if (!name) {
      looking.hidden = true;
      return;
    }
    const text = `${name} is looking at ${box.count.toLocaleString("en-US")}`;
    if (looking.textContent !== text) looking.textContent = text;
    looking.hidden = false;
    // Beside the selection, clear of the bars and the legend; where the
    // nodes are far apart or out of view, the legend says it instead.
    const at = pane.otherLabelSpot({ width: looking.offsetWidth, height: looking.offsetHeight }, covers());
    looking.hidden = !at;
    if (at) looking.style.transform = `translate(${Math.round(at.x)}px, ${Math.round(at.y)}px)`;
    if (lookingInLegend !== (at ? null : text)) showLegend();
  }
  /** What the layer covers of the canvas at its top and its bottom, in CSS pixels. */
  const bars = () => ({ top: banner.hidden && behindBar.hidden ? 0 : 52, bottom: 44 });
  /** And with what the page lays over it (the stage layout's `--graph-clear-*`: stage.js). */
  const covers = () => {
    const { top, bottom } = bars();
    const style = getComputedStyle(overlay);
    const clear = (side) => parseFloat(style.getPropertyValue(`--graph-clear-${side}`)) || 0;
    return { top: top + clear("top"), bottom: Math.max(bottom, clear("bottom")) };
  };
  /** What the legend says of the others' selection in place of the label beside it, or null. */
  let lookingInLegend = null;

  /** Whether graph tab `id` is the one an agent's finding shows: what is lit up there is the finding. */
  const findingOn = (id) => Boolean(id) && [...paired.findings.values()].some((f) => f.graph === id && !["drafting", "dismissed"].includes(f.state));

  // ---------------------------------------------------------------- a finding's key number

  // A finding's `figure` ({value, label, nodes?}) on the graph that shows it:
  // the finding the log has focused, else the last one on the tab drawn.
  // Beside the nodes it names while they stand close together, as each frame
  // draws them; else (far apart, out of view, none named, or a drawing too
  // large to look them up in for each frame) at the canvas's corner.
  /** The finding the log's canvas shows, by id, or null. */
  let annotated = null;
  /** The figure drawn, or null. */
  let figured = null;
  /** The most node keys compared in a frame to place it. */
  const LOOKUPS = 50_000;

  /** Draw the key number that belongs to the tab drawn, if one does. */
  function showFigure() {
    const graph = pane?.isOpen() ? drawnFor?.graph : null;
    const on = graph ? [...paired.findings.values()].filter((f) => f.graph === graph && f.figure?.value && !["drafting", "dismissed"].includes(f.state)) : [];
    figured = (on.find((f) => f.id === annotated) ?? on.at(-1))?.figure ?? null;
    if (figured) {
      figureValue.textContent = figured.value;
      figureLabel.textContent = figured.label ?? "";
    }
    placeFigure();
  }

  /** The box of the nodes the figure names, as drawn now; null where they cannot be looked up, undefined while they still move. */
  function figureBox() {
    const keys = figured.nodes ?? [];
    const view = pane.view();
    const about = keys.length ? view?.info() : null;
    if (!about || about.level > 0 || keys.length * about.nodes > LOOKUPS) return null;
    if (!about.layoutDone || about.pending) return undefined;
    const places = keys.map((key) => view.nodePlace(key)).filter((p) => p && !p.hidden);
    if (!places.length) return null;
    const [xs, ys] = [places.map((p) => p.x), places.map((p) => p.y)];
    // (Clear of the discs and the rings around them.)
    return { left: Math.min(...xs) - 12, right: Math.max(...xs) + 12, top: Math.min(...ys) - 12, bottom: Math.max(...ys) + 12 };
  }

  function placeFigure() {
    const box = figured && pane?.isOpen() ? figureBox() : undefined;
    figure.hidden = box === undefined;
    if (figure.hidden) return;
    const { top } = covers();
    const [w, h] = [overlay.clientWidth, overlay.clientHeight];
    const size = { width: figure.offsetWidth, height: figure.offsetHeight };
    let at = box && besideBox(box, size, { w, h, ...covers() });
    if (at) {
      // Under or over them where there is room: their names are at their right.
      const x = (box.left + box.right - size.width) / 2;
      const room = (y) => x >= 6 && x + size.width <= w - 6 && y >= top + 6 && y + size.height <= h - covers().bottom - 6;
      const y = [box.bottom + 6, box.top - 6 - size.height].find(room);
      if (y !== undefined) at = { x, y };
    }
    figure.classList.toggle("docked", !at);
    const { x, y } = at ?? { x: 16 + (parseFloat(getComputedStyle(overlay).getPropertyValue("--graph-clear-left")) || 0), y: top + 14 };
    figure.style.transform = `translate(${Math.round(x)}px, ${Math.round(y)}px)`;
  }

  /** The legend: only what applies. */
  function showLegend() {
    const other = pane?.isOpen() ? (pane.otherSelectionBox()?.count ?? 0) : 0;
    const name = other ? lookerName() : null;
    const items = [];
    if (mine) items.push(["you", "Your selection"]);
    lookingInLegend = other && name && looking.hidden ? `${name} is looking at ${other.toLocaleString("en-US")}` : null;
    if (other && name) items.push(["agent", lookingInLegend ?? (findingOn(drawnFor?.graph) ? `Finding · ${count(other, "node")}` : `${name}'s selection`)]);
    if (previewing && !previewing.temp) items.push(["ghost", "Proposed, not applied"]);
    legend.hidden = items.length === 0;
    legend.replaceChildren(
      ...items.map(([kind, text]) => {
        const item = el("span", `rs-legend-item ${kind}`);
        item.append(el("span", "rs-legend-ring", { "aria-hidden": "true" }), text);
        return item;
      }),
    );
  }

  /** The quiet bar on a drawn tab whose graph another client changed. */
  function showBehind() {
    const tab = drawnFor;
    const behind = tab && shownNow(tab) ? tab.behind : null;
    behindBar.hidden = !behind;
    if (!behind) return;
    behindText.textContent = `${behind.by?.name ?? "Another client"} changed this graph`;
    behindUpdate.setAttribute("aria-label", `Update: draw the graph as ${behind.by?.name ?? "they"} left it`);
  }

  paired.on("graphs", syncGraphs);
  paired.on("connect", syncGraphs);
  paired.on("graph", graphChanged);
  paired.on("selection", (e) => {
    if (drawnFor?.graph && e.graph === drawnFor.graph) showOthers();
  });
  paired.on("presence", () => {
    placeLooking();
    // The connection this page had before a reload has gone: what it opened is this page's.
    if (paired.graphs.some((g) => paired.wasMe(g.owner) && !tabOfGraph(g.id))) syncGraphs();
  });
  paired.on("finding", () => {
    showFigure();
    placeLooking();
    showLegend();
  });
  // The previewed proposal's graph changed under it (or it was withdrawn): the
  // ghosts are of a delta that is no longer the one it would make.
  paired.on("proposal", ({ proposal }) => {
    if (previewing?.proposal.id !== proposal.id || !["pending", "stale", "withdrawn", "declined"].includes(proposal.state)) return;
    endPreview();
    if (proposal.state === "pending") say("The graph changed: the preview ended, and the proposal still applies. Preview it again to see what it does now");
  });

  // ---------------------------------------------------------------- proposals (URSA-94)

  /** The proposal previewed: {proposal, tab, temp (its own tab, a new graph's), back (the tab to go back to), nodes, edges}. */
  let previewing = null;
  const previewListeners = new Set();
  const emitPreview = (p) => previewListeners.forEach((fn) => fn(p));

  /** A proposal's command opens a new graph (`.graph …`), not a step on one. */
  const opensGraph = (proposal) => /^\s*\.graph\b/i.test(proposal.command ?? "");

  /**
   * Preview `proposal`: show its graph tab, ask the session for its delta
   * (proposal.preview), and draw that as ghosts over the drawing, with the
   * banner. Nothing is applied. A `.graph` proposal's new graph is shown in
   * a tab of its own while it is previewed. Resolves to {nodes, edges}.
   */
  async function previewProposal(proposal) {
    if (previewing) await exitPreview();
    const back = selected;
    let tab = null;
    if (!opensGraph(proposal)) {
      tab = await showGraph(proposal.graph);
      if (!tab) throw Object.assign(new Error(`graph tab ${proposal.graph} is not open`), { kind: "not_found" });
      tab = tabOfGraph(proposal.graph);
      if (tab.behind) await drawGraph(tab, { fresh: true });
    }
    const r = await paired.preview(proposal.id);
    const counts = { nodes: r.nodes ?? 0, edges: r.edges ?? 0 };
    if (opensGraph(proposal)) {
      tab = addGraphTab({ title: proposal.summary || proposal.command.replace(/^\s*\.graph\s*/i, ""), nodes: r.nodes, edges: r.edges, owner: proposal.by }, { preview: true });
      tab.sent = { ugr: r.graph };
      previewing = { proposal, tab, temp: true, back, ...counts };
      select(tab);
      await tab.pending;
    } else {
      previewing = { proposal, tab, temp: false, back, ...counts };
      try {
        // (The banner comes: the ghosts are brought into view under it.)
        if (r.delta?.byteLength) pane.preview(r.delta, { covers: { ...bars(), top: 52 } });
      } catch (e) {
        previewing = null;
        paired.preview(proposal.id, false).catch(() => {});
        throw e;
      }
    }
    showBanner();
    showLegend();
    emitPreview(proposal);
    return counts;
  }

  function showBanner() {
    banner.hidden = !previewing;
    if (!previewing) return;
    const who = previewing.proposal.by?.name ?? "the agent";
    const n = previewing.nodes;
    const nodes = n < 0 ? `−${count(-n, "node")}` : `+${count(n, "node")}`;
    bannerText.innerHTML = "";
    const b = el("b");
    b.textContent = `Previewing ${who}'s proposal`;
    bannerText.append(b, ` · ${nodes}${previewing.temp ? " in a new graph tab" : ""} · nothing applied yet`);
    bannerApply.setAttribute("aria-label", `Apply ${who}'s proposal: ${previewing.proposal.summary ?? previewing.proposal.command}`);
  }

  /** End the preview: the ghosts and the banner go, and the session hears it (proposal.preview {on: false}). */
  async function exitPreview({ goBack = true } = {}) {
    const p = endPreview({ goBack });
    if (!p) return false;
    await paired.preview(p.proposal.id, false).catch(() => {});
    return true;
  }
  /** What exitPreview does here, for one the session has ended itself: gives what was previewed, or null. */
  function endPreview({ goBack = true } = {}) {
    const p = previewing;
    if (!p) return null;
    previewing = null;
    banner.hidden = true;
    if (p.temp) closeTab(p.tab, { next: goBack ? p.back : null });
    else pane?.exitPreview();
    showLegend();
    emitPreview(null);
    return p;
  }

  /**
   * Apply `proposal` (proposal.apply): the one change from an agent that the
   * human chose. The preview ends, and the tab draws the change: a step's
   * delta applied to its drawing, or a new graph in a tab of its own.
   */
  async function applyProposal(proposal) {
    const p = previewing?.proposal.id === proposal.id ? previewing : null;
    const r = await paired.apply(proposal.id);
    if (p) {
      previewing = null;
      banner.hidden = true;
      if (!p.temp) pane?.exitPreview({ accept: true });
      emitPreview(null);
    }
    if (r.graph && r.ugr) {
      // A new graph: a tab of its own, the applier's.
      const g = paired.graph(r.graph) ?? { id: r.graph, title: r.title, owner: paired.me };
      const tab = addGraphTab({ ...g, owner: r.owner ?? g.owner });
      tab.sent = { ugr: r.ugr, positions: r.positions, skipped: r.skipped };
      if (p?.temp) closeTab(p.tab, { next: null });
      select(tab);
      await tab.pending;
    } else {
      const tab = tabOfGraph(proposal.graph);
      const drew = tab && drawnFor === tab && pane?.isOpen() && !tab.behind && (!r.delta || (await pane.applyExplored(r, proposal.command, { theirs: ownerKind(proposal.by) !== "you" })));
      // Not drawn, or a step this page never had is under it: drawn again from the session.
      if (tab && !drew) {
        tab.saved = null;
        if (shownNow(tab) || tab === selected) await drawGraph(tab, { fresh: true });
      }
    }
    showLegend();
    emit("drawing");
    say(`Applied ${proposal.by?.name ?? "the agent"}'s proposal`);
    return r;
  }

  /** Show the tab drawing graph tab `id` (a tab here for it if it has none); resolves once drawn, to the tab, or null. */
  async function showGraph(id) {
    let tab = tabOfGraph(id);
    if (!tab) {
      const g = paired.graph(id);
      if (!g) return null;
      dismissed.delete(id);
      tab = addGraphTab(g);
    }
    select(tab);
    await showView(tab, "graph");
    return api(tab);
  }

  // Esc leaves a preview, from anywhere but a text field.
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.key !== "Escape" || !previewing || e.defaultPrevented) return;
      if (e.target.closest?.("input, textarea, select, .cm-editor, [role=menu]")) return;
      e.preventDefault();
      e.stopPropagation();
      exitPreview();
    },
    true,
  );

  // ---------------------------------------------------------------- the connection

  // After a reconnect, rows that failed to load are asked for again (a
  // result that has gone then says so).
  session.on("connect", () => {
    for (const tab of tabs) tab.table.retry();
  });

  // Delete closes the tab with the keyboard.
  rovingTabs(tablist, (button) => select(tabs.find((t) => t.button === button)), {
    remove: (button) => closeTab(tabs.find((t) => t.button === button)),
  });

  update();

  /** What a test or another panel sees of a tab. */
  function api(tab) {
    return {
      get id() {
        return tab.id;
      },
      get sql() {
        return tab.sql;
      },
      get rows() {
        return tab.reply.rows;
      },
      get columns() {
        return tab.reply.columns;
      },
      get graph() {
        return tab.reply.graph ?? null;
      },
      get view() {
        return tab.view;
      },
      get dropped() {
        return tab.dropped;
      },
      get closed() {
        return Boolean(tab.closed);
      },
      get label() {
        return tab.label;
      },
      /** "result" (a query's), "graph" (a graph tab the session has: an agent's) or "preview" (a proposed graph). */
      kind: tab.kind,
      /** The session's graph tab it draws (`g1`, …), once drawn, or null. */
      get graphTab() {
        return tab.graph;
      },
      /** Who opened it: {id, name, kind}, or null before the session says. */
      get owner() {
        return tab.owner ?? null;
      },
      /** Its parameters' controls (params.js), or null: {element, template, values(), set(values), ran}. */
      get params() {
        return tab.params ?? null;
      },
      /** Whether another client changed its graph since it was drawn here (the Update bar). */
      get behind() {
        return Boolean(tab.behind);
      },
      get unread() {
        return tab.unread;
      },
      /** The version of its graph tab drawn here (graph.open's), or null. */
      get version() {
        return tab.version ?? null;
      },
      table: tab.table ?? null,
      element: tab.panel,
      button: tab.button,
      select: () => select(tab),
      show: (view) => (select(tab), showView(tab, view)),
      draw: () => drawGraph(tab, { fresh: true }),
      /** Draw it again as the session has it now (Update). */
      update: () => drawGraph(tab, { fresh: true }),
      plan: () => showPlan(tab),
      export: (format) => exportAs(tab, FORMATS.find((f) => f.format === format)),
      close: () => closeTab(tab),
      runAgain: () => runAgain(tab),
    };
  }

  return {
    run,
    runParams,
    openResult,
    command,
    isGraphCommand,
    /** The open tabs, in order. */
    tabs: () => tabs.map(api),
    /** The tab shown, or null. */
    selected: () => (selected ? api(selected) : null),
    /**
     * Where the graph pane's commands go: fn(command, {via, current, result,
     * sql, exec}), resolving once it has run, as graph-pane.js's `commands`.
     * `exec(command)` runs it in the pane. History (URSA-17) takes this;
     * without it the Results panel lists them under the graph (the Steps
     * list), which null puts back.
     */
    setCommandsSink(fn) {
      sink = fn ?? listCommands;
      stepsBox.hidden = sink !== listCommands || steps.length === 0;
    },
    /** The commands the default sink listed. */
    steps,
    /**
     * Dock the graph pane's inspector in `element` (graph-pane.js's
     * `inspector`): the Inspector panel's. Before the first drawing.
     */
    setInspector(element) {
      if (pane) throw new Error("setInspector: the graph pane is made already");
      inspectorDock = element;
    },
    /** Hear "row" (fn({tab, row, view, ready, fields})), "close" (fn(tab)) or "drawing" (fn()); returns how to stop. */
    on: (name, fn) => {
      const set = name === "preview" ? previewListeners : listeners[name];
      set.add(fn);
      return () => set.delete(fn);
    },
    // Paired mode (§4.8): proposals previewed and applied, for the Record.
    previewProposal,
    exitPreview: () => exitPreview(),
    applyProposal,
    showGraph,
    /** The finding the log shows, by id (null: none): its key number is the one drawn on its graph. */
    annotate(id) {
      annotated = id;
      showFigure();
      placeLooking();
    },
    nodeName,
    /** The controls of graph tab `id`'s parameters (params.js), or null. */
    paramsOf: (id) => tabOfGraph(id)?.params ?? null,
    /** What graph tab `id` is called here (its tab's label), or null. */
    titleOf: (id) => tabOfGraph(id)?.label ?? null,
    /** The proposal previewed now, or null. */
    previewing: () => previewing?.proposal ?? null,
    /** For tests: the layer over the drawing ({behind, banner, looking, legend, figure}: their text, or null when hidden; the figure's `docked` is its place). */
    overlay: () => ({
      behind: behindBar.hidden || !overlay.isConnected ? null : behindBar.textContent,
      banner: banner.hidden ? null : banner.textContent,
      looking: !overlay.isConnected ? null : looking.hidden ? lookingInLegend : looking.textContent,
      legend: legend.hidden || !overlay.isConnected ? null : legend.textContent,
      figure: figure.hidden || !overlay.isConnected ? null : { value: figureValue.textContent, label: figureLabel.textContent, docked: figure.classList.contains("docked") },
    }),
    /** The graph pane, once made. */
    pane: () => pane,
    /** The tab the pane draws, or null. */
    drawn: () => (drawnFor ? api(drawnFor) : null),
    /** The tab whose graph is drawn and shown now, or null. */
    shownGraph: () => (drawnFor && shownNow(drawnFor) ? api(drawnFor) : null),
  };
}
