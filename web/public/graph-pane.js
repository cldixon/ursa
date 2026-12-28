// The graph pane: the Graph view (graph.js) with everything around it that a
// page needs to show one, for any host. The Web Shell (app.js) embeds it
// beside its terminal; the console (design/console.md §3) beside its query
// editor; web/tests/pane-host.html, a page the e2e test drives, with nothing
// else at all.
//
// A host gives the pane what only a host has, and nothing more:
//
//   const pane = createPane({ container, engine, commands, status });
//
//   container  the element the pane's markup goes in (appended to it)
//   engine     the engine client (engine-client.js's connect(), or anything
//              with its call(op, args)): graph.open, graph.explore,
//              graph.find, graph.notShown, graph.inspect, graph.close
//   commands   the commands sink: commands(command, {via, current}) runs a
//              command the pane asks for, and resolves once it has run.
//              `via` says what asked: "view" (a double-click's `.expand 33`,
//              Enter with nodes selected), "inspector" (its buttons) or
//              "search" (the `/` box's `.find TEXT`, a not-shown match's
//              `.show KEY`). `current()` says whether the drawing it was
//              asked of is still the one shown: a host that queues commands
//              drops a view's command whose drawing has gone. The shell's sink
//              is its terminal (typed, echoed, kept in the history); the
//              console's is its History panel. Either way the command comes
//              back to the pane's exec() to run.
//   status     status(message): what went wrong outside of any command (a
//              lost GPU device, a layout that stopped), for the host to say
//              where it says things. The pane has closed by then.
//
// and, optionally, `focus()`: where the keyboard goes when it leaves the pane
// (Esc, the close button); `prefix` ("graph"), the ids' prefix; and
// `inspector`, an element of the host's where the inspector
// (graph-inspector.js) is docked. Without it (the shell), the inspector
// floats over the view, which keeps what it draws clear of it. With it (the
// console's Inspector panel), the inspector is the same panel, with the same
// rows and buttons, in that element instead; the element hears an
// "inspectorchange" event each time it shows something new (detail: {kind,
// title}) or closes (detail: null), so the host can show what it shows
// when nothing is selected.
//
// With `explore: false` the view is to look at and select in (graph.js's
// show): Esc clears the selection and never closes the pane, `/` does not
// search, and nothing asks the engine what is not shown.
//
// The pane owns its markup (a <section> with its header, search box, legend,
// list of matches not shown and stage; ids `${prefix}-pane`,
// `${prefix}-status`, …, which graph-pane.css styles by class: the host
// links it), its keys (`/` searches, Esc clears the selection and then
// closes), the not-shown counts (asked again after every change), the theme
// (it follows the page's data-theme and the system's), and graph.js, which it
// imports on the first drawing: a host that draws no graph downloads none of
// it.
//
// The pane runs the graph commands itself, through exec(line): `.graph ...`
// (a drawing, `.graph detail`, `.graph history`), `.find`, and the explore
// commands (`.expand`, `.collapse`, `.hide`, `.show`, `.pin`, `.unpin`,
// `.undo`, `.redo`). `.hide others` with no node named keeps the selection:
// it is run, and kept in `replay`, with the selected nodes named.
// Each resolves to {ok, out, err, error, replay}: `out` and `err` what the
// engine printed, `error` the pane's own error message (or null), and
// `replay` the command, as a log a session could be replayed from keeps it,
// if it changed what is drawn (or null). It rejects only if the engine call
// itself failed (a crash: e.crash).
//
// Paired mode (a human and an agent in one session) draws through the pane
// too, with nothing of the engine's: the agent's selection as dashed mint
// rings (setOtherSelection, otherSelectionBox for a label beside it, onFrame
// to keep the label there), a proposal's delta as ghosts over the drawing
// (preview, exitPreview: nothing is applied), and a drawing's state saved
// and put back (snapshotState, restoreState), for graph tabs. graph.js says
// what each does; each is null (or false) while nothing is drawn. A host
// draws a tab again from what it kept with showSent({ugr, positions}, saved)
// (no engine call), applies a proposal's delta with applyExplored(reply), and
// hears the user's selection with the `selection(slots)` option.
import { spoken } from "./graph-menu.js";
import { exactMatches, setup as setupSearch } from "./graph-search.js";

/** The commands exec() runs, by their first word. */
export const PANE_COMMANDS = [".graph", ".find", ".expand", ".path", ".collapse", ".hide", ".show", ".pin", ".unpin", ".undo", ".redo"];

const EXPLORE = new Set([".expand", ".path", ".collapse", ".hide", ".show", ".pin", ".unpin", ".undo", ".redo"]);

const svg = (inner) => `<svg viewBox="0 0 24 24" aria-hidden="true">${inner}</svg>`;
const FIND_ICON = svg('<circle cx="10.5" cy="10.5" r="5.5" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M14.7 14.7 19 19" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>');
const CLOSE_ICON = svg('<path d="M6 6l12 12M18 6 6 18" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>');

/** The pane's markup, hidden, in `container`: its parts by name. */
function markup(container, prefix) {
  const el = (tag, props = {}, attrs = {}, ...children) => {
    const node = Object.assign(document.createElement(tag), props);
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
    node.append(...children);
    return node;
  };
  const id = (name) => `${prefix}-${name}`;
  const status = el("span", { id: id("status"), className: "graph-status" }, { "aria-live": "polite" });
  const input = el(
    "input",
    { id: id("search-input"), type: "search", placeholder: "Find a key or a label, or WHERE …", autocomplete: "off", spellcheck: false },
    { "aria-label": "Find nodes: a key, a label, or WHERE and a condition", autocapitalize: "off", enterkeyhint: "search" },
  );
  // Search (/): graph-search.js. Enter runs .find through the commands sink.
  const form = el("form", { id: id("search"), className: "graph-search", hidden: true }, { role: "search" }, input);
  const find = el("button", { id: id("find"), type: "button", className: "graph-close", title: "Find nodes (/)", innerHTML: FIND_ICON }, { "aria-label": "Find nodes", "aria-expanded": "false", "aria-controls": id("search") });
  const close = el("button", { id: id("close"), type: "button", className: "graph-close", title: "Close the graph view (Esc)", innerHTML: CLOSE_ICON }, { "aria-label": "Close the graph view" });
  const legend = el("div", { id: id("legend"), className: "graph-legend", hidden: true }, { "aria-label": "Legend" });
  const found = el("div", { id: id("found"), className: "graph-found", hidden: true });
  const stage = el("div", { id: id("stage"), className: "graph-stage" });
  const pane = el("section", { id: id("pane"), className: "graph-pane", hidden: true }, { "aria-label": "Graph view" }, el("div", { className: "graph-head" }, {}, status, form, find, close), legend, found, stage);
  container.append(pane);
  return { pane, status, form, input, find, close, legend, found, stage };
}

/** The graph pane in `container`, for a host: see the top of this file. */
export function createPane({ container, engine, commands, status: report, focus = () => {}, prefix = "graph", inspector = null, selection = null, explore: exploring = true }) {
  const ui = markup(container, prefix);
  const call = (op, args = {}) => engine.call(op, args);

  // graph.js, imported on the first drawing (it loads ursa-viz, a few MB, in
  // turn); `view` once loaded, for the host's test hooks.
  let loading = null;
  let view = null;
  const load = () =>
    (loading ??= import("./graph.js").then(
      (m) => (view = m),
      (e) => {
        loading = null;
        throw e;
      },
    ));

  const isOpen = () => !ui.pane.hidden;

  // Bumped by each drawing: a command its view asked for is not run on the next one.
  let drawings = 0;

  // When each step of the last drawing ended (performance.now()), for tests
  // and tests/graph-timing.ts: enter, engine, viz, posted, view, the worker's
  // workerStart, workerLoaded and hierarchy, firstPositions, firstDraw, done;
  // and `command`, what was typed. timings() gives them.
  let times = null;
  // The last explore command's answer, for tests: its `command`, how many
  // `nodes` and `edges` the engine shows after it, `deltaBytes`, the size of
  // the change it sent (0 for none), and what the view `drawn` of it.
  let explored = null;
  // The last .find's answer, for tests: its `command`, the `ms` the engine
  // took to answer (the round trip), how many nodes `matched` in the view and
  // how many of them were `selected`, and the matches `notShown`
  // ([{key, hidden}], the first of `notShownTotal`).
  let found = null;

  const search = setupSearch({
    form: ui.form,
    input: ui.input,
    button: ui.find,
    list: ui.found,
    status: ui.status,
    run: (command) => commands(command, { via: "search", current: () => true }),
    focusView: () => {
      const canvas = ui.pane.querySelector("canvas");
      if (canvas) canvas.focus();
      else focus();
    },
  });

  /** Close the pane: the engine's graph closes with it, and the focus goes back to the host. */
  function close() {
    if (ui.pane.hidden) return;
    search.close(false);
    search.clear();
    // .expand then says no graph is open.
    call("graph.close").catch(() => {});
    const hadFocus = ui.pane.contains(document.activeElement);
    ui.pane.hidden = true;
    loading?.then((m) => m.close(), () => {});
    ui.stage.replaceChildren();
    ui.status.textContent = "";
    ui.legend.replaceChildren();
    ui.legend.hidden = true;
    if (hadFocus) focus();
  }

  /** Esc: clear the selection, or else close. Whether the pane was open. */
  function escape() {
    if (!isOpen()) return false;
    if (!view?.clearSelection()) close();
    return true;
  }

  /**
   * Ask the engine how many of each node's edges lead to something not
   * shown, and tell the view (its +N, in the tooltip and the header). Not
   * waited for: the answer is for whatever is drawn when it comes, or it is
   * dropped.
   */
  function countNotShown() {
    if (!exploring) return;
    call("graph.notShown").then(
      ({ counts }) => isOpen() && view?.setNotShown(counts),
      () => {},
    );
  }

  const result = (fields = {}) => ({ ok: true, out: "", err: "", error: null, replay: null, ...fields });
  const failed = (error) => result({ ok: false, error });

  /**
   * Draw `text` (`.graph`'s argument: a query, a property graph's name, or
   * nothing for the last result), replacing what the pane drew.
   *
   * The pane opens with "Loading graph view…" as soon as the engine takes
   * more than a moment (at once, for a big graph; not at all, for a quick
   * typo). graph.js, and ursa-viz with it, is first downloaded once the
   * engine has the graph: a `.graph` that fails downloads none of it,
   * however long the engine took to say so (URSA-11). Once downloaded, its
   * layout worker starts with the pane, while the engine still works.
   */
  async function draw(text, line = `.graph ${text}`, fetch = () => call("graph.open", { text })) {
    const t = (times = { enter: performance.now(), command: `.graph ${text}`.trim() });
    const wasOpen = isOpen();
    const before = ui.status.textContent;
    let opened = false;
    const open = () => {
      if (opened) return;
      opened = true;
      ui.pane.hidden = false;
      ui.status.textContent = "Loading graph view…";
      view?.preload();
    };
    const soon = setTimeout(open, 150);
    let graph;
    try {
      graph = await fetch();
      t.engine = performance.now();
    } catch (e) {
      clearTimeout(soon);
      // The pane as it was: closed, or with its drawing.
      if (opened && !wasOpen) close();
      else if (opened) ui.status.textContent = before;
      if (e.crash) throw e;
      return failed(e.message);
    }
    clearTimeout(soon);
    open();
    const drawing = ++drawings;
    const current = () => drawing === drawings && isOpen();
    let drawn;
    try {
      const module = await load();
      // A new drawing: the last search's matches were of the old one.
      search.clear();
      drawn = await module.show(ui.stage, graph, {
        status: ui.status,
        legend: ui.legend,
        onError: viewFailed,
        onCommand: (command) => commands(command, { via: "view", current }),
        times: t,
        run: (command) => commands(command, { via: "inspector", current: () => true }),
        inspect: (args) => call("graph.inspect", args),
        inspector,
        onSelect: selection,
        onFind: () => search.open(),
        prefix,
        explore: exploring,
      });
    } catch (e) {
      // Closed (Esc) before it was drawn: nothing went wrong.
      if (!isOpen()) return result();
      // Another drawing took the pane meanwhile, and stopped this one: the
      // pane is that drawing's now, and closing it here would close its graph.
      if (drawing !== drawings) return failed("another graph was drawn meanwhile");
      close();
      return failed(`the graph view could not start: ${String(e?.message ?? e)}`);
    }
    const count = (n, one) => `${n.toLocaleString("en-US")} ${one}${n === 1 ? "" : "s"}`;
    const skipped = graph.skipped ? `, skipping ${count(graph.skipped, "row")} with a NULL endpoint` : "";
    const as = drawn.drawnAs ? ` as ${drawn.drawnAs}` : "";
    const at = drawn.saved ? " at its saved positions" : "";
    const replacing = wasOpen ? "replacing the last drawing; " : "";
    // A drawing is part of a session a log replays: what is explored starts from it.
    const replay = isOpen() ? line.trim() : null;
    if (drawn.grouped) {
      // A grouped drawing (#499) says its groups, and how one opens.
      const g = drawn.grouped;
      return result({
        replay,
        out:
          `Drawing ${drawn.drawnAs}: ${count(g.groups, "group")} of ${count(g.total, "node")} by ${g.by}, with ${count(drawn.edges, "edge")} between groups${skipped} ` +
          `(double-click a group, or .expand group:N, to open it; ${replacing}Esc closes)\r\n`,
      });
    }
    let out = `Drawing ${count(drawn.edges, "edge")}, ${count(drawn.nodes, "node")}${as}${at}${skipped} (${replacing}Esc closes)\r\n`;
    // A layout that will take a minute: how to run it once and draw from it (#502).
    const hint = drawn.saved ? null : view?.positionsHint(drawn.edges, drawn.graph);
    if (hint)
      out +=
        `Its layout's fine level takes about a minute. To draw it at once, lay it out once and draw from that:\r\n` +
        `  ${hint.copy}\r\n` +
        `  ${hint.draw}\r\n` +
        `The file stays in this session (.files lists it). As a table instead:\r\n` +
        `  ${hint.here.join("\r\n  ")}\r\n` +
        `The ursa CLI runs the same COPY on every core, and .files add brings its file here.\r\n`;
    countNotShown();
    return result({ out, replay });
  }

  /**
   * Draw `sent` ({ugr, positions?, skipped?}: what graph.open gives) with no
   * engine call: a graph tab drawn again from what the page kept of it, or a
   * proposal's new graph, previewed. With `saved` (snapshotState's), the
   * drawing is put back as it was: its positions, camera and selections.
   * Resolves as exec() does, with no `replay`: nothing ran.
   */
  async function showSent(sent, saved = null) {
    const r = await draw("", ".graph", async () => sent);
    if (!r.ok || !saved || !isOpen()) return { ...r, replay: null };
    try {
      view.restoreState(saved);
    } catch (e) {
      return { ...r, replay: null, restored: false, error: null, why: String(e?.message ?? e) };
    }
    return { ...r, replay: null, restored: true };
  }

  /**
   * Apply a change the page did not ask for through exec(): an explore
   * reply ({delta, out, err}, as graph.explore gives it) the session sent
   * for a step run another way (a proposal applied). `theirs` says another
   * client's step it is: what it adds is marked in that client's colour.
   * False if nothing is drawn, or if the change does not fit what is: then
   * the drawing is left as it was, and the pane says so.
   */
  async function applyExplored(r, command = "", { theirs = false } = {}) {
    if (!r?.delta || !isOpen()) return false;
    const at = performance.now();
    try {
      (await load()).applyDelta(r.delta, { kind: "step", command, at, engine: 0, theirs });
    } catch (e) {
      const why = `The graph view could not draw the change (${String(e?.message ?? e)}). It shows the graph before it: draw it again.`;
      // (A warning: the host is told, and can draw the graph again.)
      console.warn(why);
      view?.say(why, { error: true });
      return false;
    }
    countNotShown();
    return true;
  }

  /** The view failed while drawing (a lost GPU, a layout that stopped): close, and tell the host. */
  function viewFailed(message) {
    close();
    report(message);
  }

  /**
   * `.graph detail ?on|off?`: draw a large graph in full detail, or
   * aggregated again (#498); with no word, say which. The view's `a` does
   * the same.
   */
  async function detail(words) {
    const word = (words[0] ?? "").toLowerCase();
    if (words.length > 1 || !["", "on", "off"].includes(word)) return failed("usage: .graph detail on|off");
    const graph = await load();
    const { detail, large } = graph.detail(word ? word === "on" : undefined);
    const small = large === false ? " The graph drawn now is small enough to be drawn whole either way." : "";
    return result({
      out:
        (detail
          ? "A large graph is drawn in full detail, every node and edge (.graph detail off aggregates it: a disc for each group of nodes)."
          : "A large graph is drawn aggregated once it is laid out: a disc for each group of nodes, opened as the view zooms in (.graph detail on draws every node and edge).") +
        small +
        "\r\n",
    });
  }

  /**
   * An explore command (.expand, .collapse, .hide, .show, .undo, .redo,
   * .graph history): the engine changes its graph and prints what changed,
   * and gives the change as a UGR delta, which the view applies to its
   * drawing (graph.js's applyDelta): new nodes appear beside their
   * neighbours, hidden ones go, and an undo puts every node back where it
   * was. A command that changed the graph is to be replayed.
   */
  async function explore(line) {
    const at = performance.now();
    if (/^\s*\.hide\s+others\s*;?\s*$/i.test(line)) {
      const keep = view?.selectedWords() ?? "";
      if (!keep) return failed("nothing is selected: select the nodes to keep, or name them (.hide others ID…)");
      line = `.hide others ${keep}`;
    }
    const r = await call("graph.explore", { command: line });
    const command = line.trim().replace(/;\s*$/, "");
    explored = { command: line, nodes: r.nodes, edges: r.edges, deltaBytes: r.delta?.byteLength ?? 0, drawn: null };
    let lost = null;
    if (r.delta && isOpen()) {
      const kind = /^\.(undo|redo)\b/i.exec(command)?.[1].toLowerCase() ?? "step";
      try {
        explored.drawn = (await load()).applyDelta(r.delta, { kind, command, at, engine: performance.now() - at });
      } catch (e) {
        lost = String(e?.message ?? e);
      }
    }
    const answer = { ok: !r.err, out: r.out, err: r.err };
    if (lost !== null) {
      // The drawing is as it was, and the engine's graph a step ahead of it.
      const error = `the graph view could not draw the change (${lost}), and shows the graph before it; run .graph to draw it again`;
      view?.say(error, { error: true });
      return result({ ...answer, ok: false, error });
    }
    if (!/^\.graph\b|\s--sql\b/i.test(command)) view?.say(r.err ? r.err.replace(/\x1b\[[0-9;]*m/g, "").trim() : spoken(command, r.out), { error: Boolean(r.err) });
    if (r.delta) countNotShown();
    return result({ ...answer, replay: r.delta ? command : null });
  }

  /**
   * `.find TEXT` or `.find WHERE condition`: the engine says which nodes of
   * the graph drawn match (ursa-engine's graph::view::find), the view
   * selects them and fits them (graph.js's selectFound), and the pane lists
   * the matches that are not shown. Where the text is a drawn node's key, or
   * its name, that node is the answer: the rest only have those letters in
   * them, and are counted. A search that matches nothing in the view leaves
   * the selection as it was.
   */
  async function find(line) {
    const start = performance.now();
    const r = await call("graph.find", { command: line });
    found = { command: line, ms: performance.now() - start, matched: r.matches, selected: r.selected.length, notShown: r.notShown, notShownTotal: r.notShownTotal };
    if (r.err) return result({ ok: false, out: r.out, err: r.err });
    const typed = line.trim().replace(/;+$/, "").replace(/^\.find\s*/, "");
    const exact = r.selected.length && !/(^|\s)--sql\b/.test(typed) ? (view?.exactly(typed) ?? []) : [];
    // (A key the engine did not match is not of its graph: a change to come.)
    if (exact.length && exact.length < r.matches) {
      found.selected = exact.length;
      view.selectFound(exact);
      search.clear();
      const others = r.matches - exact.length;
      const only = exact.length === 1 ? `node ${view.called(exact[0])}` : `${exact.length.toLocaleString("en-US")} nodes`;
      return result({ out: `Selected ${only}, the exact match; ${others.toLocaleString("en-US")} other${others === 1 ? " has" : "s have"} "${typed}" in the key or a label\n` });
    }
    if (r.selected.length) view?.selectFound(r.selected, r.matches);
    search.show(r.notShown, r.notShownTotal);
    return result({ out: r.out, err: r.err });
  }

  /** Run a graph command (PANE_COMMANDS): see the top of this file. Null for any other. */
  async function exec(line) {
    const [name, ...rest] = line.trim().replace(/;\s*$/, "").split(/\s+/);
    const arg = rest.join(" ");
    if (name === ".graph") {
      if (/^history\b/i.test(arg)) return explore(line);
      if (/^detail\b/i.test(arg)) return detail(rest.slice(1));
      // The query as typed: its spaces may be in a string.
      return draw(line.trim().slice(name.length).trim(), line);
    }
    if (name === ".find") return find(line);
    if (EXPLORE.has(name)) return explore(line);
    return null;
  }

  ui.close.onclick = () => {
    close();
    focus();
  };
  ui.pane.addEventListener("keydown", (e) => {
    if (!exploring) {
      if (e.key === "Escape" && view?.clearSelection()) e.preventDefault();
      return;
    }
    // `/` searches, from anywhere in the pane.
    if (e.key === "/" && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      search.open();
      return;
    }
    if (e.key !== "Escape") return;
    e.preventDefault();
    // A selection is cleared first; Esc again closes the pane.
    if (view?.clearSelection()) return;
    close();
    focus();
  });

  // The theme: the view draws in the page's colours (style.css's --graph-*),
  // so it draws again when the page's data-theme or the system's changes.
  const retheme = () => view?.retheme();
  new MutationObserver(retheme).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", retheme);

  return {
    element: ui.pane,
    isOpen,
    exec,
    close,
    escape,
    /** graph.js once loaded (its test hooks: info(), nodeAt(), …), else null. */
    view: () => view,
    /** The last drawing's step times ({enter, engine, viz, …, command}), or null. */
    times: () => times,
    explored: () => explored,
    found: () => found,
    // Paired mode: graph.js's, for the drawing shown now (see the top of this file).
    /** The agent's selection: slots, or keys with {keys: true}; [] clears it. {count, missing}, or null. */
    setOtherSelection: (nodes, options) => (isOpen() ? (view?.setOtherSelection(nodes, options) ?? null) : null),
    clearOtherSelection: () => (isOpen() ? (view?.clearOtherSelection() ?? false) : false),
    /** Where the agent's selection is drawn, in CSS pixels of the canvas, {left, top, right, bottom, width, height, x, y, count}, or null. */
    otherSelectionBox: () => (isOpen() ? (view?.otherSelectionBox() ?? null) : null),
    /** Where a label ({width, height}) goes beside it, clear of `taken` ({top, bottom}): {x, y}, or null for the legend. */
    otherLabelSpot: (size, taken) => (isOpen() ? (view?.otherLabelSpot(size, taken) ?? null) : null),
    /** Preview a proposal's delta (UGR bytes) as ghosts: {nodes, edges, removedNodes, removedEdges, shown}, or null. */
    preview: (deltaBytes, options) => (isOpen() ? (view?.preview(deltaBytes, options) ?? null) : null),
    /** End the preview: whether there was one. {accept: true}: its delta is applied next. */
    exitPreview: (options) => view?.exitPreview(options) ?? false,
    /** Fit the whole drawing in what is clear of it. */
    fit: () => isOpen() && view?.fitAll(),
    /** What the host lays over the canvas (its `--graph-clear-*` lengths) has changed. */
    clearChanged: () => isOpen() && view?.clearChanged(),
    previewCounts: () => view?.previewCounts() ?? null,
    /** The drawing's positions, camera and selections ({result: true}: its UGR too), or null. */
    snapshotState: (options) => (isOpen() ? (view?.snapshotState(options) ?? null) : null),
    /** Put them back (the same drawing). */
    restoreState: (saved) => (isOpen() ? (view?.restoreState(saved) ?? false) : false),
    /** Draw what the page kept ({ugr, positions}), and put `saved` back: see showSent. */
    showSent,
    /** Apply an explore reply's delta the session gave another way (a proposal applied). */
    applyExplored,
    /** Call `listener` after each frame drawn; returns a function that stops it. */
    onFrame: (listener) => view?.onFrame(listener) ?? (() => {}),
  };
}
