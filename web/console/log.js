// The log layout's own parts (URSA-95; design board H2; design/console.md
// §6): the rail at its left, and the canvas's head and SQL view. The log
// itself is the Record (history.js, setLayout("log")), and the canvas the
// Results panel (results.js) with its tabs put away: one session, one state,
// two layouts (layout.js).
//
//   import { mountLog } from "/console/log.js";
//   const log = mountLog({ layout, results, paired, session });
//   const record = mountRecord(mount, { …, onFocus: log.show });
//   log.attach(record);
//
// - The canvas shows what the focused entry points at, and its head names it:
//   a finding's or a note's graph tab, a query's result, a step's graph. An
//   entry is focused by choosing it, or by running it: nothing an agent does
//   changes the canvas (the design's P3).
// - Graph / Table / SQL show the same entry another way: its graph tab; its
//   result's rows (a finding's: the last query it rests on), read from the
//   session, whoever ran it; and the statements that reproduce it, to copy or
//   run again. One an entry has not got is disabled, and says why.
// - Where the graph shown has parameters (params.js), their controls are in
//   the head; the head follows each change to its entry, and choosing an
//   earlier one turns them back to it.
// - The rail: Log (this layout), Graph (the workspace), Files (the sources
//   and the catalog, in a drawer; what is chosen there goes to the composer)
//   and Search (the graph's own search).
// - The stage layout (stage.js) has the same canvas and head, over the graph's
//   corners, and shows what the editor ran in it too.

const VIEWS = [
  ["graph", "Graph"],
  ["table", "Table"],
  ["sql", "SQL"],
];
const $ = (id) => document.getElementById(id);
const el = (tag, className, attrs = {}, words) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  if (words !== undefined) node.textContent = words;
  return node;
};
const oneLine = (s) => String(s ?? "").replace(/\s+/g, " ").trim();

export function mountLog({ layout, results, paired, session }) {
  let record = null;
  /** Whether the canvas is this module's: in the log layout and in the stage. */
  const inLog = () => layout.layout() !== "workspace";
  const inStage = () => layout.layout() === "stage";

  // ---------------------------------------------------------------- the canvas's head

  const head = $("canvas-head");
  const dot = el("span", "canvas-dot", { "aria-hidden": "true" });
  const kind = el("span", "canvas-kind");
  const title = el("h2", "canvas-title");
  const views = el("div", "canvas-views", { role: "group", "aria-label": "Show it as" });
  const buttons = {};
  for (const [name, label] of VIEWS) {
    buttons[name] = el("button", "canvas-view", { type: "button", "data-view": name, "aria-pressed": "false" }, label);
    buttons[name].addEventListener("click", () => entry && show(entry, name));
    views.append(buttons[name]);
  }
  head.append(dot, kind, title, views);

  // The SQL view, and what a command printed; over the Results panel's place.
  const textView = $("canvas-text");
  const why = el("p", "canvas-why", { hidden: "" });
  const code = el("pre", "canvas-code", { tabindex: "0", "aria-label": "SQL" });
  const output = el("pre", "canvas-output", { hidden: "", tabindex: "0", "aria-label": "What it printed" });
  const tools = el("div", "canvas-tools");
  const copy = el("button", "rs-button", { type: "button" }, "Copy");
  const again = el("button", "rs-button", { type: "button" }, "Run again");
  tools.append(copy, again);
  textView.append(why, code, output, tools);
  copy.addEventListener("click", async () => {
    const done = await navigator.clipboard.writeText(code.textContent).then(() => true, () => false);
    copy.textContent = done ? "Copied" : "Could not copy";
    setTimeout(() => (copy.textContent = "Copy"), 1600);
  });
  again.addEventListener("click", () => entry && record.runAgain(entry));

  /** The entry shown, and how. */
  let entry = null;
  let view = null;
  /** Each show() is a later one: an earlier one still waiting gives way. */
  let turn = 0;

  // ---------------------------------------------------------------- what an entry points at

  /** The graph tab the session still has by `id`, or null. */
  const graphTab = (id) => (id && paired.graph(id) ? id : null);
  /** This page's tab on result `id`, or null. */
  const tabOf = (id) => (id && results.tabs().find((t) => t.id === id && !t.dropped && !t.closed)) || null;

  /** The query whose rows `e` shows as a table, or null. */
  function tableOf(e) {
    if (e.op === "query") return e.result && !e.error ? e : null;
    if (e.op === "finding") return (e.finding?.steps ?? []).map((id) => record.get(id)).findLast((s) => s?.op === "query" && s.result && !s.error) ?? null;
    if (e.op === "note" && e.note?.anchor?.result) return record.entries().find((q) => q.op === "query" && q.result === e.note.anchor.result) ?? null;
    if (e.op?.startsWith("graph.")) return record.queryOf(e);
    return null;
  }

  /** The graph `e` shows: {tab} (a result's own, drawn or to draw) or {graph} (a graph tab), or null. */
  function graphOf(e) {
    if (e.op === "query") {
      const tab = tabOf(e.result);
      if (tab?.graph) return { tab };
      // Drawn before (by another page, or this one before a reload).
      const drawing = record.entries().findLast((d) => d.op === "graph.open" && e.result && d.result === e.result && graphTab(d.graph));
      return drawing ? { graph: drawing.graph } : null;
    }
    const anchor = e.note?.anchor;
    const id =
      e.op === "finding" ? e.finding?.graph
      : e.op === "proposal" ? e.proposal?.graph
      : e.op === "note" ? (anchor?.selection?.graph ?? paired.findings.get(anchor?.finding)?.graph ?? paired.proposals.get(anchor?.proposal)?.graph)
      : e.graph;
    if (graphTab(id)) return { graph: id };
    const query = e.op?.startsWith("graph.") ? record.queryOf(e) : null;
    const tab = tabOf(query?.result);
    return tab?.graph ? { tab } : null;
  }

  /** The statements that reproduce `e`. */
  function sqlOf(e) {
    if (e.op === "finding") return record.scriptOf(e).script.trim();
    if (e.op === "proposal") return e.proposal?.command ?? "";
    if (e.op === "note") return "";
    if (e.op === "graph.open" && oneLine(e.summary) === ".graph") {
      const query = record.queryOf(e);
      return query ? `.graph ${query.summary.trim().replace(/;\s*$/, "")}` : ".graph";
    }
    return (e.summary ?? "").trim();
  }

  /** What `e` is, and its name, for the head. */
  function named(e) {
    switch (e.op) {
      case "finding":
        return ["Finding", e.finding?.claim || "Still being written"];
      case "proposal":
        return ["Proposal", e.proposal?.summary ?? e.summary];
      case "note":
        return ["Note", e.note?.text ?? e.summary];
      case "query":
        return ["Query", oneLine(e.summary)];
      case "graph.open":
        return ["Drawing", oneLine(sqlOf(e))];
      case "feed":
        return ["Command", oneLine(e.summary)];
      default:
        return ["Step", oneLine(e.summary)];
    }
  }

  const whose = (e) => (paired.isMe(e.client) ? "you" : e.client?.kind === "agent" ? "agent" : "other");

  // ---------------------------------------------------------------- showing it

  /** The parameters' controls in the head, or null. */
  let headParams = null;
  /** Those of the graph (or the result) `e` shows, or null. */
  function paramsOf(e) {
    const g = graphOf(e);
    return (g?.tab ?? tabOf(e.result))?.params ?? (g?.graph ? results.paramsOf(g.graph) : null);
  }
  /** `params`'s controls in the head, and the last ones back on their tab. */
  function putParams(params) {
    if (headParams && headParams !== params) headParams.tab.panel.querySelector(".rs-tools").prepend(headParams.element);
    if (params && headParams !== params) views.before(params.element);
    headParams = params;
  }
  results.on("redrawn", (tab) => {
    if (!inLog() || !record) return;
    const of = record.entries().findLast((e) => paired.isMe(e.client) && !e.error && (tab.id ? e.op === "query" && e.result === tab.id : e.op === "graph.open" && e.graph === tab.graphTab));
    if (of) record.focusShown(of, tab.view === "table" ? "table" : "graph");
  });

  // In the stage the editor is beside the canvas: what it ran shows there, as
  // what the log's composer runs does. (A statement with no result, and one
  // that failed, leave the canvas as it was: the editor says what went wrong.)
  document.addEventListener("ursa:output", ({ detail }) => {
    if (!inStage() || !record) return;
    const tab = detail.reply?.tab ?? null;
    const mine = (fits) => record.entries().findLast((e) => paired.isMe(e.client) && !e.error && fits(e));
    if (tab) {
      const of = mine((e) => (tab.id ? e.op === "query" && e.result === tab.id : e.op === "graph.open" && e.graph === tab.graphTab));
      if (of) record.focusEntry(of);
    } else if (detail.kind === "command") {
      const line = detail.text.trim().replace(/;\s*$/, "");
      const step = results.isGraphCommand(line) ? mine((e) => e.op.startsWith("graph.") && oneLine(e.summary) === oneLine(line)) : null;
      const output = String(detail.out ?? "").replace(/\x1b\[[0-9;]*m/g, "").replace(/\r/g, "").trimEnd();
      if (step) record.focusShown(step);
      else if (output && !detail.err) show({ op: "feed", summary: line, client: paired.me, output }, "sql");
    }
  });

  /** Draw the head, and which view shows. */
  function render() {
    const main = $("main");
    main.dataset.canvas = view ?? "empty";
    head.dataset.by = entry ? whose(entry) : "none";
    if (!entry) {
      kind.textContent = "Canvas";
      title.textContent = "";
      title.title = "";
    } else {
      const [what, name] = named(entry);
      kind.textContent = what;
      title.textContent = name;
      title.title = name;
    }
    // The parameters of what it shows; the last's go back to their tab.
    const params = inLog() && entry ? paramsOf(entry) : null;
    putParams(params);
    if (params?.template.title && !["finding", "note", "proposal"].includes(entry.op)) title.textContent = params.template.title;
    const can = entry ? { graph: Boolean(graphOf(entry)), table: Boolean(tableOf(entry)), sql: Boolean(sqlOf(entry)) } : {};
    const no = { graph: "It has no graph to show", table: "It has no rows to show", sql: "There is no SQL to it" };
    for (const [name, label] of VIEWS) {
      const b = buttons[name];
      b.setAttribute("aria-pressed", String(view === name));
      b.disabled = !can[name] && view !== name;
      b.title = b.disabled ? (entry ? no[name] : inStage() ? "Nothing is shown yet" : "Choose an entry in the log first") : `Show it as ${name === "sql" ? "SQL" : `a ${label.toLowerCase()}`}`;
    }
    textView.hidden = !(inLog() && (view === "sql" || !view));
    if (!textView.hidden) renderText();
  }

  /** The SQL view: the entry's statements, or what the canvas is for. */
  function renderText() {
    textView.classList.toggle("empty", !entry);
    if (!entry) {
      why.hidden = false;
      why.textContent = inStage() ? "What you or an agent draws shows here. Ask a question, or run a query." : "Choose an entry in the log and what it points at shows here: its graph, its rows or its SQL. Or run a query below the log.";
      why.classList.remove("error");
      code.hidden = output.hidden = tools.hidden = true;
      return;
    }
    const sql = sqlOf(entry);
    code.hidden = !sql;
    code.textContent = sql;
    output.hidden = !entry.output || Boolean(entry.error);
    output.textContent = entry.output ?? "";
    tools.hidden = !sql;
    // What it asked for: an entry's own statement runs again; a finding is replayed from its card.
    again.hidden = entry.op === "finding" || entry.op === "proposal";
    const words = entry.error ? (entry.error === "cancelled" ? "It was cancelled." : entry.error) : reason;
    why.hidden = !words;
    why.textContent = words ?? "";
    why.classList.toggle("error", Boolean(entry.error && entry.error !== "cancelled"));
  }
  /** Why the SQL shows in place of a graph or rows that have gone, or null. */
  let reason = null;

  /** The view an entry opens in. */
  function first(e) {
    // What can be drawn is: the canvas is for that, and Table is beside it.
    return graphOf(e) ? "graph" : tableOf(e) ? "table" : "sql";
  }

  /**
   * Show `e` in the canvas, as `wanted` (by default the view it opens in).
   * With `shown`, the canvas has it already (a preview, an applied step):
   * only the head follows.
   */
  async function show(e, wanted = null, { shown = false } = {}) {
    if (!inLog()) return;
    // Its key number, if it is a finding with one, is drawn on its graph.
    results.annotate?.(e.finding?.id ?? null);
    const mine = ++turn;
    entry = e;
    view = wanted ?? first(e);
    reason = null;
    render();
    if (shown || view === "sql") return;
    try {
      if (view === "graph") {
        const g = graphOf(e);
        if (!g) throw Object.assign(new Error("Its graph has been closed in the session."), { kind: "not_found" });
        if (g.tab) await g.tab.show("graph");
        else await results.showGraph(g.graph);
        // An earlier entry of a graph with parameters: as they were then.
        const values = mine === turn && paramsOf(e)?.ran.get(oneLine(e.summary));
        if (values) await paramsOf(e).set(values);
        ownEscape();
      } else {
        const q = tableOf(e);
        const tab = await results.openResult(q);
        // Chosen meanwhile: another entry has the canvas.
        if (mine !== turn) return;
        tab.show("table");
      }
    } catch (err) {
      if (mine !== turn) return;
      view = "sql";
      reason = err?.kind === "not_found" ? `${wanted === "graph" || e.op !== "query" ? "What it showed" : "Its result"} has gone from the session: run it again to see it.` : err.message;
    }
    if (mine === turn) render();
  }

  // Esc in the graph clears the selection, as in the workspace, and then
  // goes back to the log: the canvas keeps its drawing.
  let escaping = false;
  function ownEscape() {
    const stage = results.pane()?.element.querySelector(".graph-stage");
    if (escaping || !stage) return;
    escaping = true;
    stage.addEventListener("keydown", (ev) => {
      if (ev.key !== "Escape" || !inLog() || ev.defaultPrevented) return;
      ev.preventDefault();
      ev.stopPropagation();
      if (results.pane().view()?.clearSelection()) return;
      if (inStage()) return void document.querySelector(layout.sheet() === "peek" ? "#entry-peek" : layout.tab() === "ask" ? "#history .hx-input" : "#editor .cm-content")?.focus();
      document.querySelector("#history .hx-row[aria-current], #history .hx-row[tabindex='0']")?.focus();
    });
  }

  // What it shows changes in place: a claim edited, a finding kept, a graph closed.
  const follow = () => {
    if (!inLog() || !entry) return;
    entry = (entry.id && record?.get(entry.id)) || entry;
    render();
  };
  for (const event of ["finding", "proposal", "graphs"]) paired.on(event, follow);

  // ---------------------------------------------------------------- what is selected

  // The mock's canvas has no Inspector: what is selected is a line at its
  // corner, which opens to the Inspector over the canvas and closes to it.
  const inspector = $("inspector");
  const about = el("button", "canvas-about", { type: "button", "aria-expanded": "false", "aria-controls": "inspector-body" });
  const aboutName = el("span", "canvas-about-name");
  const aboutMore = el("span", "canvas-about-more");
  const aboutKey = el("span", "canvas-about-key");
  about.append(aboutName, aboutKey, aboutMore);
  inspector.prepend(about);
  function openAbout(open) {
    // In the stage it is a drawer, one of three (layout.js).
    if (inStage()) return layout.setDrawer(open ? "inspector" : null);
    inspector.classList.toggle("open", open);
    about.setAttribute("aria-expanded", String(open));
    aboutMore.textContent = open ? "Close" : "Details";
  }
  inspector.classList.remove("open");
  aboutMore.textContent = "Details";
  about.addEventListener("click", () => openAbout(!inspector.classList.contains("open")));
  layout.onStage(() => {
    if (!inStage()) return;
    inspector.classList.toggle("open", layout.drawer() === "inspector");
    about.setAttribute("aria-expanded", String(layout.drawer() === "inspector"));
    aboutMore.textContent = "Details";
  });
  function nameAbout() {
    const picked = results.pane()?.view()?.info()?.selection ?? [];
    const graph = results.drawn()?.graphTab;
    const name = picked.length === 1 ? results.nodeName(graph, picked[0].index) : null;
    const key = picked.length === 1 ? String(picked[0].id) : null;
    aboutName.textContent = picked.length > 1 ? `${picked.length.toLocaleString("en-US")} nodes` : key === null ? about.dataset.title : name && name !== key ? name : `node ${key}`;
    aboutKey.textContent = name && name !== key ? key : "";
  }
  inspector.addEventListener("inspectorchange", (e) => {
    about.dataset.title = e.detail?.title ?? "";
    // Once the view has said what it is.
    if (e.detail && inLog()) requestAnimationFrame(nameAbout);
    // (It does not bubble.)
  }, true);
  // `i` in the graph, or its menu's Inspect, goes to the Inspector: opened first.
  $("results").addEventListener("graphinspect", () => inLog() && openAbout(true));

  // ---------------------------------------------------------------- the rail

  $("rail-log").addEventListener("click", () => $("history").focus());
  $("rail-graph").addEventListener("click", () => {
    layout.setLayout("workspace");
    $("to-log").focus();
  });
  $("to-log").addEventListener("click", () => {
    layout.setLayout("log");
    $("rail-log").focus();
  });
  $("rail-files").addEventListener("click", () => {
    const open = !layout.shown("left");
    layout.toggle("left", open);
    if (open) $("sources").focus();
  });
  $("rail-search").addEventListener("click", async () => {
    if (view !== "graph") {
      if (!entry || !graphOf(entry)) return;
      await show(entry, "graph");
    }
    // The pane's own search (/).
    const form = results.pane()?.element.querySelector(".graph-search");
    if (form?.hidden) results.pane().element.querySelector(".graph-head button[aria-expanded]")?.click();
    form?.querySelector("input")?.focus();
  });

  function identity() {
    const cwd = session.hello?.session?.cwd;
    $("identity").hidden = !cwd;
    if (!cwd) return;
    $("identity-name").textContent = cwd.split(/[\\/]/).filter(Boolean).at(-1) ?? cwd;
    $("identity-path").textContent = cwd;
    $("identity").title = `The session's root: ${cwd}`;
  }
  session.on("connect", identity);
  identity();

  // ---------------------------------------------------------------- the legend

  // The line about the graph stands above its legend, whose categories may take
  // several lines: log.css has its height from here.
  let legend = null;
  const legendSize = new ResizeObserver(([{ target }]) => target.offsetHeight && $("main").style.setProperty("--graph-legend-height", `${target.offsetHeight}px`));
  results.on("drawing", () => {
    const now = results.pane()?.element.querySelector(".graph-legend") ?? null;
    if (now === legend) return;
    legendSize.disconnect();
    legend = now;
    if (legend) legendSize.observe(legend);
  });

  // ---------------------------------------------------------------- the layout

  /** Into the log: the canvas has what the workspace showed, under the entry it is of. */
  function changed() {
    record.setLayout(layout.layout());
    if (!inStage()) openAbout(false);
    if (!inLog()) {
      turn++;
      putParams(null);
      return;
    }
    if (results.pane()) nameAbout();
    entry = null;
    view = null;
    const tab = results.selected();
    const of = tab && record.entries().findLast((e) => (tab.id ? e.op === "query" && e.result === tab.id : e.op === "graph.open" && e.graph === tab.graphTab));
    if (of) record.focusShown(of, tab.view === "graph" ? "graph" : tab.view === "table" ? "table" : "sql");
    render();
  }

  return {
    show,
    attach(to) {
      record = to;
      layout.onLayout(changed);
      changed();
    },
    /** For tests: {entry (its id), kind, title, view, can: the views it offers}. */
    state: () => ({
      entry: entry?.id ?? null,
      kind: kind.textContent,
      title: title.textContent,
      view,
      can: VIEWS.map(([name]) => name).filter((name) => !buttons[name].disabled),
    }),
  };
}
