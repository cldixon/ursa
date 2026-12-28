// The Graph view (`.graph`): a result's graph drawn by ursa-viz (wgpu, on
// WebGPU or else WebGL2) on a canvas in the graph pane (graph-pane.js), its
// coarse-to-fine ForceAtlas2 layout converging live in a worker
// (graph-worker.js).
//
// graph-pane.js imports this module on the first drawing only, and this module
// loads ursa-viz (a few MB, named in /viz/viz.json by its build's hash) on
// the first drawing, so a session that never draws a graph downloads none of
// it. graph-pane.js owns the pane (its markup, opening, closing, Esc, search
// and the commands sink its host gives it); this module owns what is
// in it: the status line, the legend, the canvas, the view, the layout and
// the pointer and keys.
//
// Drag (or the arrow keys) pans, the wheel (or + and -) zooms and a
// double-click on empty space (or 0) fits the graph in view. A double-click
// on a node (a double tap, or Enter with nodes selected) expands it: the pane
// sends `.expand ID` to its host's commands sink (the shell types it in the
// terminal), and the node carries a busy
// ring until the command has run (Shift: `LIMIT 5000`). A click on a node selects it,
// Shift+click adds a node to the selection (or takes it out), and a click on
// empty space (or Esc) clears it: the selected nodes carry a ring, their
// edges are drawn wide, and the pane's header, a live region, says what is
// selected ("Selected node 33: …"). A click on an edge (within 4 px of it,
// with no node under the pointer) selects the edge. Whatever is selected, the
// inspector (graph-inspector.js) shows what is known of it, in a panel over
// the right of the view: `i` moves the focus into it, and Esc back. The
// camera makes room for the panel, so no node in sight is under it (#493).
// A mouse or a pen over a node rings it and
// shows a tooltip: its key, label, SIZE BY and COLOR BY values and degree.
// On a touch screen one finger pans, two pinch to zoom (and pan), a tap
// selects a node and a double tap expands it, or fits. `f` fits the selection,
// and a search (graph-pane.js runs .find, for the host and for the pane's `/`)
// selects what it found and fits it (selectFound). The selection itself is ursa-viz's
// (its interact module): this module tells it what was clicked. Colours are
// the page's --graph-* tokens (style.css), read again when the theme changes
// (retheme).
//
// Time to the first drawing: preload() starts fetching ursa-viz and a layout
// worker (which loads it too) while the engine is still running the query
// (once this module is here: graph-pane.js first imports it when the engine
// has a graph, so that a `.graph` that fails downloads none of it);
// show() hands the worker the graph before it builds the view, so the
// layout's hierarchy is built while the page sets up its canvas; and nothing
// is drawn until the layout's first positions, not a random cloud first.
// Where edges crowd they are drawn as a field of dots (GraphView.setField),
// each dot as large as the edges through it are many, with the largest nodes
// standing over it; zoomed in to where they are few, as lines. The colours
// are COLOR BY's, or else the graph's communities (graph-communities.js).
// `a` (and `.graph detail off`: detail(), below) draws a large graph, once
// laid out, aggregated instead (#498, graph-cut.js): a cut through its
// layout's hierarchy, a disc for each group of nodes, made by the layout
// worker for the camera whenever it comes to rest. Zooming in opens the
// groups in view, down to the graph itself. It is drawn so from the start
// where the device cannot draw the field.
//
// A large graph's first drawing is the coarsest level of its layout's
// hierarchy, a few dozen discs, and then each level the layout comes to
// (#497, graph-levels.js): the graph's own nodes and edges are first drawn
// when the layout reaches them.
//
// The graph comes from the engine as one UGR buffer (ursa-viz/UGR.md), a
// graph result: ugr.js (ursa-viz/ui/ugr.js, copied in by the build) reads it
// as typed arrays over the buffer, and graph-data.js makes it the drawing.
// The view is made from the result itself (createViewFromResult), so that it
// can change in place.
//
// Acting on nodes (URSA-28, graph-menu.js): a mouse or a pen that drags a node
// moves it, and where it is dropped it is pinned: the view asks for
// `.pin ID AT x y` as it asks for `.expand ID`, and the session's pins come
// back in the result (graph-data.js's `pins`). A pinned node carries a ring
// and is held where it is pinned, whatever the layout says (holdPins). A right
// click, the menu key or Shift+F10 opens a menu of what can be done with the
// selection, and each of its actions has a key too (GRAPH_KEYS; `?` lists
// them). A graph of up to 200 nodes has them in a listbox after the canvas,
// for a screen reader. What an action did is said in a live region (say).
//
// Paired mode (a human and an agent in one session): violet is you, mint
// the agent; dashed is "not yet", solid is what happened. The agent's
// selection is drawn as a dashed mint ring round each of its nodes
// (setOtherSelection), never a fill, beside the user's own selection ring and
// changing nothing of it; otherSelectionBox() says where it is, for a label
// beside it. A proposal's delta is previewed (preview) as ghosts over the
// view: hollow dashed nodes and dashed edges for what it would add, struck
// nodes for what it would hide, with nothing written to the drawing, so
// exitPreview() leaves it exactly as it was. Nothing of either moves, so
// there is no animation to turn off under prefers-reduced-motion. And
// snapshotState() / restoreState() keep a drawing's positions, camera and
// selections, for graph tabs.
//
// Exploring (#443): an explore command (.expand, .hide, .show, .undo, .redo)
// gives a UGR delta, and applyDelta() below applies it to the view. The
// layout worker then grows: new nodes start beside their neighbours and the
// nodes there were are held or slow. The positions before each step are kept
// here, and an undo (or a redo) puts every node back where it was, with no
// layout. What this module knows of the graph (ids, degrees, the legend) is
// read again from the view's result after each delta.

import { drawingOf, dressed } from "./graph-data.js";
import { calledOf, createInspector, degreeOf, pathCommand, word as commandId } from "./graph-inspector.js";
import { createLevels } from "./graph-levels.js";
import { DISC_RADIUS, LABEL_RADIUS, MAX_LABELS, REST_MS, SEPARATION, aggregatedText, countLabel, createCuts } from "./graph-cut.js";
import { MEMBER_RADIUS, discRadii, groupedText, heaviest, idOf, pack, place, sceneOf } from "./graph-groups.js";
import { besideBox, createNames, plainNames, shorten } from "./graph-labels.js";
import { MAX_LISTED, createList, menuItems, openKeys, openMenu } from "./graph-menu.js";
import { exactMatches } from "./graph-search.js";
import { readResult } from "./ugr.js";

import { COMMUNITY, coloursOf, worthColouring } from "./graph-communities.js";
import * as timings from "./graph-timings.js";

let viz = null;
// Its WebAssembly memory, once loaded: what the view holds (memoryNow).
let vizMemory = null;
/** ursa-viz, loaded and initialised once: its module, its wasm exports and its URL. */
function loadViz() {
  viz ??= (async () => {
    const manifest = await (await fetch("/viz/viz.json")).json();
    const module = await import(manifest.module);
    const wasm = await module.default();
    vizMemory = wasm.memory;
    return { module, wasm, url: new URL(manifest.module, location.origin).href };
  })().catch((e) => {
    viz = null; // try again next time
    throw e;
  });
  return viz;
}

// A layout worker started ahead of the graph (preload), its ursa-viz loaded:
// {worker, ready}, or null.
let spare = null;

/**
 * Start what a drawing needs before the graph is known: ursa-viz, here and
 * in a layout worker. Safe to call more than once; resolves when both are
 * ready, and never rejects (show() reports a failure).
 */
export function preload() {
  const page = loadViz();
  if (!spare) {
    const worker = new Worker(new URL("./graph-worker.js", import.meta.url), { type: "module" });
    const ready = page.then(
      ({ url }) =>
        new Promise((resolve) => {
          worker.addEventListener("message", function once({ data }) {
            if (data.type !== "ready" && data.type !== "error") return;
            worker.removeEventListener("message", once);
            resolve(data);
          });
          worker.postMessage({ type: "init", module: url });
        }),
    );
    spare = { worker, ready };
  }
  return Promise.all([page, spare.ready]).catch(() => {});
}

/** The spare worker, or a new one (the page's ursa-viz `url` given to it). */
function takeWorker(url) {
  if (spare) {
    const { worker } = spare;
    spare = null;
    return worker;
  }
  const worker = new Worker(new URL("./graph-worker.js", import.meta.url), { type: "module" });
  worker.postMessage({ type: "init", module: url });
  return worker;
}

// What is drawn now, or null.
let current = null;
// Bumped by every drawing and close: a drawing started before is dropped.
let seq = 0;

const number = (n) => n.toLocaleString("en-US");
const plural = (n, one) => `${number(n)} ${one}${n === 1 ? "" : "s"}`;
/** A value for the header and legend: short, and as SQL would print a whole number. */
const short = (v) => (Number.isInteger(v) ? number(v) : Math.abs(v) >= 1e-3 && Math.abs(v) < 1e5 ? String(Number(v.toPrecision(3))) : v.toExponential(2));

/** The page's colours for the view, from its --graph-* tokens (style.css). */
export function theme() {
  const css = getComputedStyle(document.documentElement);
  const token = (name) => css.getPropertyValue(`--graph-${name}`).trim();
  return {
    background: token("bg"),
    edge: token("edge"),
    node: token("node"),
    // COLOR BY's eight categories, then "other" (index 8, as the engine numbers it).
    palette: [0, 1, 2, 3, 4, 5, 6, 7].map((i) => token(`c${i}`)).concat(token("other")),
    // The highlight layer's: paths and halos, selection rings, pins.
    highlight: token("highlight"),
    selection: token("selection"),
    pin: token("pin"),
    // The largest nodes, standing over a field of dots.
    ink: token("ink") || (dark(token("bg")) ? "#F5F3FF" : "#120E1F"),
    // Paired mode's: the agent's selection (dashed rings) and a proposal's
    // ghosts. A page without the tokens gets these, for its theme.
    agent: token("agent") || (dark(token("bg")) ? "#34D6A6" : "#0E7A5C"),
    ghost: token("ghost") || (dark(token("bg")) ? "#2F6F5C" : "#3E8F75"),
  };
}

/** Whether a CSS hex colour is dark (a dark theme's background). */
function dark(hex) {
  const m = /^#?([0-9a-f]{6}|[0-9a-f]{3})/i.exec(hex ?? "");
  if (!m) return false;
  const h = m[1].length === 3 ? [...m[1]].map((c) => c + c).join("") : m[1];
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b < 128;
}

/** The most canvas pixels drawn for each CSS pixel. */
const MAX_PIXEL_RATIO = 2;
/** Two taps this close, in ms and in CSS pixels, are a double tap. */
const DOUBLE_TAP_MS = 300;
const DOUBLE_TAP_PX = 30;
/** A finger that moves no further than this, in CSS pixels, taps; a mouse has less. */
const TAP_SLOP_PX = 8;
/** A node is dragged once a mouse or a pen has moved it this far, in CSS pixels: less is a click that slipped. */
const DRAG_SLOP_PX = 4;
/** `p` says where each node is pinned for up to this many; more are pinned where they are. */
const MAX_PLACED = 20;
/** What an action did is shown for this long, in ms. */
const SAID_MS = 5000;
/** An edge is picked by a click this near it, in CSS pixels, with no node under the pointer. */
const EDGE_REACH_PX = 4;
/** The edges drawn by weight, lightest to heaviest, and an arrowhead's length, in CSS pixels. */
const WEIGHT_PX = [0.75, 4];
const ARROW_PX = 7;
/** Past this many edges they are drawn finer, down to this share of that. */
const FINER_FROM = 200;
const FINEST = 0.5;
/** The header names this many selected nodes, and counts the rest. */
const MAX_KEYS_NAMED = 5;
/** Fitting the selection (`f`, .find) moves the camera over this long, in ms. */
const FIT_MS = 200;
// The inspector's panel (graph-inspector.css): under this width of window it
// is a sheet across the view, at most this share of its height; and what it
// keeps of the view is its own size and this much more, in CSS pixels.
const SHEET_QUERY = "(max-width: 640px)";
const SHEET_SHARE = 0.45;
const PANEL_GAP = 24;
/**
 * The camera makes room for the inspector's panel this long after the
 * selection last changed, in ms: once a second click or tap would no longer
 * make a double one, so that the node is still under the pointer for it.
 */
const ROOM_WAIT_MS = 450;
// A grouped drawing (#499): the most edges between groups that say their
// count, and how long one is on the canvas to carry it, in CSS pixels.
const COUNT_LABELS = 12;
const COUNT_SPAN = 60;
/** It zooms in by no more than this at once, and leaves this share of the canvas around the selection. */
const MAX_FIT_ZOOM = 8;
const FIT_MARGIN = 0.8;
/**
 * Up to this many nodes a step adds are marked as new, and stay where the
 * preview drew them. A step nobody previewed is laid out, unless it is at
 * most STAY_NODES nodes and one for each STAY_SHARE there were: then the
 * drawing is what it was, and they are beside the node they hang from.
 */
const MAX_FRESH = 500;
const STAY_NODES = 64;
const STAY_SHARE = 4;
/** The camera brings a preview's ghosts, or a step's new nodes, into view over this long, in ms. */
const BRING_MS = 350;
/** They are kept this far from the canvas's edges, in CSS pixels: room for their names. */
const BRING_PAD = 36;
/** Ghosts that take less of the canvas than BRING_LEAST are zoomed to, until they take BRING_SHARE of it. */
const BRING_LEAST = 0.5;
const BRING_SHARE = 0.7;
/** A key this short is said beside the name of what was pointed at. */
const SHORT_KEY = 6;

/**
 * What two pointers ask of the view when they move from `a0`, `b0` to `a1`,
 * `b1` ({x, y} each, in canvas pixels): a pan by their midpoint's movement
 * `(dx, dy)`, then a zoom by `factor`, the change in their distance, around
 * the new midpoint `(x, y)`. So what was between the fingers stays between
 * them. Fingers that start on one point zoom by nothing.
 */
export function pinch(a0, b0, a1, b1) {
  const mid = (a, b) => [(a.x + b.x) / 2, (a.y + b.y) / 2];
  const [x0, y0] = mid(a0, b0);
  const [x, y] = mid(a1, b1);
  const before = Math.hypot(a0.x - b0.x, a0.y - b0.y);
  const after = Math.hypot(a1.x - b1.x, a1.y - b1.y);
  return { dx: x - x0, dy: y - y0, factor: before > 0 && after > 0 ? after / before : 1, x, y };
}

/** Whether any node or edge of `graph` (graph-data.js's drawing) is not shown. */
function anyRemoved({ removed, edgeRemoved }) {
  for (let i = 0; i < removed.length; i++) if (removed[i] & 1) return true;
  for (let e = 0; e < edgeRemoved.length; e++) if (edgeRemoved[e] & 1) return true;
  return false;
}

/** The edges of `graph` that are shown, as copies: {src, dst}. */
function shownEdges(graph) {
  const { src, dst, removed, edgeRemoved } = graph;
  if (!anyRemoved(graph)) return { src: src.slice(), dst: dst.slice() };
  const keep = [];
  for (let e = 0; e < src.length; e++) {
    if (!(edgeRemoved[e] & 1) && !(removed[src[e]] & 1) && !(removed[dst[e]] & 1)) keep.push(e);
  }
  return { src: Uint32Array.from(keep, (e) => src[e]), dst: Uint32Array.from(keep, (e) => dst[e]) };
}

/** Each node's degree among the edges of `graph` that are shown. */
/** The edges between the groups of a grouped drawing, shown or not: what its layout is of. */
function groupEdges(graph) {
  const g = graph.grouped.groups;
  const keep = [];
  for (let e = 0; e < graph.src.length; e++) if (graph.src[e] < g && graph.dst[e] < g) keep.push(e);
  return { src: Uint32Array.from(keep, (e) => graph.src[e]), dst: Uint32Array.from(keep, (e) => graph.dst[e]) };
}

function degreesOf(graph) {
  const { src, dst, removed, edgeRemoved } = graph;
  const degree = new Float32Array(graph.n);
  if (!anyRemoved(graph)) {
    for (let e = 0; e < src.length; e++) {
      degree[src[e]]++;
      degree[dst[e]]++;
    }
    return degree;
  }
  for (let e = 0; e < src.length; e++) {
    if (edgeRemoved[e] & 1 || removed[src[e]] & 1 || removed[dst[e]] & 1) continue;
    degree[src[e]]++;
    degree[dst[e]]++;
  }
  return degree;
}

/** The most positions kept for undo and redo, in numbers (4 bytes each): older steps undo where the nodes are. */
const MAX_SAVED_POSITIONS = 16_000_000;
/**
 * From this many edges the layout's fine level takes about a minute, and
 * the status line offers saved positions instead (#502).
 */
export const SLOW_LAYOUT_EDGES = 2_000_000;

/**
 * For a drawing of `edges` edges that is being laid out, large enough that
 * it takes a minute or so: how to lay it out once and draw from that
 * (`graph` is the property graph drawn, if it is one; else "g" stands for
 * one over the edges). null for a smaller one.
 *
 *   status  for the pane's status line: the statement that saves the
 *           positions to a file, which the ursa CLI runs (on every core)
 *   copy    that statement
 *   here    the statements that do it in this session, where COPY has no
 *           disk to write to: the positions as a table, and the drawing
 *   draw    the drawing from the file, once it is added (.files add)
 */
export function positionsHint(edges, graph) {
  if (edges <= SLOW_LAYOUT_EDGES) return null;
  const g = graph ?? "g";
  const copy = `COPY (SELECT * FROM layout_fa2(${g}, compact => true)) TO 'pos.parquet'`;
  return {
    status: `the fine level takes about a minute; saved positions draw at once: ${copy}`,
    copy: `${copy};`,
    here: [`CREATE TABLE pos AS SELECT * FROM layout_fa2(${g}, compact => true);`, `.graph ${g} POSITIONS (SELECT * FROM pos)`],
    draw: `.graph ${g} POSITIONS (SELECT * FROM 'pos.parquet')`,
  };
}

/**
 * Draw the engine's graph (`sent`: {ugr, skipped, positions?}, a graph result as a UGR
 * buffer, the rows left out of it, and, with POSITIONS (query), where the
 * nodes are (x then y: they are drawn there at once, and no layout runs, #502); graph-data.js's drawingOf says what is
 * read from it: dense node indexes, each node's id, and what SIZE BY and
 * COLOR BY made, with the legend) in `stage`, replacing what was drawn. `status` is the pane's header line and `legend`
 * the legend under it; `onError(message)` is called if the view fails once
 * drawing (a lost GPU device or WebGL context, a layout that stopped).
 * `onCommand(command)` runs a command the view asks for (`.expand 33`, for a
 * double-click on node 33) through the host's commands sink (the shell's
 * terminal runs it as a typed one), and resolves
 * once it has run.
 *
 * `run(command)` runs a command the inspector's buttons ask for, through
 * the same sink, and
 * `inspect(args)` asks the engine for a node's or an edge's row (the engine
 * worker's `inspect`): the inspector's buttons and rows.
 * `inspector`, if given, is the host's place for the inspector (an element):
 * the panel is docked there, not floated over the view (see mountInspector).
 * `onSelect(slots)`, if given, hears the user's selection each time it
 * changes (node slots, in the order selected): paired mode's page sends it
 * to the session (selection.set).
 * `onFind()`, if given, opens the pane's search box (the menu's "Find nodes").
 * `explore: false` is a view to look at and select in, and no more (the
 * Console's core page): no menu, no key or double-click that changes what is
 * drawn, no moving a node, and no inspector: the host says what is selected
 * (selected()), and what the sizes and colours mean (legendOf()).
 * `prefix` is the ids' (the list of nodes has them).
 * `times` gets the moments each step ended (performance.now()), for
 * graphTimings. Resolves once the view is made (it draws when the layout's
 * first positions come), to {nodes, edges, backend, drawnAs, saved, graph}:
 * `saved` whether it is drawn at saved positions, `graph` the property
 * graph drawn, if it is one.
 */
export async function show(stage, sent, { status, legend, onError, onCommand, times = {}, run, inspect, inspector = null, onSelect = null, onFind = null, prefix = "graph", explore = true }) {
  close();
  if (!explore) onCommand = null;
  // What is drawn: read again from the view's result after each delta.
  let graph = drawingOf(readResult(sent.ugr), sent.skipped);
  const mine = ++seq;
  status.textContent = `Loading graph view… ${plural(graph.n, "node")} · ${plural(graph.src.length, "edge")}`;
  const { module, url } = await loadViz();
  times.viz ??= performance.now();
  if (mine !== seq) throw new Error("replaced by a newer drawing");

  // The layout first: its hierarchy is built while the view is made here.
  const worker = takeWorker(url);
  {
    // graph.layout, {kind: "rings" | "layers", level}, asks for a fixed layout
    // (graph-worker.js): each node's distance or layer in `level`.
    const start = { type: "start", n: graph.n, module: url, layout: graph.layout, communities: worthColouring(graph) };
    if (graph.grouped) {
      // A grouped drawing (#499): the groups are laid out, by the edges
      // between them. A member is placed in its group's disc.
      const { src, dst } = groupEdges(graph);
      worker.postMessage({ ...start, n: graph.grouped.groups, layout: undefined, src, dst }, [src.buffer, dst.buffer]);
    } else if (sent.positions) {
      // Saved positions (#502): the worker's layout is at them, with
      // nothing to run, for an expansion to grow from. A copy: these are
      // the view's to draw.
      const { src, dst } = shownEdges(graph);
      const positions = sent.positions.slice();
      worker.postMessage({ ...start, layout: undefined, src, dst, positions }, [src.buffer, dst.buffer, positions.buffer]);
    } else if (graph.adjacency && !anyRemoved(graph)) {
      // The engine had the adjacency to send: the layout uses it as it is
      // (a copy of it: the result's buffer stays this page's).
      // The edges go too, in this page's numbering: the order to draw them
      // in (#495) is an order of these, which an adjacency does not have.
      const adjacency = { offsets: graph.adjacency.offsets.slice(), targets: graph.adjacency.targets.slice() };
      const { src, dst } = shownEdges(graph);
      worker.postMessage({ ...start, adjacency, src, dst }, [adjacency.offsets.buffer, adjacency.targets.buffer, src.buffer, dst.buffer]);
    } else {
      const { src, dst } = shownEdges(graph);
      worker.postMessage({ ...start, src, dst }, [src.buffer, dst.buffer]);
    }
    times.posted = performance.now();
  }
  // The view is made in pieces, with turns of the event loop between them
  // (#426), and a small graph's layout is done before the last: what the
  // worker says meanwhile is kept for the handlers below.
  const early = [];
  worker.onmessage = (e) => early.push(["message", e]);
  worker.onerror = (e) => {
    e.preventDefault();
    early.push(["error", e]);
  };

  // At most 2 canvas pixels a CSS pixel: a phone at 3 would fill 2.25 times
  // the pixels each frame for a picture no sharper to the eye.
  const dpr = Math.min(window.devicePixelRatio || 1, MAX_PIXEL_RATIO);
  const canvas = document.createElement("canvas");
  canvas.tabIndex = 0;
  canvas.setAttribute("role", "application");
  canvas.setAttribute("aria-roledescription", "graph");
  // Whether the view draws crowded edges as dots, once there is a view.
  let dots = false;
  const describeCanvas = (nodes, edges) => {
    const styled = [graph.sizeBy && `sized by ${graph.sizeBy}`, graph.colorBy && `coloured by ${graph.colorBy}`, graph.weightBy && `edges as wide as their ${graph.weightBy}`].filter(Boolean).join(" and ");
    canvas.setAttribute(
      "aria-label",
      `Graph of ${plural(nodes, "node")} and ${plural(edges, "edge")}${styled ? `, ${styled} (see the legend)` : ""}. ` +
        "Drag or arrow keys to pan, wheel, pinch or plus and minus to zoom, double-click empty space or press 0 to fit. " +
        "Click a node to select it, Shift+click to add another, click empty space or press Escape to clear the selection. " +
        (explore
          ? "Double-click or double tap a node, or press Enter with nodes selected, to add its neighbours. Slash finds nodes, F fits the selection. " +
            "Drag a node to move it and pin it there. Right-click, or press the menu key, for what can be done with the selection; question mark lists the keys. "
          : "Alt and an arrow select the nearest node that way, and the square brackets go through its neighbours. F fits the selection. ") +
        (dots
          ? "Where edges crowd they are drawn as dots, larger where more of them cross; zoom in to see each. Press A to draw a large graph as groups of nodes, and again for every node and edge."
          : "A large graph is drawn as groups of nodes once it is laid out, which open as the view zooms in: click a group to select its nodes, and press A for every node and edge.") +
        (graph.grouped ? ` This one is drawn as its groups, ${groupedText(graph.grouped.by, graph.grouped.groups)}: double-click a group, or press Enter with it selected, to open it where it is, and again to close it.` : ""),
    );
  };
  describeCanvas(graph.n, graph.src.length);
  // The hovered node's tooltip: for the pointer only (the header says what
  // is selected, for everyone), so assistive technology is not told of it.
  const tip = document.createElement("div");
  tip.className = "graph-tip";
  tip.setAttribute("aria-hidden", "true");
  tip.hidden = true;
  // What an action did: said to everyone, and shown for a few seconds.
  const said = document.createElement("div");
  said.className = "graph-said quiet";
  said.setAttribute("role", "status");
  stage.replaceChildren(canvas, tip, said);
  const size = () => [Math.max(1, Math.round(canvas.clientWidth * dpr)), Math.max(1, Math.round(canvas.clientHeight * dpr))];
  [canvas.width, canvas.height] = size();

  // A turn of the event loop: reading the result and sending its edges to
  // the layout, counting the degrees, and the view reading the result
  // again are three tasks of the page, not one long one (#426, #520).
  await new Promise((resolve) => setTimeout(resolve));
  const degree = degreesOf(graph);
  await new Promise((resolve) => setTimeout(resolve));
  let view;
  try {
    // From the result, not its edge list alone: a view made so takes deltas.
    view = await module.createViewFromResult(canvas, sent.ugr);
  } catch (e) {
    worker.terminate();
    canvas.remove();
    throw new Error(String(e?.message ?? e));
  }
  times.view = performance.now();
  if (mine !== seq) {
    worker.terminate();
    freeView(view);
    canvas.remove();
    throw new Error("replaced by a newer drawing");
  }
  view.setTheme(theme());
  view.setPixelRatio(dpr);
  // Where the edges crowd they are a field of dots, each as large as the
  // edges through it are many. (A grouped drawing's edges are few, and each
  // stands for many.)
  dots = !graph.grouped && view.setField(true);
  describeCanvas(graph.n, graph.src.length);
  // The nodes' sizes and colours are this page's, not the view's own reading
  // of the result: SIZE BY's values, or else degree, so hubs read as hubs
  // (radius in CSS pixels), and COLOR BY's eight categories, then "other".
  // Set again after each delta, for every node.
  const style = (degree) => {
    if (graph.size) view.sizeBy(graph.size, 3 * dpr, 14 * dpr);
    else view.sizeBy(degree, 1.5 * dpr, 8 * dpr);
    // A grouped drawing's discs take their group's colour, and so do the
    // members of an open one.
    if (graph.grouped) view.colorBy(graph.grouped.color);
    else if (graph.color) view.colorBy(graph.color);
    // The edges' (URSA-27). A grouped drawing's edges stand for many each,
    // and are drawn by how many.
    if (graph.grouped) return;
    // Many of them in the same room are drawn finer, or they are a blot.
    const fine = Math.max(FINEST, Math.min(1, Math.sqrt(FINER_FROM / Math.max(1, graph.src.length))));
    view.weighBy(graph.weight, WEIGHT_PX[0] * dpr, WEIGHT_PX[1] * fine * dpr);
    view.setArrows(graph.directed ? ARROW_PX * (0.5 + 0.5 * fine) * dpr : 0);
  };
  style(degree);
  // A selection shows its nodes' edges too.
  view.selectionEdges = true;
  // Saved positions: the nodes are where POSITIONS put them, from the
  // first frame.
  const placed = !graph.grouped && sent.positions?.length === 2 * view.nodeCount;
  if (placed) view.setPositions(sent.positions);
  // A group's disc is drawn around its node, up to the level renderer's
  // greatest radius (12% of the shorter side): a fit leaves room for it.
  // And it is a fit of the groups: a group that opens does not move the
  // camera.
  const padFit = () => graph.grouped && view.setFitPadding(0.12 * Math.min(canvas.width, canvas.height) + 8 * dpr, graph.grouped.groups);
  padFit();
  view.fit();

  // What node `i` is called on the canvas: its name, or else its id.
  const nameOf = (i) => graph.nameOf(i) ?? String(graph.ids.get(i));
  // And what its label there says: of long names, the part that tells them
  // apart; and of the node pointed at, its short key too, which is what one
  // types to find it.
  let plain = null;
  const labelOf = (i) => {
    plain ??= plainNames(graph.n, graph.nameOf);
    const key = String(graph.ids.get(i));
    const name = plain(i) ?? key;
    const pointedAt = state.hovered === i || state.selection.includes(i);
    return pointedAt && name !== key && key.length <= SHORT_KEY && !graph.grouped ? `${shorten(name)} · ${key}` : shorten(name);
  };

  const state = {
    canvas,
    view,
    worker,
    ids: graph.ids,
    degree,
    graph,
    nodes: graph.n,
    edges: graph.src.length,
    backend: view.backend === "Gl" ? "WebGL2" : "WebGPU",
    iterations: 0,
    level: null,
    levels: null,
    // The levels of the layout's hierarchy as they arrive (#497), and how
    // many nodes the one drawn in place of the graph has (null: the graph
    // is drawn).
    hierarchy: createLevels({ animate: !matchMedia("(prefers-reduced-motion: reduce)").matches }),
    groups: null,
    // Called after each frame drawn (onFrame): a label that follows what
    // is drawn, as otherSelectionBox()'s does, is placed again.
    frameListeners: new Set(),
    // The aggregated view (#498): the cuts through the layout's hierarchy
    // drawn in place of the graph once it is laid out; the timer of the
    // next one, asked for when the camera has rested; the camera of the
    // last frame; and the labels of the groups on the canvas.
    // (A grouped drawing is its own aggregation: no cut is asked for.)
    cuts: createCuts({ nodes: graph.n, edges: graph.src.length, detail: fullDetail ?? dots, separation: SEPARATION * dpr, ...(graph.grouped ? { from: Infinity } : {}) }),
    // A grouped drawing (#499, graph-groups.js): where the layout has the
    // groups (x for each, then y), and the radius each open group's disc
    // has, in the layout's units: what it had when the group opened.
    groupXY: null,
    radii: new Map(),
    cutRest: 0,
    // Whether a cut, or the graph in place of one, has come since the last
    // frame: it, and its labels, are on the canvas once a frame has drawn
    // them (URSA-19).
    cutUndrawn: false,
    camera: null,
    labels: [],
    // What each frame of a coarse level cost, in ms: the time to the next
    // animation frame, as the frame budget measures a moving frame.
    levelFrames: [],
    // Nothing is drawn before the layout's first positions. Saved positions
    // (#502) are there from the start, and there is no layout to wait for.
    positioned: placed,
    layoutDone: placed,
    saved: placed,
    // The first frame of saved positions is drawn as a moving one: within
    // the frame budget, at once, and then everything at rest.
    kick: placed,
    // The layout is placing an expansion's nodes, not laying the graph out.
    growing: false,
    // Bumped by each delta that moves the layout on: the worker's positions
    // of a graph before it are dropped.
    epoch: 0,
    // Deltas applied so far.
    deltas: 0,
    // The page's own sizes and colours, over the result's (mark), or null.
    marks: null,
    // Whether the edges are drawn as a field of dots where they crowd.
    dots,
    // Each node's community, as the layout worker found them, or null.
    communities: null,
    // For each node, how many of its edges in the property graph lead to
    // something not shown (the engine's count: setNotShown), or null.
    notShown: null,
    // The nodes with a command running or queued: index -> {count, ring}.
    busy: new Map(),
    // The selected nodes' indexes, in the order selected (the view's), and
    // the node under the pointer.
    selection: [],
    // How many nodes the search that made the selection matched (0: none did).
    matched: 0,
    // The camera is moving to fit the selection.
    fitting: false,
    // The selected edge, {edge, src, dst} (its index and its ends'), or null.
    edge: null,
    // The nodes the last step added, marked until the next step or a click
    // elsewhere, and whether another client's step did (a proposal applied).
    fresh: new Set(),
    // The pinned nodes, marked with a small ring (the highlight layer's).
    pinned: new Set(),
    freshTheirs: false,
    // The pinned nodes, and where each is held ([x, y] in the layout's units;
    // null for one pinned where it is, until the layout has a place for it).
    pins: new Map(),
    // The nodes dragged (one under the pointer, or dropped and its `.pin` not
    // yet run): where each is, as in `pins`, and it is held there too.
    held: new Map(),
    heldMoved: false,
    // Each drop's `.pin` that has not run yet: {command, node, from, to}.
    drops: [],
    // Whether the layout's nodes are not all where they are drawn.
    offLayout: false,
    // The node a path starts from: the inspector's and the menu's (path.from).
    path: { from: null },
    menu: null,
    keys: null,
    hovered: null,
    hoverPicks: 0,
    tip,
    frames: 0,
    // The frame at rest is being drawn in slices (#496), and the timer of the next.
    refining: false,
    refine: 0,
    // The layout worker's wasm memory, in bytes, as its last message gave it.
    layoutMemory: null,
    paused: false,
    pending: null,
    frame: 0,
    // The timer for the frame that draws every edge once the view rests
    // (#495), and whether the layout worker numbers the edges as the view
    // does (it is sent only the edges shown), so that its order is the view's.
    rest: 0,
    orderable: !anyRemoved(graph),
    // How long the worker took to order the edges, in ms, once it has.
    orderMs: null,
    times,
    cleanup: [],
  };
  // The nodes' names (URSA-26, graph-labels.js), once they are where they
  // will stay: a layout that is running would shuffle them. A grouped
  // drawing's discs, and a cut's, have labels of their own (placeLabels).
  state.names = createNames({
    stage,
    canvas,
    dpr,
    view: () => view,
    nodes: () => view.nodeCount,
    text: labelOf,
    marked: (i) => (state.selection.includes(i) ? "selected" : state.hovered === i ? "hovered" : state.fresh.has(i) ? "fresh" : null),
    theirs: () => state.freshTheirs,
    ready: () => current === state && !state.paused && !graph.grouped && state.positioned && (state.layoutDone || state.growing),
  });
  state.cleanup.push(() => state.names.remove());
  // What an action did, for the live region over the view.
  let saidTimer = 0;
  state.say = (text, { error = false } = {}) => {
    clearTimeout(saidTimer);
    said.classList.toggle("error", error);
    said.classList.toggle("quiet", !text);
    // The same words again are said again.
    if (said.textContent === text) said.textContent = "";
    said.textContent = text;
    saidTimer = setTimeout(() => {
      said.classList.add("quiet");
      said.textContent = "";
    }, error ? 3 * SAID_MS : SAID_MS);
  };
  state.cleanup.push(() => {
    clearTimeout(saidTimer);
    said.remove();
    state.menu?.close();
    state.keys?.close();
  });
  // The page's font can come after the first names are measured.
  document.fonts?.ready.then(() => {
    if (current !== state) return;
    state.names.measure();
    state.redraw?.(false);
  });
  current = state;
  // The `.graph` action, for graphTimings: shown by the first frame.
  {
    const shown = timings.action(times.command ?? ".graph", times.enter ?? times.viz);
    if (times.engine !== undefined && times.enter !== undefined) shown.engine = times.engine - times.enter;
    shown.delta = times.view - (times.engine ?? times.viz);
    state.cleanup.push(() => timings.drop(shown));
  }
  renderLegend(legend, graph);
  state.drawnAs = graph.drawnAs;

  // What is known of node `i`, for the tooltip and the header: its key, its
  // label (the vertex table it is of), its degree, and its SIZE BY and COLOR
  // BY values, as [name, value] pairs.
  const describe = (i) => {
    // A group, or a member of an open one: what the result says of it.
    if (graph.grouped) return { id: idOf(graph.grouped, state.ids, i), label: graph.grouped.isGroup(i) ? null : graph.labelOf(i), degree: state.degree[i], values: graph.valuesOf(i), notShown: 0, group: graph.grouped.isGroup(i) };
    const values = [];
    const name = graph.nameOf(i);
    if (name !== null && name !== String(state.ids.get(i))) values.push([graph.labelBy, name]);
    if (graph.size && graph.sizeBy !== graph.labelBy) values.push([graph.sizeBy, Number.isNaN(graph.size[i]) ? "none" : short(graph.size[i])]);
    if (graph.color) values.push([graph.colorBy, categoryName(graph, graph.color[i], i)]);
    return { id: state.ids.get(i), label: graph.labelOf(i), degree: state.degree[i], values, notShown: state.notShown?.[i] ?? 0 };
  };
  // The selection, as the header says it: "Selected node 33: …", or the
  // nodes' keys when there are several.
  const selectionText = () => {
    const nodes = state.selection;
    if (state.edge) {
      const { edge, src, dst } = state.edge;
      const weight = graph.weight?.[edge];
      return `Selected edge ${nameOf(src)} → ${nameOf(dst)}${Number.isFinite(weight) ? `: ${graph.weightBy} ${short(weight)}` : ""}`;
    }
    if (nodes.length === 1 && graph.grouped) {
      const d = describe(nodes[0]);
      return `Selected ${d.group ? "" : "node "}${d.id}: ${d.values.map(([name, value]) => `${name} ${value}`).join(", ")}`;
    }
    if (nodes.length === 1) {
      const d = describe(nodes[0]);
      // SIZE BY degree is the degree already said.
      const name = nameOf(nodes[0]);
      const named = name !== String(d.id);
      const { value: own, others } = degreeOf(d.values, d.degree);
      const values = others.filter(([by, value]) => !(named && by === graph.labelBy && value === name));
      // The +N a badge would say: what a double-click starts to add.
      const parts = [d.label && `label ${d.label}`, own === null ? `degree ${number(d.degree)}` : `degree ${own} (${number(d.degree)} drawn)`, ...values.map(([name, value]) => `${name} ${value}`), d.notShown > 0 && `+${number(d.notShown)} not shown`];
      return `Selected node ${calledOf({ key: String(d.id), name })}: ${parts.filter(Boolean).join(", ")}`;
    }
    const keys = nodes.slice(0, MAX_KEYS_NAMED).map((i) => (graph.grouped ? idOf(graph.grouped, state.ids, i) : nameOf(i)));
    const more = nodes.length - keys.length;
    // A search that matched more than it selected says how many (.find's cap).
    const of = state.matched > nodes.length ? ` of ${number(state.matched)} matching` : "";
    return `Selected ${number(nodes.length)}${of} nodes: ${keys.join(", ")}${more ? ` and ${number(more)} more` : ""}`;
  };

  // The header: what is selected, then the graph's size and how far the
  // layout is.
  const header = () => {
    // A cut is drawn in place of the graph (#498): always said, and first,
    // where a narrow pane does not cut it off.
    const shown = state.cuts.shown;
    const g = graph.grouped;
    // A grouped drawing (#499): its groups and what they stand for, and
    // the groups that are open.
    const counts = g
      ? `${groupedText(g.by, g.groups)} of ${plural(g.total, "node")}${g.open.length ? ` · ${number(g.open.length)} open` : ""}`
      : `${shown ? aggregatedText(shown.groups, state.nodes) : plural(state.nodes, "node")} · ${plural(state.edges, "edge")}`;
    // The rule that drew it (graph-data.js's drawnAs): the pane never guesses silently.
    const drawn = graph.drawnAs ? ` · drawn as ${graph.drawnAs}` : "";
    let text;
    if (state.selection.length || state.edge) {
      text = `${selectionText()} · ${counts}`;
    } else if (state.layoutDone) {
      text = `${counts}${drawn}${state.saved ? " · saved positions" : ""} · Done`;
    } else if (state.growing) {
      text = `${counts}${drawn} · Placing the new nodes`;
    } else if (state.levels !== null) {
      // A coarse level drawn in place of the graph says how many nodes it has.
      const groups = state.groups === null ? "" : ` · ${plural(state.groups, "group")}`;
      // A layout that will take a minute says how to save one (#502).
      const hint = positionsHint(state.edges, graph.name);
      text = `${counts}${drawn} · Laying out · level ${state.levels - state.level} of ${state.levels}${groups}${hint ? ` · ${hint.status}` : ""}`;
    } else {
      text = `Loading graph view… ${counts}`;
    }
    // The frame at rest is being drawn in slices (#496): what is on the
    // canvas is not yet everything.
    if (state.refining && state.layoutDone) text += " · refining…";
    // Only when it changes: the line is a live region.
    if (status.textContent !== text) status.textContent = text;
    status.title = `${counts}${drawn} · drawn with ${state.backend}`;
  };
  state.header = header;
  header();

  let failed = false;
  const fail = (message) => {
    if (failed || current !== state) return;
    failed = true;
    close();
    onError(message);
  };

  // Frames: drawn when something changed (new positions, a pan or zoom), not
  // every animation frame, so an idle view costs nothing.
  const draw = (frameTime) => {
    state.frame = 0;
    let movingNow = false;
    if (current !== state || state.paused || !state.positioned) return;
    // The level drawn, its nodes on their way out from their parents or in
    // place (#497); or the graph's own, on their way out from level 1.
    const split = state.hierarchy.frame(performance.now());
    if (split && split.level > 0) {
      if (state.groups !== null) view.setLevelPositions(split.xy);
    } else if (split && split.xy.length === 2 * view.nodeCount) {
      holdPins(state, split.xy);
      view.setPositions(split.xy);
      state.pending = null;
    } else if (!takePending(state) && state.heldMoved) {
      const xy = view.positions();
      if (holdPins(state, xy)) view.setPositions(xy);
    }
    state.heldMoved = false;
    try {
      const start = performance.now();
      // Within the frame budget (#495): while the view moves, as many edges
      // as fit in a frame; at rest, all of them.
      // A layout that is running is movement, between its positions too.
      if (!state.layoutDone || state.kick) view.keepMoving();
      state.kick = false;
      const moving = view.renderFrame(frameTime);
      movingNow = moving;
      const end = performance.now();
      timings.frameDrawn(start, end);
      state.frames++;
      times.firstDraw ??= end;
      if (moving) budgeted(frameTime);
      else if (view.refining) refineSoon();
      refiningIs(view.refining);
      if (split?.moving) redraw(false);
    } catch (e) {
      fail(`the graph view stopped drawing: ${String(e?.message ?? e)}`);
      return;
    }
    placeBusy();
    cameraLooked();
    placeLabels();
    state.names.frame(movingNow);
    state.cutUndrawn = false;
    for (const listener of state.frameListeners) {
      try {
        listener();
      } catch (e) {
        console.warn(`a frame listener failed: ${String(e?.message ?? e)}`);
      }
    }
  };
  // Refinement at rest (#496). A frame at rest that does not fit in a frame
  // is not drawn at once: renderFrame leaves the canvas as it is, and the
  // view draws everything offscreen a slice a task, each sent when the GPU
  // has finished the last, so a pan or a zoom begun meanwhile waits for one
  // slice at most. Then a frame, which has everything, and so has every
  // frame at rest after it; the frames of the next pan or zoom draw it
  // under their own, moved as the camera is. If the view moved or changed
  // meanwhile, the slices stop and that frame is the one that shows it.
  const refine = () => {
    state.refine = 0;
    if (current !== state) return;
    // Not while a snapshot reads the view (inked): the view is borrowed.
    if (state.paused) return void (state.refine = setTimeout(refine, 50));
    try {
      if (view.refine(performance.now())) state.refine = setTimeout(refine);
      else redraw(false);
    } catch (e) {
      fail(`the graph view stopped drawing: ${String(e?.message ?? e)}`);
    }
  };
  const refineSoon = () => {
    state.refine ||= setTimeout(refine);
  };
  // The status line says so while slices remain.
  const refiningIs = (on) => {
    if (state.refining === on) return;
    state.refining = on;
    header();
  };
  state.cleanup.push(() => clearTimeout(state.refine));
  // After a moving frame: what it cost, which the budget follows, is the
  // time to the next animation frame (with no GPU the browser rasterises on
  // this thread first; with one, a late frame misses a refresh), from one
  // frame's time to the next's: whole refreshes, whenever in its frame each
  // callback ran. And if it left anything out, a frame with everything once
  // nothing has moved for a while.
  const budgeted = (frameTime) => {
    // A frame of a coarse level (#497): its cost is kept too, for graphTimings.
    const level = state.groups !== null;
    requestAnimationFrame((next) => {
      if (current !== state || state.paused) return;
      view.frameCost(next - frameTime);
      if (level) state.levelFrames.push(next - frameTime);
    });
    clearTimeout(state.rest);
    state.rest = view.framePartial ? setTimeout(rested, view.frameRestMs + 1) : 0;
  };
  // Nothing has moved for a while: everything, unless the layout is still
  // running (its next positions are on their way: look again later).
  const rested = () => {
    if (current !== state) return;
    if (state.layoutDone) redraw(false);
    else state.rest = setTimeout(rested, view.frameRestMs);
  };
  state.cleanup.push(() => clearTimeout(state.rest));
  // The order the layout worker gives the edges, most important first: the
  // view writes it to the GPU a piece a task, and draws the order it had
  // until the new one is whole. A frame with every edge is the same either way.
  const orderEdges = ({ order, ms }) => {
    if (!state.orderable || current !== state) return;
    // Not while a snapshot reads the view (inked): the view is borrowed.
    if (state.paused) return void setTimeout(() => orderEdges({ order, ms }), 50);
    state.orderMs = ms;
    try {
      view.setEdgeOrder(order);
    } catch {
      // Not an order of this view's edges: they stay as they are.
      return;
    }
    const more = () => {
      if (current !== state) return;
      if (state.paused) return void setTimeout(more, 50);
      // A run a task, each once the GPU has taken the last (#501).
      if (view.orderEdges(undefined, true)) setTimeout(more);
    };
    more();
  };
  // The aggregated view (#498, graph-cut.js). Once the layout is done, and
  // whenever the camera has then been still for REST_MS, the layout worker
  // is asked for a cut through its hierarchy at that camera; its answer is
  // drawn in place of the graph, or says that the graph itself is to be
  // (zoomed in to its own nodes). Meanwhile the last cut is drawn, moved
  // as the camera is.
  const askCut = () => {
    state.cutRest = 0;
    if (current !== state || !state.layoutDone || !state.cuts.on) return;
    // Not while a snapshot reads the view (inked): the view is borrowed.
    if (state.paused) return void cutSoon(50);
    const message = state.cuts.request(view.camera());
    if (message) worker.postMessage(message);
  };
  const cutSoon = (ms = REST_MS) => {
    clearTimeout(state.cutRest);
    state.cutRest = state.layoutDone && state.cuts.on ? setTimeout(askCut, ms) : 0;
  };
  state.cleanup.push(() => clearTimeout(state.cutRest));
  // After a frame: if the camera is not where the last frame had it, a
  // cut once it rests.
  const cameraLooked = () => {
    if (!state.cuts.on || !state.layoutDone) return;
    const camera = view.camera();
    const was = state.camera;
    state.camera = camera;
    if (was && camera.every((v, i) => v === was[i])) return;
    cutSoon();
  };
  // A cut again, asked for afresh: the one drawn was cleared for a step.
  const cutAgain = () => {
    state.cuts.setDetail(!state.cuts.wanted);
    cutSoon(0);
  };
  // The graph itself again, in place of a cut.
  const leaveCut = () => {
    view.clearLevel();
    placeLabels();
    state.cutUndrawn = true;
    header();
    redraw(false);
  };
  const applyCut = (data) => {
    if (current !== state) return;
    if (state.paused) return void setTimeout(() => applyCut(data), 50);
    const was = state.cuts.shown !== null;
    const what = state.cuts.answer(data);
    if (what === "stale") return;
    if (what !== "cut") return void (was && leaveCut());
    try {
      view.setCut(data.xy, data.mass, data.members, data.of, data.src, data.dst, data.weight, data.totalEdges, DISC_RADIUS * dpr);
    } catch {
      // Not a cut of what is drawn (the graph changed meanwhile): the graph itself.
      if (state.cuts.drop() || was) leaveCut();
      return;
    }
    state.cutUndrawn = true;
    header();
    redraw(false);
  };
  // Full detail forced, or let go (`a`, `.graph detail`).
  state.setDetail = (detail) => {
    if (state.cuts.setDetail(detail)) leaveCut();
    else header();
    if (!detail) cutSoon(0);
  };
  // The groups' labels: how many nodes each disc that is large enough
  // stands for, over the canvas.
  const placeLabels = () => {
    const g = graph.grouped;
    const found = state.cuts.shown || (g && state.positioned) ? view.groupLabels(LABEL_RADIUS * dpr, MAX_LABELS) : [];
    // What to say and where, in CSS pixels, the most important first.
    const wanted = [];
    for (let i = 0; i < found.length; i += 5) {
      const [group, x, y, radius, members] = found.slice(i, i + 5);
      // A grouped drawing's disc says its group too; an open one's label
      // is over its rim, clear of its members.
      const text = g ? `${g.names.get(group)} · ${countLabel(members)}` : countLabel(members);
      const above = g && g.open.includes(group) ? radius + 10 * dpr : 0;
      wanted.push([text, x / dpr, (y - above) / dpr]);
    }
    if (g && state.positioned) {
      // The heaviest edges between groups say their counts, halfway
      // along, where they are long enough on the canvas to carry one.
      graph.heaviest ??= heaviest(graph.result, g, COUNT_LABELS);
      const [w, h] = [canvas.width, canvas.height];
      for (const { src, dst, count } of graph.heaviest) {
        const [a, b] = [view.nodePixel(src), view.nodePixel(dst)];
        const [x, y] = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
        if (Math.hypot(a[0] - b[0], a[1] - b[1]) < COUNT_SPAN * dpr || x < 0 || x > w || y < 0 || y > h) continue;
        wanted.push([number(count), x / dpr, y / dpr]);
      }
    }
    while (state.labels.length < wanted.length) {
      const label = document.createElement("div");
      label.className = "graph-group";
      label.setAttribute("aria-hidden", "true");
      stage.append(label);
      state.labels.push(label);
    }
    // A label that would lie over one already placed is left out.
    const placed = [];
    state.labels.forEach((label, i) => {
      label.hidden = true;
      if (i >= wanted.length) return;
      const [text, cx, cy] = wanted[i];
      const [w, h] = [7 * text.length + 12, 18];
      if (placed.some((b) => Math.abs(b[0] - cx) < (b[2] + w) / 2 && Math.abs(b[1] - cy) < (b[3] + h) / 2)) return;
      placed.push([cx, cy, w, h]);
      if (label.textContent !== text) label.textContent = text;
      label.style.left = `${cx}px`;
      label.style.top = `${cy}px`;
      label.hidden = false;
    });
  };
  state.cleanup.push(() => {
    for (const label of state.labels) label.remove();
    state.labels = [];
  });
  // `input` unless the layout or a test asked: graphTimings' frame intervals
  // are of frames the user's movement asked for.
  const redraw = (input = true) => {
    if (input) timings.frameAsked();
    if (!state.frame) state.frame = requestAnimationFrame(draw);
  };
  state.redraw = redraw;
  // An action with nothing to draw (a click that changes no selection) is
  // shown by the next frame the browser paints.
  const shownSoon = () => {
    if (!state.frame) requestAnimationFrame(() => current === state && timings.painted());
  };

  // The layout, in a worker of its own: a slow iteration never holds up a frame.
  const fromWorker = ({ data }) => {
    if (current !== state) return;
    if (data.times) for (const [k, v] of Object.entries(data.times)) times[k] ??= v - (performance.timeOrigin - data.origin);
    if (data.memory) state.layoutMemory = data.memory;
    // The edges' drawing order (#495) is of the edges the layout started
    // with, whatever was added since.
    if (data.type === "order") return orderEdges(data);
    // So are the communities: nodes added since take a neighbour's.
    if (data.type === "communities") return colourBy(data.of);
    // Of a graph before the last delta: not what is drawn now.
    if (data.type !== "error" && (data.epoch ?? 0) !== state.epoch) return;
    if (data.type === "cut") return applyCut(data);
    if (graph.grouped) return fromGroupLayout(data);
    if (data.type === "level" || data.type === "levelPositions") {
      // The layout at a level of its hierarchy (#497): drawn in place of
      // the graph while it is a coarse one. Level 0 is the graph itself:
      // its positions follow, and its nodes come out from level 1's.
      times.firstPositions ??= performance.now();
      if (data.type === "levelPositions") state.hierarchy.place(data.level, data.xy);
      else {
        state.hierarchy.add(data, performance.now());
        if (data.level > 0) {
          view.setLevel(data.level, data.levels, data.mass, data.src, data.dst, data.weight, data.totalEdges);
          state.groups = data.n;
        }
      }
      if (data.level === 0) return;
      state.iterations = data.iterations;
      state.level = data.level;
      state.levels = data.levels;
      state.positioned = true;
      header();
      redraw(false);
    } else if (data.type === "positions") {
      if (data.xy.length !== 2 * view.nodeCount) return;
      times.firstPositions ??= performance.now();
      // The graph itself, from here on.
      if (state.groups !== null) {
        view.clearLevel();
        state.groups = null;
        times.graphDrawn ??= performance.now();
      }
      state.hierarchy.place(0, data.xy);
      state.pending = data.xy;
      state.iterations = data.iterations;
      state.level = data.level;
      state.levels = data.levels;
      state.positioned = true;
      header();
      redraw(false);
      // The nodes moved under a pointer at rest.
      if (pointerAt) hoverSoon();
    } else if (data.type === "done") {
      times.done ??= performance.now();
      state.layoutDone = true;
      state.growing = false;
      placePins();
      header();
      // The names come now.
      redraw(false);
      bringFresh();
      // Laid out: aggregated from here, if it is large (#498).
      cutSoon(0);
    } else if (data.type === "error") {
      fail(`the layout stopped: ${data.message}`);
    }
  };
  // The communities the layout worker found, coloured where the drawing has
  // no colours of its own.
  const coloured = (graph) => (state.communities ? coloursOf(graph, state.communities, degreesOf(graph)) : graph);
  const colourBy = (of) => {
    if (!of) return;
    // Not while a snapshot reads the view (inked): the view is borrowed.
    if (state.paused) return void setTimeout(() => current === state && colourBy(of), 50);
    state.communities = of;
    if (graph.color) return;
    graph = coloured(graph);
    style(state.degree);
    renderLegend(legend, graph);
    describeCanvas(state.nodes, state.edges);
    showTip();
    redraw(false);
  };
  // A grouped drawing (#499). Its scene: a disc for each group and a
  // point for each member of an open one (graph-groups.js), drawn in place
  // of the graph as a cut is. Set again when the result changes.
  const setScene = () => {
    const g = graph.grouped;
    const scene = sceneOf(graph.result, g, state.radii, MEMBER_RADIUS * dpr);
    const xy = place(g, state.groupXY ?? new Float32Array(2 * g.groups), state.radii, graph.n);
    view.setCut(xy, scene.mass, scene.members, scene.of, scene.src, scene.dst, scene.weight, scene.totalEdges, undefined, scene.kinds);
    view.setPositions(xy);
    state.pending = null;
  };
  // The radius an open group's disc has from here on, in the layout's
  // units: the one its closed disc is drawn with now. Once the layout has
  // a place for the groups, which the camera is fitted to.
  const openRadii = (closed = closedRadii()) => {
    for (const group of graph.grouped.open) {
      if (!state.radii.has(group) && closed.get(group) > 0) state.radii.set(group, closed.get(group));
    }
  };
  // Each closed group's radius as it is drawn now, in the layout's units:
  // none before the layout has a place for the groups.
  const closedRadii = () => {
    const closed = new Map();
    const ppu = view.camera()[2];
    if (!state.positioned || !(ppu > 0)) return closed;
    for (let group = 0; group < graph.grouped.groups; group++) {
      if (!state.radii.has(group)) closed.set(group, view.groupRadius(group) / ppu);
    }
    return closed;
  };
  // The layout of the groups: each new set of positions places every
  // node, the members with their groups.
  const fromGroupLayout = (data) => {
    if (data.type === "positions") {
      if (data.xy.length !== 2 * graph.grouped.groups) return;
      times.firstPositions ??= performance.now();
      times.graphDrawn ??= times.firstPositions;
      // The layout says which group is beside which; the discs are then
      // moved apart until none covers another (graph-groups.js's pack).
      // Their places are in pixels from here, about the origin.
      state.groupXY = pack(data.xy, discRadii(graph.grouped, canvas.width, canvas.height), canvas.width, canvas.height);
      state.pending = place(graph.grouped, state.groupXY, state.radii, graph.n);
      state.iterations = data.iterations;
      const first = !state.positioned;
      state.positioned = true;
      if (first && graph.grouped.open.length) {
        // Groups opened before the layout had a place for them (a link's
        // replay): their discs, now that the camera can be fitted.
        view.setPositions(state.pending);
        view.setLevelPositions(state.pending);
        openRadii();
        setScene();
      }
      header();
      redraw(false);
      if (pointerAt) hoverSoon();
    } else if (data.type === "done") {
      times.done ??= performance.now();
      state.layoutDone = true;
      header();
    } else if (data.type === "error") {
      fail(`the layout stopped: ${data.message}`);
    }
  };
  if (graph.grouped) {
    try {
      setScene();
    } catch (e) {
      worker.terminate();
      freeView(view);
      canvas.remove();
      current = null;
      throw new Error(String(e?.message ?? e));
    }
  }
  const workerFailed = (e) => {
    e.preventDefault();
    fail(`the layout stopped: ${e.message || "its worker failed"}`);
  };
  // What the worker said while the view was made, in order and a task
  // each, as it would have arrived; then the worker's messages directly.
  (async () => {
    // Once the rest of this function has run: the handlers read what it
    // declares further down (the pointer's place).
    await null;
    while (early.length) {
      const [kind, e] = early.shift();
      (kind === "message" ? fromWorker : workerFailed)(e);
      await new Promise((resolve) => setTimeout(resolve));
    }
    worker.onmessage = fromWorker;
    worker.onerror = workerFailed;
  })();
  if (placed) {
    // The first frame, of the whole graph where it was saved: it waits for
    // no worker.
    times.firstPositions ??= performance.now();
    times.graphDrawn ??= times.firstPositions;
    redraw(false);
  }

  // A lost GPU: WebGL2 says so on the canvas; WebGPU's loss shows as a frame
  // that fails to draw (above).
  const on = (target, type, fn, opts) => {
    target.addEventListener(type, fn, opts);
    state.cleanup.push(() => target.removeEventListener(type, fn, opts));
  };
  on(canvas, "webglcontextlost", (e) => {
    e.preventDefault();
    fail("the graph view lost its WebGL context (the GPU was reset or is busy elsewhere); run .graph to draw it again");
  });

  // Pointers: one drags to pan, and a press without a drag picks the node
  // under it. Two pinch: they zoom by the change in their distance, around
  // the point between them, and pan as that point moves. Each pointer's
  // place is kept in canvas pixels (`at`), by its id.
  const pointers = new Map();
  // The one-pointer gesture: {id, moved}, moved once it is a drag or was part
  // of a pinch, and so no tap.
  let drag = null;
  // The last tap of a finger or pen, {t, x, y}: a second one beside it fits.
  let lastTap = null;
  const at = (e) => {
    const box = canvas.getBoundingClientRect();
    return { x: (e.clientX - box.left) * dpr, y: (e.clientY - box.top) * dpr };
  };

  // Hover, for a mouse or a pen (a finger has no "over"): the node under the
  // pointer carries a ring and a tooltip. The pointer's place is kept as it
  // moves, and looked up once a frame at most, however many moves came.
  let pointerAt = null;
  let hoverFrame = 0;
  const showTip = () => {
    const node = state.hovered;
    if (node === null) {
      tip.hidden = true;
      return;
    }
    const d = describe(node);
    const row = (name, value, cls) => {
      const line = document.createElement("div");
      if (cls) line.className = cls;
      const key = document.createElement("span");
      key.className = "key";
      key.textContent = name;
      line.append(key, " ", String(value));
      return line;
    };
    // (A group's degree is among the groups: its edges say more.)
    const { value: own, others } = graph.grouped ? { value: null, others: d.values } : degreeOf(d.values, d.degree);
    tip.replaceChildren(
      d.group ? row("group", d.id.slice(d.id.indexOf(":") + 1), "id") : row("node", d.id, "id"),
      ...(d.label ? [row("label", d.label)] : []),
      ...others.map(([name, value]) => row(name, value)),
      ...(graph.grouped ? [] : [row("degree", own === null ? number(d.degree) : `${own} (${number(d.degree)} drawn)`)]),
      // The +N a badge would say: its edges in the graph that lead to something not shown.
      ...(d.notShown > 0 ? [row("not shown", `+${number(d.notShown)}`, "more")] : []),
    );
    tip.hidden = false;
    // Beside the node, on the side with room.
    const [x, y] = Array.from(view.nodePixel(node), (v) => v / dpr);
    const [w, h] = [canvas.clientWidth, canvas.clientHeight];
    const gap = 12;
    const left = x + gap + tip.offsetWidth <= w ? x + gap : x - gap - tip.offsetWidth;
    const top = y + gap + tip.offsetHeight <= h ? y + gap : y - gap - tip.offsetHeight;
    tip.style.left = `${Math.max(0, Math.min(left, w - tip.offsetWidth))}px`;
    tip.style.top = `${Math.max(0, Math.min(top, h - tip.offsetHeight))}px`;
  };
  const hover = () => {
    hoverFrame = 0;
    if (current !== state || !state.positioned) return;
    // Not while a snapshot reads the view (inked): the view is borrowed.
    if (state.paused) return void hoverSoon();
    let node = null;
    // Not while a button or a finger is down: that is a drag.
    if (pointerAt && pointers.size === 0) {
      const start = performance.now();
      // A grouped drawing: the disc there, a group's or a member's.
      node = (graph.grouped ? view.pickGroup(pointerAt.x, pointerAt.y) : view.hover(pointerAt.x, pointerAt.y)) ?? null;
      timings.picked(performance.now() - start);
      state.hoverPicks++;
    } else {
      view.setHovered(undefined);
    }
    if (node !== state.hovered) {
      state.hovered = node;
      canvas.classList.toggle("over-node", node !== null);
      redraw(false);
    }
    // Again even for the same node: it may have moved (a zoom, the layout).
    showTip();
  };
  const hoverSoon = () => {
    hoverFrame ||= requestAnimationFrame(hover);
  };
  state.cleanup.push(() => hoverFrame && cancelAnimationFrame(hoverFrame));
  const hoverAt = (e) => {
    pointerAt = e && e.pointerType !== "touch" ? at(e) : null;
    hoverSoon();
  };
  on(canvas, "pointerleave", () => hoverAt(null));

  // The selection is the view's: it is told what was clicked, and says what
  // is selected now.
  // The inspector follows, at once: its panel opens on the side away from
  // what was selected, so a second click or tap still reaches the node.
  // `matched`: how many nodes the search that selected them matched.
  const selectionChanged = (matched = 0) => {
    state.matched = matched;
    state.selection = Array.from(view.selection());
    const edge = view.selectedEdge();
    state.edge = edge ? { edge: edge[0], src: edge[1], dst: edge[2] } : null;
    header();
    redraw();
    state.inspector.selectionChanged();
    listNodes();
    // Paired mode: the host sends the user's selection to the session.
    if (onSelect && current === state) {
      try {
        onSelect(state.selection.slice());
      } catch (e) {
        console.warn(`a selection listener failed: ${String(e?.message ?? e)}`);
      }
    }
  };

  // Room for the inspector (#493). Its panel is over part of the view, and
  // what is under it cannot be seen or clicked. So the part it covers is
  // kept clear (`state.room`: canvas pixels at the left, top, right and
  // bottom): a fit is of the rest of the canvas (the view's setFitInset),
  // and when the panel opens, moves or closes the camera moves what was in
  // sight into what is now clear, over FIT_MS (at once under
  // prefers-reduced-motion). It waits ROOM_WAIT_MS first, and for the
  // pointer to be up: nothing moves under a double-click.
  state.room = [0, 0, 0, 0];
  const clearOf = ([left, top, right, bottom]) => {
    const [w, h] = [canvas.width - left - right, canvas.height - top - bottom];
    return { x: left + w / 2, y: top + h / 2, w, h, share: Math.min(w / canvas.width, h / canvas.height) };
  };
  /** The part of the canvas no panel is over: its middle and its size, in canvas pixels. */
  const clear = () => clearOf(state.room);
  const setRoom = (room) => {
    const was = state.room;
    if (room.every((v, i) => v === was[i])) return;
    state.room = room;
    // A camera that follows the layout is fitted to what is clear; one the
    // user has moved shows what it showed, as much smaller as the clear
    // part is, in its middle.
    const following = view.following();
    view.setFitInset(...room);
    if (!following) {
      const [a, b] = [clearOf(was), clearOf(room)];
      view.zoom(b.share / a.share, a.x, a.y);
      view.pan(b.x - a.x, b.y - a.y);
    }
    redraw(false);
    if (pointerAt) hoverSoon();
  };
  let roomTimer = 0;
  let roomFrame = 0;
  const roomStop = () => {
    clearTimeout(roomTimer);
    roomTimer = 0;
    if (roomFrame) cancelAnimationFrame(roomFrame);
    roomFrame = 0;
  };
  state.cleanup.push(roomStop);
  /** Room for the panel as it is now, with no wait and no motion. */
  const roomNow = () => {
    roomStop();
    setRoom(state.inspector.inset());
  };
  const roomMove = () => {
    roomTimer = 0;
    // A pointer is down: when it is up again (release). The view is being
    // read back (state.paused): when it has been.
    if (current !== state || pointers.size) return;
    if (state.paused) return void (roomTimer = setTimeout(roomMove, 50));
    const [from, to] = [state.room, state.inspector.inset()];
    if (to.every((v, i) => v === from[i])) return;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return setRoom(to);
    const start = performance.now();
    const tick = (now) => {
      roomFrame = 0;
      if (current !== state) return;
      if (state.paused) return void (roomFrame = requestAnimationFrame(tick));
      const t = Math.min(1, Math.max(0, (now - start) / FIT_MS));
      const p = 1 - (1 - t) ** 3;
      setRoom(t < 1 ? to.map((v, i) => from[i] + (v - from[i]) * p) : to);
      if (t < 1) roomFrame = requestAnimationFrame(tick);
    };
    roomFrame = requestAnimationFrame(tick);
  };
  /** Room for the panel as it is now, once the pointer has rested. */
  const roomSoon = () => {
    roomStop();
    roomTimer = setTimeout(roomMove, ROOM_WAIT_MS);
  };
  state.roomWaits = () => roomTimer !== 0 || roomFrame !== 0;
  state.roomMove = () => {
    roomStop();
    roomMove();
  };
  state.inspector = explore
    ? mountInspector(state, stage, { run, inspect, selectionChanged, redraw, moved: roomSoon, dock: inspector })
    : { selectionChanged() {}, inset: () => hostInset(stage, canvas.width / Math.max(1, canvas.clientWidth)), focus: () => false, pinsChanged() {}, state: () => null, remove() {} };
  // What the host keeps of the canvas, from the first fit on.
  state.room = state.inspector.inset();
  if (state.room.some(Boolean)) view.setFitInset(...state.room);
  state.clearSelection = () => {
    if (!view.clearSelection()) return false;
    selectionChanged();
    return true;
  };

  on(canvas, "pointerdown", (e) => {
    if (e.button !== 0) return;
    pointers.set(e.pointerId, at(e));
    // No hover while dragging.
    hoverSoon();
    // The camera stops where it is, until the pointer is up.
    if (state.roomWaits()) roomStop();
    // A second finger: what the first began is no tap. A third is ignored.
    if (pointers.size === 1) {
      const from = pointers.get(e.pointerId);
      drag = { id: e.pointerId, moved: false, from, slop: (e.pointerType === "mouse" ? 1.5 : TAP_SLOP_PX) * dpr, node: grabbed(e, from) };
      if (drag.node) drag.slop = Math.max(drag.slop, DRAG_SLOP_PX * dpr);
    } else if (drag) {
      putBack(drag);
      drag.moved = true;
    }
    try {
      canvas.setPointerCapture(e.pointerId);
    } catch {
      // The pointer is gone already: its moves come while it is over the canvas.
    }
  });
  on(canvas, "pointermove", (e) => {
    const was = pointers.get(e.pointerId);
    if (!was) {
      if (pointers.size === 0) hoverAt(e);
      return;
    }
    const now = at(e);
    const [first, second] = pointers.keys();
    if (second !== undefined) {
      // The first two pointers pinch; any other only rests on the glass.
      if (e.pointerId === first || e.pointerId === second) {
        const other = pointers.get(e.pointerId === first ? second : first);
        const { dx, dy, factor, x, y } = pinch(was, other, now, other);
        view.pan(dx, dy);
        view.zoom(factor, x, y);
        redraw();
      }
    } else {
      const [dx, dy] = [now.x - was.x, now.y - was.y];
      // A press that slips a little is still a click or a tap.
      if (drag && !drag.moved && Math.hypot(now.x - drag.from.x, now.y - drag.from.y) > drag.slop) {
        drag.moved = true;
        if (drag.node) pickUp(drag.node);
      }
      if (drag?.node) {
        if (drag.moved) moveTo(drag.node, now);
      } else if (!drag?.over) {
        view.pan(dx, dy);
        redraw();
      }
    }
    pointers.set(e.pointerId, now);
  });
  const release = (e, cancelled) => {
    if (!pointers.delete(e.pointerId)) return;
    const tap = !cancelled && drag && drag.id === e.pointerId && !drag.moved;
    if (drag?.node && drag.moved && drag.id === e.pointerId) {
      if (cancelled) putBack(drag);
      else dropNode(drag.node);
    }
    // A finger lifted from a pinch leaves the other panning, and no tap.
    if (pointers.size === 0) {
      drag = null;
      // The pointer is over what the drag left under it.
      hoverAt(cancelled ? null : e);
      roomSoon();
    }
    if (!tap) return;
    const { x, y } = at(e);
    if (e.pointerType !== "mouse") {
      // A mouse's double-click is the browser's (dblclick, below); a
      // finger's or a pen's second tap beside the first is found here.
      const near = lastTap && e.timeStamp - lastTap.t < DOUBLE_TAP_MS && Math.hypot(x - lastTap.x, y - lastTap.y) < DOUBLE_TAP_PX * dpr;
      lastTap = near ? null : { t: e.timeStamp, x, y };
      if (near) {
        expandOrFit(x, y, false, e.timeStamp);
        return;
      }
    }
    timings.action("click", e.timeStamp);
    if (!pick(x, y, e.shiftKey)) shownSoon();
  };
  on(canvas, "pointerup", (e) => release(e, false));
  on(canvas, "pointercancel", (e) => release(e, true));
  on(
    canvas,
    "wheel",
    (e) => {
      e.preventDefault();
      view.zoom(Math.exp(-e.deltaY * 0.0015), e.offsetX * dpr, e.offsetY * dpr);
      redraw();
      // What is under the pointer changed, though it did not move.
      if (pointerAt) hoverSoon();
    },
    { passive: false },
  );
  on(canvas, "dblclick", (e) => {
    const { x, y } = at(e);
    expandOrFit(x, y, e.shiftKey, e.timeStamp);
  });
  on(canvas, "contextmenu", (e) => {
    if (!explore) return;
    e.preventDefault();
    // The menu key's own event, after the key opened the menu (actionKey).
    if (state.menu) return;
    // A long press is no tap, and no pan.
    if (drag) {
      putBack(drag);
      drag.moved = true;
    }
    menuAt(at(e), e.clientX, e.clientY);
  });
  on(canvas, "keydown", (e) => {
    if (actionKey(e)) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const step = 40 * dpr;
    const pan = { ArrowLeft: [step, 0], ArrowRight: [-step, 0], ArrowUp: [0, step], ArrowDown: [0, -step] }[e.key];
    // The middle of what no panel is over.
    const middle = [clear().x, clear().y];
    if (pan) view.pan(...pan);
    else if (e.key === "+" || e.key === "=") view.zoom(1.25, ...middle);
    else if (e.key === "-" || e.key === "_") view.zoom(0.8, ...middle);
    else if (e.key === "0") view.fit();
    else if (e.key === "a") {
      // Full detail, or aggregated again (#498): `.graph detail on|off`.
      // (Not of a grouped drawing: its groups open one at a time.)
      if (graph.grouped) return;
      e.preventDefault();
      detail(state.cuts.wanted);
      return;
    } else return;
    e.preventDefault();
    timings.action(`key ${e.key}`, e.timeStamp);
    redraw();
  });

  // A click at (x, y): the node there is selected (added to the selection,
  // or taken out of it, with Shift), and a click on empty space clears the
  // selection. Returns whether the selection changed, and so the frame.
  function pick(x, y, extend) {
    const start = performance.now();
    // A cut is drawn (#498): the group there, for its nodes. A grouped
    // drawing's discs are its nodes, one each (#499).
    if (state.cuts.shown || graph.grouped) {
      const group = view.pickGroup(x, y);
      timings.picked(performance.now() - start);
      const changed = view.selectGroup(group, extend);
      if (changed) selectionChanged();
      return changed;
    }
    const node = view.pick(x, y);
    // A click elsewhere: what the last step added is new no longer.
    if (!state.fresh.has(node)) markFresh([]);
    // With no node there, the edge within 4 px (a plain click only: Shift
    // builds a selection of nodes).
    const edge = node === undefined && !extend ? view.pickEdge(x, y, EDGE_REACH_PX * dpr) : undefined;
    timings.picked(performance.now() - start);
    const changed = edge === undefined ? view.select(node, extend) : view.selectEdge(edge);
    if (changed) selectionChanged();
    return changed;
  }

  // Fit the selection (`f`, and a search's matches): the camera moves over
  // FIT_MS so that the selected nodes fill FIT_MARGIN of the canvas (of the
  // part the inspector's panel is not over), or at once under
  // prefers-reduced-motion. One node (or nodes on one point) is centred
  // there at the zoom the view has. Returns whether there was a selection
  // to fit.
  let fitFrame = 0;
  // What ends flyTo's move (below), while one is under way.
  let landing = null;
  const cancelFit = () => {
    if (fitFrame) cancelAnimationFrame(fitFrame);
    fitFrame = 0;
    landing = null;
    state.fitting = false;
  };
  state.cleanup.push(cancelFit);
  const fitSelection = (timeStamp = performance.now()) => {
    cancelFit();
    const nodes = state.selection;
    if (!nodes.length || !state.positioned) return false;
    // Into what the panel leaves clear, as the panel is now.
    roomNow();
    takePending(state);
    // The selection's box, in canvas pixels, and the nodes at its sides: a
    // pan or a zoom keeps them at its sides, so they say where the box is
    // as the camera moves (and as the layout moves the nodes).
    let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
    const sides = [nodes[0], nodes[0], nodes[0], nodes[0]];
    for (const i of nodes) {
      const [x, y] = view.nodePixel(i);
      if (x < x0) [x0, sides[0]] = [x, i];
      if (x > x1) [x1, sides[1]] = [x, i];
      if (y < y0) [y0, sides[2]] = [y, i];
      if (y > y1) [y1, sides[3]] = [y, i];
    }
    const centre = () => {
      const [l, r, t, b] = sides.map((i) => view.nodePixel(i));
      return [(l[0] + r[0]) / 2, (t[1] + b[1]) / 2];
    };
    const { x: mx, y: my, w, h } = clear();
    const [bw, bh] = [x1 - x0, y1 - y0];
    const factor = bw < 1 && bh < 1 ? 1 : Math.min(MAX_FIT_ZOOM, FIT_MARGIN * Math.min(w / Math.max(bw, 1), h / Math.max(bh, 1)));
    const from = centre();
    let zoomed = 1;
    // `p` of the way, 0 to 1: zoomed by factor^p about the middle (of what
    // is clear), the box's centre that far towards it.
    const moveTo = (p) => {
      const z = factor ** p;
      view.zoom(z / zoomed, mx, my);
      zoomed = z;
      const [cx, cy] = centre();
      view.pan(from[0] + (mx - from[0]) * p - cx, from[1] + (my - from[1]) * p - cy);
      redraw(false);
      if (pointerAt) hoverSoon();
    };
    timings.action("fit selection", timeStamp);
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
      moveTo(1);
      return true;
    }
    const start = performance.now();
    state.fitting = true;
    const tick = (now) => {
      fitFrame = 0;
      if (current !== state) return;
      const t = Math.min(1, Math.max(0, (now - start) / FIT_MS));
      // Ease out: quick away, slow to rest.
      moveTo(1 - (1 - t) ** 3);
      if (t < 1) fitFrame = requestAnimationFrame(tick);
      else state.fitting = false;
    };
    fitFrame = requestAnimationFrame(tick);
    return true;
  };
  // Where the camera is, and moving it there over BRING_MS: about the point
  // that both cameras show in one place, so that a zoom is one movement and
  // not a swerve. `then` is run once it is there.
  const flyTo = (to, then = () => {}) => {
    cancelFit();
    const [x0, y0, k0] = view.camera();
    const [x1, y1, k1] = to;
    const land = () => {
      landing = null;
      view.setCamera(x1, y1, k1);
      then();
      redraw(false);
      if (pointerAt) hoverSoon();
    };
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return land();
    const start = performance.now();
    state.fitting = true;
    landing = land;
    const tick = (now) => {
      fitFrame = 0;
      if (current !== state) return;
      if (state.paused) return void (fitFrame = requestAnimationFrame(tick));
      const t = Math.min(1, Math.max(0, (now - start) / BRING_MS));
      if (t === 1) {
        state.fitting = false;
        return land();
      }
      const p = 1 - (1 - t) ** 3;
      const k = k0 * (k1 / k0) ** p;
      // The share of the way the centre has gone at this zoom.
      const q = Math.abs(k1 / k0 - 1) < 1e-3 ? p : (1 / k - 1 / k0) / (1 / k1 - 1 / k0);
      view.setCamera(x0 + (x1 - x0) * q, y0 + (y1 - y0) * q, k);
      redraw(false);
      fitFrame = requestAnimationFrame(tick);
    };
    fitFrame = requestAnimationFrame(tick);
  };
  /** A move under way ends now, where it was going: for who reads the camera. */
  const landNow = () => {
    if (!state.fitting || !landing) return;
    const land = landing;
    cancelFit();
    land();
  };

  // What covers the canvas at its top and bottom, in CSS pixels, as the host
  // last said (preview): a banner, a legend.
  let covered = { top: 0, bottom: 0 };
  /**
   * The camera for which `box` ([left, top, right, bottom] in canvas pixels,
   * as the camera is now) is in view, clear of what covers the canvas:
   * [x, y, pixels per unit], or null where it is in view already. The least
   * move there is, and a zoom out if it does not fit; with `closer`, a zoom
   * in too, where the box would be a small thing in a large map.
   */
  const cameraOn = (box, { closer = false } = {}) => {
    roomNow();
    const [l, t, r, b] = state.room;
    const pad = BRING_PAD * dpr;
    const area = [l + pad, t + covered.top * dpr + pad, canvas.width - r - pad, canvas.height - b - covered.bottom * dpr - pad];
    const [w, h] = [area[2] - area[0], area[3] - area[1]];
    if (w < 40 * dpr || h < 40 * dpr || !box.every(Number.isFinite)) return null;
    const share = Math.max((box[2] - box[0]) / w, (box[3] - box[1]) / h);
    let factor = 1;
    if (share > 1) factor = 1 / share;
    else if (closer && share > 0 && share < BRING_LEAST) factor = Math.min(MAX_FIT_ZOOM, BRING_SHARE / share);
    const inside = box[0] >= area[0] && box[1] >= area[1] && box[2] <= area[2] && box[3] <= area[3];
    if (factor === 1 && inside) return null;
    // Where the box's middle goes: the middle of the area where the zoom
    // changes, else as little aside as brings the box in.
    const [mx, my] = [(box[0] + box[2]) / 2, (box[1] + box[3]) / 2];
    const into = (lo, hi, from, to) => (lo < from ? from - lo : hi > to ? to - hi : 0);
    const [tx, ty] = factor === 1 ? [mx + into(box[0], box[2], area[0], area[2]), my + into(box[1], box[3], area[1], area[3])] : [(area[0] + area[2]) / 2, (area[1] + area[3]) / 2];
    const [x, y, k] = view.camera();
    // The box's middle in the layout, and the centre that puts it there.
    const [ux, uy] = [x + (mx - canvas.width / 2) / k, y - (my - canvas.height / 2) / k];
    const to = k * factor;
    return [ux - (tx - canvas.width / 2) / to, uy + (ty - canvas.height / 2) / to, to];
  };

  // Mark `nodes` as what the last step added, `theirs` whether another
  // client's step did; none ends it.
  const markFresh = (nodes, theirs = false) => {
    if (!nodes.length && !state.fresh.size) return;
    state.fresh = new Set(nodes);
    state.freshTheirs = theirs;
    view.setFresh(Uint32Array.from(nodes), theirs);
    redraw(false);
  };
  // The camera makes sure of the new nodes once they have their places:
  // {closer}, or null when it has.
  let bringing = null;
  const bringFresh = () => {
    const how = bringing;
    bringing = null;
    if (!how || !state.fresh.size || !state.positioned || pointers.size) return;
    takePending(state);
    const box = [Infinity, Infinity, -Infinity, -Infinity];
    for (const i of state.fresh) {
      const [x, y] = view.nodePixel(i);
      box[0] = Math.min(box[0], x);
      box[1] = Math.min(box[1], y);
      box[2] = Math.max(box[2], x);
      box[3] = Math.max(box[3], y);
    }
    const to = cameraOn(box, how);
    if (to) flyTo(to);
  };

  // A hand on the view takes the camera back.
  on(canvas, "pointerdown", cancelFit);
  on(canvas, "wheel", cancelFit, { passive: true });
  on(canvas, "keydown", (e) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key !== "f" && e.key !== "F") {
      cancelFit();
      return;
    }
    e.preventDefault();
    fitSelection(e.timeStamp);
  });
  state.fitSelection = fitSelection;
  state.fitAll = () => {
    cancelFit();
    view.fit();
    redraw();
  };
  // A search's answer (.find): select `nodes`, the first of `matched`
  // matches, and fit them.
  state.selectFound = (nodes, matched) => {
    // The engine's graph can be ahead of the view's (a change not drawn
    // yet): a node the view has not got is left out.
    const count = view.nodeCount;
    view.setSelection(nodes.every((i) => i < count) ? nodes : nodes.filter((i) => i < count));
    selectionChanged(matched);
    fitSelection();
  };
  // Moving a node (URSA-28): a mouse or a pen that drags a node moves the
  // node, where every node is drawn as itself; anywhere else it pans, as a
  // finger does everywhere.
  function grabbed(e, { x, y }) {
    if (e.pointerType === "touch" || !onCommand || graph.grouped || !state.positioned || state.paused || state.groups !== null || state.cuts.shown) return null;
    const node = view.pick(x, y);
    if (node === undefined) return null;
    const [nx, ny] = view.nodePixel(node);
    return { node, dx: nx - x, dy: ny - y, from: null };
  }
  /** Canvas pixel (`px`, `py`) as a place in the layout. */
  const placeAt = (px, py) => {
    const [x, y, k] = view.camera();
    return [x + (px - canvas.width / 2) / k, y - (py - canvas.height / 2) / k];
  };
  // A camera that follows the layout would move under what is moved.
  const stopFollowing = () => {
    if (!view.following()) return;
    const [x, y, k] = view.camera();
    view.setCamera(x, y, k);
  };
  const pickUp = (grab) => {
    takePending(state);
    grab.from = placeNow(grab.node);
    stopFollowing();
    canvas.classList.add("moving-node");
  };
  const moveTo = (grab, { x, y }) => {
    state.held.set(grab.node, placeAt(x + grab.dx, y + grab.dy));
    state.heldMoved = true;
    redraw();
  };
  /** Where nodes are drawn, in the layout: one, [x, y]. */
  const placeNow = (node, xy = view.positions()) => [xy[node], xy[node + xy.length / 2]];
  /** `v`, a place in the layout, as a command says it: to a twentieth of a pixel. */
  const placeWord = (v) => {
    const digits = Math.max(0, Math.min(8, Math.ceil(Math.log10(view.camera()[2])) + 1));
    return String(Number(v.toFixed(digits)) || 0);
  };
  const pinWords = (node, [x, y]) => `${wordOf(node)} AT ${placeWord(x)} ${placeWord(y)}`;
  /** What a command names node `i` by. */
  const wordOf = (i) => (graph.grouped?.isGroup(i) ? idOf(graph.grouped, state.ids, i) : commandId(String(state.ids.get(i))));
  // Dropped: pinned there, by the command that says so. The node stays where
  // it was dropped meanwhile, and goes back if the command changed nothing.
  const dropNode = (grab) => {
    canvas.classList.remove("moving-node");
    const { node, from } = grab;
    const command = `.pin ${pinWords(node, state.held.get(node))}`;
    // Where the command says, to the bit: it does not move once it is pinned.
    const to = command.split(" ").slice(-2).map((v) => Math.fround(Number(v)));
    state.held.set(node, to);
    state.heldMoved = true;
    redraw();
    const drop = { command, node, from, to };
    state.drops.push(drop);
    act(command).then(() => {
      const at = state.drops.indexOf(drop);
      if (current !== state || at < 0) return;
      state.drops.splice(at, 1);
      if (state.held.get(node) === to) backTo(node, from);
    });
  };
  /** Node `node` where it was, no longer held. */
  const backTo = (node, from) => {
    state.held.delete(node);
    if (node >= view.nodeCount) return;
    takePending(state);
    const xy = view.positions();
    [xy[node], xy[node + xy.length / 2]] = from;
    holdPins(state, xy);
    view.setPositions(xy);
    redraw(false);
  };
  /** The drag is no drag of a node: it goes back. */
  function putBack(d) {
    canvas.classList.remove("moving-node");
    if (d.node?.from && d.moved) backTo(d.node.node, d.node.from);
    d.node = null;
    // The rest of the movement is nothing: no pan begins here.
    d.over = true;
  }
  // The session's pins, as the result has them now. A node pinned where it is
  // (with no place of its own) is held where it is once the layout is done.
  // Returns whether they are not what they were.
  const readPins = () => {
    const was = state.pins;
    const pins = new Map();
    if (graph.pins && !graph.grouped) {
      const { x, y } = graph.pins;
      for (let i = 0; i < x.length; i++) {
        if (Number.isNaN(x[i])) continue;
        pins.set(i, Number.isFinite(x[i]) && Number.isFinite(y[i]) ? [x[i], y[i]] : (was.get(i) ?? null));
      }
    }
    state.pins = pins;
    state.pinned = new Set(pins.keys());
    view.setPinned(Uint32Array.from(pins.keys()));
    if (state.positioned && state.layoutDone) placePins();
    state.inspector?.pinsChanged();
    const same = pins.size === was.size && [...pins].every(([i, at]) => was.has(i) && String(was.get(i)) === String(at));
    return !same;
  };
  /** Each pin that has no place yet has the one its node is drawn at. */
  const placePins = () => {
    if (![...state.pins.values()].includes(null)) return;
    takePending(state);
    const xy = view.positions();
    for (const [i, at] of state.pins) if (!at) state.pins.set(i, placeNow(i, xy));
  };

  // The actions, by the menu and by the keys. Each that changes what is drawn
  // is a command, run through the host's sink as `.expand` is; the pane says
  // what it did (graph-pane.js).
  const act = (command) => Promise.resolve(onCommand?.(command)).catch(() => false);
  /** The nodes an action is for; with none, it is said that there is none. */
  const chosen = () => {
    if (!state.selection.length) state.say("Nothing is selected: click a node, or press Alt and an arrow");
    return state.selection;
  };
  const words = (nodes) => nodes.map(wordOf).join(" ");
  const hide = (nodes, others = false) => nodes.length && act(`.hide ${others ? "others " : ""}${words(nodes)}`);
  // Pinned where they are drawn, or, if every one is pinned, let go.
  state.togglePins = (nodes) => {
    if (graph.grouped) return void state.say("A grouped drawing's groups cannot be pinned");
    if (!nodes.length) return;
    const free = nodes.filter((i) => !state.pinned.has(i));
    if (!free.length) return void act(`.unpin ${words(nodes)}`);
    if (free.length > MAX_PLACED || !state.positioned) return void act(`.pin ${words(free)}`);
    takePending(state);
    const xy = view.positions();
    act(`.pin ${free.map((i) => pinWords(i, placeNow(i, xy))).join(" ")}`);
  };
  /** The keys of `nodes`, on the clipboard. */
  const copyIds = async (nodes) => {
    const text = nodes.map((i) => String(state.ids.get(i))).join(", ");
    try {
      await navigator.clipboard.writeText(text);
      state.say(`Copied ${text}`);
    } catch {
      state.say(`The browser did not allow copying: ${text}`, { error: true });
    }
  };
  const inspectNow = () => {
    // A host that keeps its inspector closed opens it first (the log layout).
    canvas.dispatchEvent(new CustomEvent("graphinspect", { bubbles: true }));
    if (state.inspector.focus() || (!state.selection.length && !state.edge)) return;
    // Closed with its own button: open again.
    state.inspector.selectionChanged();
    state.inspector.focus();
  };
  /** Node `i` as a path's end: {key, type, graph}. */
  const endOf = (i) => ({ key: String(state.ids.get(i)), type: graph.keyTypeOf(i), graph: graph.name });
  const run1 = (id, when = performance.now()) => {
    const nodes = state.selection;
    if (id === "undo" || id === "redo") act(`.${id}`);
    else if (id === "showAll") act(".show all");
    else if (id === "expand" || id === "expandAll") for (const node of chosen().slice()) expand(node, id === "expandAll", when);
    else if (id === "hide" || id === "hideOthers") hide(chosen(), id === "hideOthers");
    else if (id === "pin") state.togglePins(chosen());
    else if (id === "copy") copyIds(nodes);
    else if (id === "inspect") inspectNow();
    else if (id === "find") onFind?.();
    else if (id === "keys") showKeys();
    else if (id === "fit") {
      view.fit();
      redraw();
    } else if (id === "pathFrom") {
      state.path.from = endOf(nodes[0]);
      state.say(`A path from ${state.path.from.key}: now choose "Path to here" on another node`);
    } else if (id === "pathTo" || id === "pathBetween") {
      const from = id === "pathTo" ? state.path.from : endOf(nodes[0]);
      const to = endOf(nodes.at(-1));
      state.path.from = null;
      act(pathCommand(from, to));
    }
  };
  /** Where the focus goes back to: the list of nodes if it has it now, else the canvas. */
  const focusBack = () => {
    const from = document.activeElement === state.list?.element ? state.list.element : canvas;
    return () => current === state && (from.isConnected && !from.hidden ? from : canvas).focus({ preventScroll: true });
  };
  const showKeys = () => {
    state.keys?.close();
    const back = focusBack();
    state.keys = openKeys({
      parent: stage,
      closed: () => {
        state.keys = null;
        back();
      },
    });
  };
  /** The menu of the selection (or, with none, of the view), its corner at (`x`, `y`) of the window. */
  const showMenu = (x, y) => {
    state.menu?.close();
    const nodes = state.selection;
    const one = nodes.length === 1 ? nodes[0] : null;
    const g = graph.grouped;
    const back = focusBack();
    const hidden = graph.removed.reduce((n, flag) => n + (flag & 1), 0);
    state.menu = openMenu({
      parent: stage,
      label: one !== null ? (g?.isGroup(one) ? wordOf(one) : `node ${calledOf({ key: String(state.ids.get(one)), name: graph.nameOf(one) })}`) : nodes.length ? plural(nodes.length, "node") : "graph",
      items: menuItems({
        nodes: nodes.length,
        pinned: nodes.every((i) => state.pinned.has(i)),
        group: !g || one === null ? null : !g.isGroup(one) ? "member" : g.open.includes(one) ? "open" : "closed",
        grouped: Boolean(g),
        graph: graph.name !== null && graph.name !== undefined,
        pathFrom: state.path.from,
        key: one === null ? null : String(state.ids.get(one)),
        hidden,
      }),
      x,
      y,
      choose: (id) => run1(id),
      closed: () => {
        state.menu = null;
        back();
      },
    });
  };
  /** A right click at canvas pixel `p`: the node there is selected, unless the selection has it. */
  const menuAt = (p, x, y) => {
    if (!state.positioned) return;
    if (state.cuts.shown || graph.grouped) {
      const group = view.pickGroup(p.x, p.y);
      if (group === undefined) state.clearSelection();
      else if (!graph.grouped || !state.selection.includes(group)) pick(p.x, p.y, false);
    } else {
      const node = view.pick(p.x, p.y);
      if (node === undefined) state.clearSelection();
      else if (!state.selection.includes(node)) selectOnly([node]);
    }
    showMenu(x, y);
  };
  /** The menu key: at the last node selected, or in the middle of the view. */
  const menuByKey = () => {
    const box = canvas.getBoundingClientRect();
    const last = state.selection.at(-1);
    const [x, y] = last === undefined ? [canvas.width / 2, canvas.height / 2] : view.nodePixel(last);
    const within = (v, size) => Math.max(0, Math.min(size, v / dpr));
    showMenu(box.left + within(x, canvas.clientWidth) + 10, box.top + within(y, canvas.clientHeight) + 10);
  };
  /** Select `nodes` by the keyboard, and have the last of them in view. */
  const selectOnly = (nodes, look = false) => {
    view.setSelection(Uint32Array.from(nodes));
    selectionChanged();
    if (!look || !nodes.length || !state.positioned) return;
    const [x, y] = view.nodePixel(nodes.at(-1));
    const [l, t, r, b] = state.inspector.inset();
    if (x >= l && y >= t && x <= canvas.width - r && y <= canvas.height - b) return;
    const to = cameraOn([x, y, x, y]);
    if (to) flyTo(to);
  };
  // Alt and an arrow: the nearest node that way, more across than along
  // counting for more; from the middle of the view with none selected.
  const goThere = ([dx, dy]) => {
    takePending(state);
    const from = state.selection.at(-1);
    const [x0, y0] = from === undefined ? [clear().x, clear().y] : view.nodePixel(from);
    const xy = view.positions();
    const n = xy.length / 2;
    const [cx, cy, k] = view.camera();
    let [best, least] = [null, Infinity];
    for (let i = 0; i < n; i++) {
      if (i === from || graph.removed[i] & 1) continue;
      const x = (xy[i] - cx) * k + canvas.width / 2 - x0;
      const y = (cy - xy[i + n]) * k + canvas.height / 2 - y0;
      if (from === undefined) {
        if (Math.hypot(x, y) < least) [best, least] = [i, Math.hypot(x, y)];
        continue;
      }
      const along = x * dx + y * dy;
      const across = Math.abs(x * dy) + Math.abs(y * dx);
      if (along <= 0) continue;
      // Within 45 degrees of the way first, and else whatever is that way.
      const far = Math.hypot(along, 2 * across) + (across > along ? 1e9 : 0);
      if (far < least) [best, least] = [i, far];
    }
    if (best === null) return state.say("No node that way");
    selectOnly([best], true);
  };
  // `[` and `]`: through the neighbours of the node selected. The node they
  // are the neighbours of stays the same until another is selected.
  let walk = null;
  const goNeighbour = (by) => {
    const at = state.selection.length === 1 ? state.selection[0] : null;
    if (at === null || graph.grouped) return state.say(graph.grouped ? "Neighbours are of nodes, and this drawing is of groups" : "Select one node first: these keys go through its neighbours");
    if (!walk || walk.at !== at || walk.deltas !== state.deltas) walk = { of: at, at, i: by > 0 ? -1 : 0, deltas: state.deltas };
    const found = new Set();
    for (let e = 0; e < graph.src.length; e++) {
      if (graph.edgeRemoved[e] & 1) continue;
      const other = graph.src[e] === walk.of ? graph.dst[e] : graph.dst[e] === walk.of ? graph.src[e] : walk.of;
      if (other !== walk.of && !(graph.removed[other] & 1)) found.add(other);
    }
    const around = [...found].sort((a, b) => a - b);
    if (!around.length) return state.say(`${nameOf(walk.of)} has no neighbour shown`);
    walk.i = (walk.i + by + around.length) % around.length;
    walk.at = around[walk.i];
    selectOnly([walk.at], true);
    state.say(`${nameOf(walk.at)}, neighbour ${walk.i + 1} of ${around.length} of ${nameOf(walk.of)}`);
  };
  // A key that acts on the nodes (GRAPH_KEYS), on the canvas or in the list
  // of nodes. Whether it was one: then nothing else hears it.
  const actionKey = (e) => {
    const [control, key] = [e.ctrlKey || e.metaKey, e.key.length === 1 ? e.key.toLowerCase() : e.key];
    let run = null;
    if ((key === "[" || key === "]") && (e.getModifierState?.("AltGraph") || !(control || e.altKey))) run = () => goNeighbour(key === "]" ? 1 : -1);
    else if (control) {
      if (key === "z" && !e.altKey) run = () => run1(e.shiftKey ? "redo" : "undo");
    } else if (e.altKey) {
      const way = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[key];
      if (way) run = () => goThere(way);
    } else if (key === "Escape") {
      // A node under a drag goes back; the pane's Esc is for the rest.
      if (drag?.node?.from) run = () => {
        putBack(drag);
      };
    } else if (key === "Enter") {
      if (state.selection.length) run = () => run1(e.shiftKey ? "expandAll" : "expand", e.timeStamp);
    } else if (key === "ContextMenu" || (key === "F10" && e.shiftKey)) run = menuByKey;
    else {
      const id = { h: e.shiftKey ? "hideOthers" : "hide", Delete: "hide", Backspace: "hide", p: "pin", u: e.shiftKey ? "redo" : "undo", i: "inspect", "?": "keys" }[key];
      if (id) run = () => run1(id);
    }
    // (With no exploring, the keys that go from node to node are all there are.)
    if (!run || (!explore && !e.altKey && key !== "[" && key !== "]")) return false;
    e.preventDefault();
    e.stopImmediatePropagation();
    cancelFit();
    if (state.positioned) run();
    return true;
  };
  // The nodes as a list, up to MAX_LISTED of them.
  state.list = createList({
    parent: stage,
    prefix,
    select: (nodes) => selectOnly(nodes, true),
    keydown: (e) => {
      if (actionKey(e) || e.ctrlKey || e.metaKey || e.altKey || e.key !== "f") return;
      e.preventDefault();
      fitSelection(e.timeStamp);
    },
  });
  state.cleanup.push(() => state.list.remove());
  function listNodes() {
    let options = null;
    if (state.nodes <= MAX_LISTED) {
      options = [];
      for (let i = 0; i < graph.n; i++) {
        if (graph.removed[i] & 1) continue;
        const name = graph.grouped?.isGroup(i) ? wordOf(i) : calledOf({ key: String(state.ids.get(i)), name: graph.nameOf(i) });
        options.push({ index: i, text: `${name}: degree ${number(state.degree[i])}${state.pinned.has(i) ? ", pinned" : ""}` });
      }
    }
    // The list has gone from under the focus.
    if (!state.list.update(options, state.selection)) canvas.focus({ preventScroll: true });
  }
  // (A graph drawn again can have pins: the layout does not know of them.)
  readPins();
  state.offLayout = state.pins.size > 0;
  listNodes();

  // Expanding (#443). A double-click, a double tap or Enter asks the page
  // to run `.expand ID` through its commands sink, as the terminal runs a
  // typed line in the shell: it is echoed,
  // kept in the history and replayed by a shared link, and its answer comes
  // back here as a delta (state.apply). Commands run one at a time, so a
  // second double-click waits for the first; until its command has run, a
  // node carries a busy ring.
  const actions = [];
  function expand(node, all, when) {
    if (!onCommand) return;
    const g = graph.grouped;
    // In a grouped drawing a group opens, or closes if it is open; a
    // member has nothing to add.
    if (g && !g.isGroup(node)) return;
    const command = g ? `${g.open.includes(node) ? ".collapse" : ".expand"} ${idOf(g, state.ids, node)}` : `.expand ${commandId(String(state.ids.get(node)))}${all ? " LIMIT 5000" : ""}`;
    // For graphTimings: the action begins now, and the frame that draws its
    // delta shows it (state.apply records it then: a frame drawn meanwhile
    // shows nothing of it).
    const waiting = { command, at: when };
    actions.push(waiting);
    setBusy(node, +1);
    Promise.resolve(onCommand(command))
      .catch(() => {})
      .finally(() => {
        if (current !== state) return;
        setBusy(node, -1);
        // It changed nothing (or failed): the next frame painted shows that.
        const i = actions.indexOf(waiting);
        if (i >= 0) {
          actions.splice(i, 1);
          timings.action(command, when);
          shownSoon();
        }
      });
  }
  // A double-click or a double tap at (x, y): on a node it expands the node
  // (with `all`, up to the engine's cap), and on empty space it fits.
  function expandOrFit(x, y, all, when) {
    const start = performance.now();
    const node = !state.positioned ? undefined : graph.grouped ? view.pickGroup(x, y) : view.pick(x, y);
    timings.picked(performance.now() - start);
    if (node !== undefined) {
      expand(node, all, when);
      return;
    }
    timings.action("fit", when);
    view.fit();
    redraw();
  }

  // The busy rings: an element over each node with a command running or
  // queued, moved with the node as each frame is drawn.
  function setBusy(node, by) {
    const entry = state.busy.get(node) ?? { count: 0, ring: null };
    entry.count += by;
    if (entry.count <= 0) {
      entry.ring?.remove();
      state.busy.delete(node);
      return;
    }
    if (!entry.ring) {
      entry.ring = document.createElement("div");
      entry.ring.className = "graph-busy";
      entry.ring.setAttribute("aria-hidden", "true");
      stage.append(entry.ring);
    }
    state.busy.set(node, entry);
    placeBusy();
  }
  function placeBusy() {
    for (const [node, { ring }] of state.busy) {
      const there = state.positioned && node < view.nodeCount && !(graph.removed[node] & 1);
      ring.hidden = !there;
      if (!there) continue;
      const [x, y] = view.nodePixel(node);
      ring.style.left = `${x / dpr}px`;
      ring.style.top = `${y / dpr}px`;
    }
  }
  state.cleanup.push(() => {
    for (const { ring } of state.busy.values()) ring?.remove();
    state.busy.clear();
  });

  // The positions before each step applied, newest last, and those before
  // each step undone: what an undo and a redo put back.
  const saved = { undo: [], redo: [] };
  const trimSaved = () => {
    let held = 0;
    for (const list of [saved.undo, saved.redo]) for (const xy of list) held += xy.length;
    while (held > MAX_SAVED_POSITIONS && saved.undo.length + saved.redo.length > 1) {
      const dropped = (saved.undo.length ? saved.undo : saved.redo).shift();
      held -= dropped.length;
    }
  };

  // Apply an explore command's delta (UGR bytes): `kind` is "undo", "redo"
  // or "step" (anything else), `command` the line that made it, `at` when it
  // began and `engine` its ms in the engine, for graphTimings. Throws, with
  // nothing changed, if the delta does not fit what is drawn.
  // `theirs` says another client's step it is (a proposal the user applied).
  state.apply = (bytes, { kind = "step", command = kind, at: began = performance.now(), engine = null, theirs = false } = {}) => {
    const start = performance.now();
    if (graph.grouped) return applyGrouped(bytes, { command, began, engine, start });
    // A step while a coarse level is drawn (#497): the graph is drawn from
    // here on, and the layout, grown, has a place for every node.
    if (state.groups !== null) {
      view.clearLevel();
      state.groups = null;
    }
    state.hierarchy.forget();
    const cut = state.cuts.shown !== null;
    if (cut) view.clearLevel();
    // The layout's newest positions are the ones the step starts from.
    takePending(state);
    const before = view.positions();
    const n0 = view.nodeCount;
    const [shownBefore, edgesBefore, previewed] = [state.nodes, state.edges, preview !== null || accepted];
    const wasSelected = [state.selection, state.edge];
    // A node dropped where this step pins it was, before the step, where the
    // drag began: that is where an undo puts it.
    const drop = kind === "step" ? state.drops.find((d) => d.command === command) : undefined;
    if (drop) {
      state.drops.splice(state.drops.indexOf(drop), 1);
      if (state.held.get(drop.node) === drop.to) state.held.delete(drop.node);
      [before[drop.node], before[drop.node + n0]] = drop.from;
    }
    // An undo, or a redo, puts every node back where it was.
    const list = kind === "undo" ? saved.undo : kind === "redo" ? saved.redo : null;
    const kept = list?.pop();
    let restored = kept;
    let stats;
    try {
      try {
        stats = view.applyDelta(bytes, restored);
      } catch (e) {
        if (!restored) throw e;
        // The saved positions are not of this step: nodes stay where they are.
        restored = undefined;
        stats = view.applyDelta(bytes);
      }
    } catch (e) {
      // It does not fit what is drawn, which is as it was.
      if (kept) list.push(kept);
      if (drop) backTo(drop.node, drop.from);
      if (cut) cutAgain();
      redraw(false);
      throw e;
    }
    preview = null;
    accepted = false;
    // (The view forgets what was new, and so does this.)
    state.fresh = new Set();
    const uploaded = stats.bytesUploaded;
    stats.free();
    if (kind === "undo") saved.redo.push(before);
    else saved.undo.push(before);
    if (kind !== "undo" && kind !== "redo") saved.redo.length = 0;
    trimSaved();

    // What is drawn now, as this module reads it: from the view's result.
    graph = coloured(dressed(drawingOf(readResult(view.resultBytes()), graph.skipped), state.marks));
    state.graph = graph;
    state.ids = graph.ids;
    state.degree = degreesOf(graph);
    plain = null;
    style(state.degree);
    state.names.clear();
    const shown = view.info();
    state.nodes = shown.nodes;
    state.edges = shown.edges;
    state.deltas++;
    // The engine counts again, and the page hands it over (setNotShown).
    state.notShown = null;
    state.drawnAs = graph.drawnAs;
    renderLegend(legend, graph);
    describeCanvas(state.nodes, state.edges);

    // The pins, and the pinned nodes where they are pinned.
    const following = view.following();
    const repinned = readPins();
    const onlyPins = repinned && view.nodeCount === n0 && state.nodes === shownBefore && state.edges === edgesBefore;
    // A step that only pins moves no camera, and the layout goes on.
    if (onlyPins && state.layoutDone && following) stopFollowing();
    if (state.pins.size) {
      const xy = view.positions();
      if (holdPins(state, xy)) view.setPositions(xy);
    }
    if (repinned) state.offLayout = true;
    // Nor is a cut drawn from here on (#498): the layout's hierarchy is of
    // the graph before the step. (One that only pins leaves it as it was.)
    if (!onlyPins) {
      clearTimeout(state.cutRest);
      if (state.cuts.drop() || cut) leaveCut();
    } else if (cut) cutAgain();

    // The layout. Positions restored, or nodes taken away: it is where the
    // view is, with nothing to run. Nodes added: it grows, the new nodes
    // from beside their neighbours. Else (hidden, shown) it goes on.
    const n1 = view.nodeCount;
    const added = n1 - n0;
    if (added > 0 && added <= MAX_FRESH && kind !== "undo") {
      markFresh(Array.from({ length: added }, (_, i) => n0 + i), theirs);
      // The camera goes to another client's step only: the user's own is
      // beside what they pointed at, and the view stays under their hand.
      bringing = theirs ? { closer: true } : null;
    }
    // A few nodes stay where they start, which is where a preview had them:
    // the layout would pull them in among their neighbour's others.
    const stay = added > 0 && state.layoutDone && (previewed ? added <= MAX_FRESH : added <= STAY_NODES && STAY_SHARE * added <= shownBefore);
    if (onlyPins) {
      // Nothing to lay out: the next step that adds nodes starts from here.
    } else if (restored || n1 < n0 || stay) {
      state.offLayout = false;
      const { src, dst } = shownEdges(graph);
      const xy = view.positions();
      state.epoch++;
      state.layoutDone = true;
      state.growing = false;
      worker.postMessage({ type: "place", epoch: state.epoch, n: n1, src, dst, xy }, [src.buffer, dst.buffer, xy.buffer]);
    } else if (n1 > n0) {
      const { src, dst } = shownEdges(graph);
      state.epoch++;
      state.layoutDone = false;
      state.growing = true;
      const pinned = Uint32Array.from(state.pins.keys());
      // Where a node was moved, the layout is told where they all are.
      const xy = state.offLayout ? before : undefined;
      state.offLayout = false;
      worker.postMessage({ type: "grow", epoch: state.epoch, n: n1, src, dst, pinned, xy }, [src.buffer, dst.buffer]);
    }

    // The view dropped what is gone from the selection and the hover.
    state.selection = Array.from(view.selection());
    if (state.selection.length !== wasSelected[0].length || (wasSelected[1] && !view.selectedEdge())) selectionChanged();
    else listNodes();
    state.hovered = view.hovered ?? null;
    canvas.classList.toggle("over-node", state.hovered !== null);
    if (pointerAt) hoverSoon();
    else showTip();
    header();
    if (state.layoutDone) bringFresh();

    // Its action is shown by the frame asked for here.
    const i = actions.findIndex((a) => a.command === command);
    const record = timings.action(command, i >= 0 ? actions.splice(i, 1)[0].at : began);
    record.engine = engine;
    record.delta = performance.now() - start;
    // (Nothing is drawn before the layout's first positions: then, by those.)
    redraw(false);
    return { nodes: state.nodes, edges: state.edges, slots: n1, bytesUploaded: uploaded, restored: !!restored };
  };
  // A delta of a grouped drawing (#499): a group opened or closed, a node
  // hidden or shown, or a step undone. The groups stay where the layout
  // has them, and each member is put in its group's disc; the layout is
  // not told, for it lays out the groups alone.
  const applyGrouped = (bytes, { command, began, engine, start }) => {
    takePending(state);
    // The closed discs as they are drawn before the change: a group that
    // opens keeps its disc.
    const closed = closedRadii();
    const stats = view.applyDelta(bytes);
    const uploaded = stats.bytesUploaded;
    stats.free();
    graph = dressed(drawingOf(readResult(view.resultBytes()), graph.skipped), state.marks);
    state.graph = graph;
    state.ids = graph.ids;
    state.degree = degreesOf(graph);
    style(state.degree);
    state.names.clear();
    const shown = view.info();
    state.nodes = shown.nodes;
    state.edges = shown.edges;
    state.deltas++;
    state.notShown = null;
    state.drawnAs = graph.drawnAs;
    renderLegend(legend, graph);
    describeCanvas(state.nodes, state.edges);
    // A group that opened takes the radius its closed disc had; one with
    // no member shown any more gives its up.
    for (const group of [...state.radii.keys()]) if (!graph.grouped.open.includes(group)) state.radii.delete(group);
    openRadii(closed);
    setScene();
    state.selection = Array.from(view.selection());
    // What the inspector says of a group that opened or closed is new.
    if (state.selection.length) state.inspector.selectionChanged();
    listNodes();
    state.hovered = null;
    canvas.classList.remove("over-node");
    if (pointerAt) hoverSoon();
    else showTip();
    header();
    const i = actions.findIndex((a) => a.command === command);
    const record = timings.action(command, i >= 0 ? actions.splice(i, 1)[0].at : began);
    record.engine = engine;
    record.delta = performance.now() - start;
    redraw(false);
    return { nodes: state.nodes, edges: state.edges, slots: view.nodeCount, bytesUploaded: uploaded, restored: false };
  };
  // Paired mode: another client's selection, a proposal's preview, and a
  // drawing's state saved and restored (the exports below say what each
  // does).
  const ratio = () => canvas.width / Math.max(1, canvas.clientWidth);
  state.setOtherSelection = (nodes, { keys = false } = {}) => {
    const count = view.nodeCount;
    let slots;
    let missing = 0;
    if (keys) {
      const index = new Map();
      for (let i = 0; i < state.ids.length; i++) index.set(String(state.ids.get(i)), i);
      slots = [];
      for (const key of nodes) {
        const i = index.get(String(key));
        if (i === undefined) missing++;
        else slots.push(i);
      }
    } else {
      slots = Array.from(nodes, Number).filter((i) => Number.isInteger(i) && i >= 0 && i < count);
      missing = nodes.length - slots.length;
    }
    view.setOtherSelection(Uint32Array.from(slots));
    redraw(false);
    return { count: view.otherSelection().length, missing };
  };
  state.otherSelectionBox = () => {
    const box = view.otherSelectionBox();
    if (!box) return null;
    const r = ratio();
    const [left, top, right, bottom] = Array.from(box.slice(0, 4), (v) => v / r);
    return { left, top, right, bottom, width: right - left, height: bottom - top, x: (left + right) / 2, y: (top + bottom) / 2, count: box[4] };
  };
  // Where a label of `width` by `height` goes beside that selection, or null
  // where it is the legend's to say (besideBox).
  state.otherLabelSpot = (size, taken = {}) => {
    const box = state.otherSelectionBox();
    return box && besideBox(box, size, { w: canvas.clientWidth, h: canvas.clientHeight, ...taken });
  };
  // The preview shown: the camera before it, and the one it moved to (null:
  // it did not move); and whether the last one ended with its delta
  // accepted, which the next apply() draws.
  let preview = null;
  let accepted = false;
  state.preview = (bytes, { covers = {} } = {}) => {
    landNow();
    // The layout's newest positions first: the ghosts hang from them.
    takePending(state);
    const counts = view.setGhost(bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes));
    accepted = false;
    redraw(false);
    // Not drawn while a coarse level or an aggregated cut is (#497, #498).
    const shown = state.groups === null && !state.cuts.shown;
    covered = { top: 0, bottom: 0, ...covers };
    // One preview after another goes back to where the first began.
    preview ??= { from: Array.from(view.camera()), following: view.following(), to: null };
    const box = shown && !graph.grouped && state.positioned ? view.ghostBox() : null;
    const to = box && cameraOn(Array.from(box), { closer: true });
    if (to) {
      preview.to = to;
      flyTo(to, () => preview && (preview.to = Array.from(view.camera())));
    }
    return { ...counts, shown };
  };
  // The camera goes back to where it was, unless the user has moved it since;
  // `accept` says the delta is about to be applied, and it stays.
  state.exitPreview = ({ accept = false } = {}) => {
    const was = view.clearGhost();
    if (!was) return false;
    const { from, following, to } = preview ?? {};
    preview = null;
    accepted = accept;
    redraw(false);
    if (!to || accept) return true;
    const now = view.camera();
    const left = landing === null && to.some((v, i) => v !== now[i]);
    if (!left) flyTo(from, () => following && view.fit());
    return true;
  };
  state.snapshot = ({ result = false } = {}) => {
    landNow();
    takePending(state);
    const camera = Float32Array.from(view.camera());
    return {
      nodes: view.nodeCount,
      positions: view.positions(),
      camera,
      following: view.following(),
      selection: Uint32Array.from(view.selection()),
      other: Uint32Array.from(view.otherSelection()),
      fresh: { nodes: [...state.fresh], theirs: state.freshTheirs },
      result: result ? view.resultBytes() : null,
    };
  };
  state.restore = (saved) => {
    if (graph.grouped) throw new Error("a grouped drawing's state is its groups'; restoreState does not restore it");
    if (saved.nodes !== view.nodeCount || saved.positions.length !== 2 * view.nodeCount) {
      throw new Error(`a state of ${saved.nodes} nodes is not of this drawing (${view.nodeCount} nodes)`);
    }
    // The positions, and the layout at them with nothing to run, as an undo puts it.
    state.pending = null;
    view.setPositions(saved.positions);
    const { src, dst } = shownEdges(graph);
    const xy = view.positions();
    state.epoch++;
    state.layoutDone = true;
    state.growing = false;
    worker.postMessage({ type: "place", epoch: state.epoch, n: view.nodeCount, src, dst, xy }, [src.buffer, dst.buffer, xy.buffer]);
    state.offLayout = false;
    // Pins with no place of their own are where the state has them.
    state.pins.clear();
    readPins();
    if (saved.following) view.fit();
    else view.setCamera(saved.camera[0], saved.camera[1], saved.camera[2]);
    view.setSelection(saved.selection);
    view.setOtherSelection(saved.other);
    markFresh(saved.fresh?.nodes ?? [], saved.fresh?.theirs);
    selectionChanged();
    redraw(false);
    return true;
  };
  // The page's own sizes and colours (mark): the drawing read again with
  // them, and nothing else of it changed.
  state.mark = (marks) => {
    state.marks = marks;
    graph = coloured(dressed(drawingOf(readResult(view.resultBytes()), graph.skipped), marks));
    state.graph = graph;
    state.ids = graph.ids;
    plain = null;
    style(state.degree);
    renderLegend(legend, graph);
    describeCanvas(state.nodes, state.edges);
    showTip();
    redraw(false);
  };
  state.setNotShown = (counts) => {
    if (counts.length !== view.nodeCount) return false;
    state.notShown = counts;
    header();
    showTip();
    return true;
  };

  // The pane changes size with the window, and the terminal beside it.
  const ro = new ResizeObserver(() => {
    const [w, h] = size();
    if (w === canvas.width && h === canvas.height) return;
    canvas.width = w;
    canvas.height = h;
    view.resize(w, h);
    padFit();
    // The panel's size follows the view's.
    if (state.roomWaits()) roomSoon();
    else setRoom(state.inspector.inset());
    redraw();
  });
  ro.observe(canvas);
  state.cleanup.push(() => ro.disconnect());
  state.cleanup.push(() => legend.replaceChildren());
  state.cleanup.push(() => (legend.hidden = true));

  const grouped = graph.grouped && { by: graph.grouped.by, groups: graph.grouped.groups, total: graph.grouped.total };
  return { nodes: state.nodes, edges: state.edges, backend: state.backend, drawnAs: graph.drawnAs, saved: placed, graph: graph.name, grouped };
}

/**
 * What the host itself lays over the canvas, in canvas pixels at its left,
 * top, right and bottom: the lengths (px) its CSS gives the stage as
 * `--graph-clear-left` and the rest. The drawing is fitted to what is left,
 * as beside the inspector; where that would be too little to be worth it (a
 * drawer as wide as a phone), an axis keeps none.
 */
function hostInset(stage, ratio) {
  const style = getComputedStyle(stage);
  const [left, top, right, bottom] = ["left", "top", "right", "bottom"].map((side) => Math.max(0, parseFloat(style.getPropertyValue(`--graph-clear-${side}`)) || 0));
  const across = stage.clientWidth - left - right >= 80;
  const down = stage.clientHeight - top - bottom >= 80;
  return [across ? left : 0, down ? top : 0, across ? right : 0, down ? bottom : 0].map((v) => Math.round(v * ratio));
}

/** What the host lays over the canvas has changed (hostInset): fit the drawing to what is clear now. */
export function clearChanged() {
  current?.roomMove?.();
}

/**
 * The inspector of the drawing `state` (graph-inspector.js), its panel in
 * `stage`: it shows what is selected, each time the selection changes. This
 * says what is selected as the inspector's plain data, and does what its
 * buttons ask: `run` a command (the host's sink), `inspect` a row in the
 * engine, pin a node, select an edge's end. `moved` is called when the panel
 * has opened, changed sides or closed. Returns {selectionChanged(), inset(),
 * focus(), state(), remove()}.
 *
 * With `dock` (the host's element for it), the panel is docked there instead
 * of floating over the view: it covers none of the canvas (inset() is all
 * 0), and `dock` hears an "inspectorchange" event whenever it shows a new
 * subject or closes (detail: {kind, title}, or null once nothing is shown,
 * the drawing's end included).
 */
function mountInspector(state, stage, { run, inspect, selectionChanged, redraw, moved, dock = null }) {
  const { view, graph, canvas } = state;
  const key = (i) => String(state.ids.get(i));
  // What a command names a node by: in a grouped drawing a group is
  // "group:3" (state.graph: the drawing as it is now).
  const idFor = (i) => (state.graph.grouped ? idOf(state.graph.grouped, state.ids, i) : key(i));
  const panel = createInspector({
    run: (command) => run?.(command),
    fetchRow: (subject) => (subject.kind === "node" ? inspect({ node: subject.index, key: subject.key }) : inspect({ edge: subject.index, src: subject.src.key, dst: subject.dst.key })),
    fetchNeighbours: (subject) => inspect({ node: subject.index, key: subject.key, neighbours: true }).then((r) => r.neighbours ?? null),
    pin: (index) => state.togglePins([index]),
    path: state.path,
    select(index) {
      if (view.select(index, false)) selectionChanged();
    },
    onLeave: () => canvas.focus(),
    onShow: (shown) => tell(shown),
    onClose: () => {
      tell(null);
      moved();
    },
    docked: Boolean(dock),
  });
  /** Tell the dock what the panel shows now. */
  const tell = (detail) => dock?.dispatchEvent(new CustomEvent("inspectorchange", { detail }));
  (dock ?? stage).append(panel.element);
  const name = graph.name ?? null;
  // A column of a node's row can size or colour the nodes where the drawing
  // is the graph itself: there SIZE BY and COLOR BY read the vertex tables.
  const styled = name !== null && graph.provenance?.rule === "graph";
  const node = (i) => ({ index: i, key: key(i), name: state.graph.grouped ? null : state.graph.nameOf(i), id: idFor(i), keyType: state.graph.keyTypeOf(i) });
  // In a grouped drawing: an open or a closed group, or a member.
  const groupKind = (i) => {
    const g = state.graph.grouped;
    if (!g) return null;
    return !g.isGroup(i) ? "member" : g.open.includes(i) ? "open" : "closed";
  };
  // The panel is a column at the right of the view, or a sheet across its
  // bottom in a narrow window; `depth` is how far in from that side it and
  // the gap it keeps reach, in CSS pixels.
  const sheet = () => matchMedia(SHEET_QUERY).matches;
  const depth = () => (sheet() ? SHEET_SHARE * canvas.clientHeight : Math.min(280, canvas.clientWidth * 0.45) + PANEL_GAP);
  // It takes the other side ("left": the left, or the top) when what is
  // selected is drawn under it, so a click never hides what it selected,
  // and a second click or tap still reaches it. While it is open it stays
  // on its side if it can: the camera has made room for it there.
  const sideOf = (...nodes) => {
    const ratio = canvas.width / Math.max(1, canvas.clientWidth);
    const across = sheet();
    const extent = across ? canvas.clientHeight : canvas.clientWidth;
    const reach = depth();
    const at = nodes.map((i) => view.nodePixel(i)[across ? 1 : 0] / ratio);
    const under = { right: at.some((v) => v > extent - reach), left: at.some((v) => v < reach) };
    const keep = panel.state()?.side ?? "right";
    const other = keep === "right" ? "left" : "right";
    return under[keep] && !under[other] ? other : keep;
  };
  return {
    selectionChanged() {
      const nodes = state.selection;
      if (state.edge) {
        const { edge, src, dst } = state.edge;
        const known = edge < graph.src.length ? graph.edgeOf(edge) : { label: null, row: null, values: [] };
        panel.show({ kind: "edge", side: sideOf(src, dst), index: edge, src: node(src), dst: node(dst), ...known });
      } else if (nodes.length === 1) {
        const [i] = nodes;
        panel.show({
          kind: "node",
          side: sideOf(i),
          ...node(i),
          label: state.graph.labelOf(i),
          group: groupKind(i),
          graph: name,
          command: state.times.command ?? ".graph",
          degree: state.degree[i],
          values: i < state.graph.n ? state.graph.valuesOf(i) : [],
          pinned: state.pinned.has(i),
          styled,
        });
      } else if (nodes.length > 1) {
        const among = new Set(nodes);
        let edges = 0;
        for (let e = 0; e < graph.src.length; e++) if (among.has(graph.src[e]) && among.has(graph.dst[e])) edges++;
        panel.show({ kind: "nodes", side: sideOf(nodes.at(-1)), nodes: nodes.map(node), edges, graph: name });
      } else {
        panel.close();
      }
      moved();
    },
    /**
     * What the panel keeps of the canvas: canvas pixels at its left, top,
     * right and bottom (all 0 while it is closed, and where it would leave
     * too little of the view to be worth clearing).
     */
    inset() {
      const ratio = canvas.width / Math.max(1, canvas.clientWidth);
      const none = hostInset(stage, ratio);
      if (dock || panel.element.hidden) return none;
      const across = sheet();
      const reach = depth();
      if ((across ? canvas.clientHeight : canvas.clientWidth) - reach < 80) return none;
      none[(across ? 1 : 0) + (panel.element.classList.contains("left") ? 0 : 2)] += Math.round(reach * ratio);
      return none;
    },
    focus: () => panel.focus(),
    /** The pins changed: the node shown is pinned, or is not. */
    pinsChanged() {
      if (panel.state()?.kind === "node") panel.pinned(state.pinned.has(panel.state().index));
    },
    state: () => panel.state(),
    remove() {
      const had = !panel.element.hidden;
      panel.element.remove();
      if (had) tell(null);
    },
  };
}

/** A node's COLOR BY category, as the legend names it. */
function categoryName(graph, index, node) {
  if (index < graph.colorLabels.length) return graph.colorLabels[index];
  return graph.colorMissing && graph.colorOther === 0 ? "none" : "other";
}

/**
 * The legend: what sizes the nodes (and its range), and each colour with its
 * category's name and count, so no colour is the only way to tell.
 */
function renderLegend(legend, graph) {
  const parts = [];
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };
  if (graph.size) {
    let lo = Infinity;
    let hi = -Infinity;
    for (const v of graph.size) {
      if (v < lo) lo = v;
      if (v > hi) hi = v;
    }
    const key = el("span", "size-key");
    key.append(el("span", "dot small"), el("span", "dot large"));
    key.firstChild.setAttribute("aria-hidden", "true");
    key.children[1].setAttribute("aria-hidden", "true");
    const line = el("span", "size");
    line.append(key, " size: ", el("span", "key", graph.sizeBy), Number.isFinite(lo) ? ` ${short(lo)}–${short(hi)}` : "");
    parts.push(line);
  }
  if (graph.weight && !graph.grouped) {
    let lo = Infinity;
    let hi = -Infinity;
    for (const v of graph.weight) {
      if (v < lo) lo = v;
      if (v > hi) hi = v;
    }
    const key = el("span", "weight-key");
    key.setAttribute("aria-hidden", "true");
    key.append(el("span", "line thin"), el("span", "line thick"));
    const line = el("span", "weight");
    line.append(key, " width: ", el("span", "key", graph.weightBy), Number.isFinite(lo) ? ` ${short(lo)}–${short(hi)}` : "");
    parts.push(line);
  }
  if (graph.grouped) {
    // A grouped drawing (#499): what it is grouped by and how many groups
    // there are, and the colours of the largest.
    const g = graph.grouped;
    parts.length = 0;
    parts.push(el("span", "color-head", groupedText(g.by, g.groups)));
    const list = el("ul", "colors");
    list.setAttribute("aria-label", `Groups by ${g.by}`);
    const top = Math.min(g.groups, 8);
    for (let i = 0; i < top; i++) {
      const li = el("li");
      const sw = el("span", `swatch c${i}`);
      sw.setAttribute("aria-hidden", "true");
      li.append(sw, el("span", "label", g.names.get(i)), " ", el("span", "count", `(${number(g.members[i])})`));
      list.append(li);
    }
    if (g.groups > top) {
      const li = el("li");
      const sw = el("span", "swatch other");
      sw.setAttribute("aria-hidden", "true");
      li.append(sw, el("span", "label", `${number(g.groups - top)} more`));
      list.append(li);
    }
    parts.push(list);
  } else if (graph.color && !graph.colorFound) {
    const head = el("span", "color-head");
    head.append("colour: ", el("span", "key", graph.colorBy));
    parts.push(head);
    const list = el("ul", "colors");
    list.setAttribute("aria-label", `Colours by ${graph.colorBy}`);
    const item = (cls, label, count) => {
      const li = el("li");
      const sw = el("span", `swatch ${cls}`);
      sw.setAttribute("aria-hidden", "true");
      li.append(sw, el("span", "label", label), " ", el("span", "count", `(${number(count)})`));
      list.append(li);
    };
    graph.colorLabels.forEach((label, i) => item(`c${i}`, label, graph.colorCounts[i]));
    if (graph.colorOther) item("other", "other", graph.colorOther);
    if (graph.colorMissing) item("other", "no value", graph.colorMissing);
    parts.push(list);
  }
  legend.replaceChildren(...parts);
  legend.hidden = parts.length === 0;
}

/** Draw in the page's colours again: the theme changed. */
export function retheme() {
  const state = current;
  if (!state) return;
  state.view.setTheme(theme());
  state.redraw();
}

/**
 * Select nothing. Returns whether anything was selected: Esc clears a
 * selection before it closes the pane (graph-pane.js).
 */
export function clearSelection() {
  return current?.clearSelection?.() ?? false;
}

/**
 * Select what a search found (.find, the pane's `/`): `nodes`, the view's
 * indexes of the first of `matched` matches, and fit them in view. Returns
 * whether there is a view to select in.
 */
export function selectFound(nodes, matched = nodes.length) {
  if (!current?.selectFound) return false;
  current.selectFound(nodes, matched);
  return true;
}

/** The nodes shown whose key, or else whose name, is `typed` (graph-search.js's exactMatches). */
export function exactly(typed) {
  if (!current) return [];
  const { graph, ids } = current;
  if (graph.grouped) return [];
  return exactMatches(typed, current.view.nodeCount, { key: (i) => String(ids.get(i)), name: graph.nameOf, shown: (i) => !(graph.removed[i] & 1) });
}

/**
 * Size and colour the nodes by the page's own values (graph-data.js's
 * dressed: {size, color}), or by the result's again with null. They stay
 * through each step of this drawing, and go with it: a drawing put back has
 * to be marked again.
 */
export function mark(marks) {
  current?.mark?.(marks);
}

/** What mark() acts on: {graph (the property graph's name, or null), labelBy (what its nodes are named by, or null), grouped, marks, categories (the coloured ones, or null)}; null with nothing drawn. */
export function marked() {
  if (!current?.mark) return null;
  const { graph, marks } = current;
  return { graph: graph.name ?? null, labelBy: graph.labelBy ?? null, grouped: Boolean(graph.grouped), marks, categories: graph.categories ?? null };
}

/** The nodes shown whose keys are among `keys`: key → {slot, name (or null)}. */
export function nodesOf(keys) {
  const out = new Map();
  if (!current || current.graph.grouped) return out;
  const { graph, ids } = current;
  const wanted = new Set(keys);
  for (let i = 0; i < graph.n; i++) {
    if (graph.removed[i] & 1) continue;
    const key = String(ids.get(i));
    if (wanted.has(key)) out.set(key, { slot: i, name: graph.nameOf(i) });
  }
  return out;
}

/** What node `i` is called: "Denver International Airport (DEN)". */
export function called(i) {
  return calledOf({ key: String(current.ids.get(i)), name: current.graph.nameOf(i) });
}

// Whether a large graph is drawn in full detail (`a`, `.graph detail on`) or
// aggregated (`off`): kept from one drawing to the next. Until the user says,
// null: in full where the edges can be drawn as a field of dots, which a
// million of them are read in, and aggregated where they are lines.
let fullDetail = null;

/**
 * Force full detail (`true`), or let a large graph be drawn aggregated
 * again (`false`); with no argument, change nothing (#498). Returns
 * {detail, large, aggregated}: whether full detail is drawn now, whether
 * what is drawn is large enough to be aggregated (null with nothing
 * drawn), and the cut drawn, {groups, nodes}, or null.
 */
export function detail(on) {
  if (on !== undefined) {
    fullDetail = Boolean(on);
    current?.setDetail?.(fullDetail);
  }
  const shown = current?.cuts.shown ?? null;
  return { detail: fullDetail ?? current?.dots ?? true, large: current ? current.cuts.large : null, aggregated: shown && { groups: shown.groups, nodes: shown.nodes } };
}

/** Say what an action did, in the live region over the view: shown for a few seconds. */
export function say(text, options) {
  current?.say?.(text, options);
}

/** The selected nodes as a command names them, separated by spaces ("" for none). */
export function selectedWords() {
  if (!current) return "";
  const { graph, ids, selection } = current;
  return selection.map((i) => (graph.grouped?.isGroup(i) ? idOf(graph.grouped, ids, i) : commandId(String(ids.get(i))))).join(" ");
}

/** Fit the selection in view, as `f` does. Returns whether there was one. */
export function fitSelection() {
  return current?.fitSelection?.() ?? false;
}

/** Fit the whole drawing, as `0` does. */
export function fitAll() {
  if (!current) return;
  current.fitAll();
}

/**
 * Apply an explore command's delta (UGR bytes, as the engine gave them) to
 * what is drawn: `kind` is "undo", "redo" or "step", `command` the line that
 * made it, `at` when it began (performance.now()), `engine` its ms in the
 * engine and `theirs` whether another client's step it is (a proposal
 * applied): what it adds is marked in that client's colour, else the user's,
 * until the next delta or a click elsewhere. Returns {nodes, edges, slots, bytesUploaded, restored} (what is
 * shown now, and whether saved positions were put back), or null with
 * nothing drawn. Throws if the delta does not fit what is drawn.
 */
export function applyDelta(bytes, options) {
  return current?.apply?.(bytes, options) ?? null;
}

/**
 * Paired mode: another client's selection (the agent's), drawn as a dashed
 * ring in the agent colour (--graph-agent) round each of its nodes, outside
 * the user's own selection ring, which it never changes; it dims nothing
 * and moves no camera. `nodes` are the view's slots, or, with `{keys:
 * true}`, the nodes' keys (as the engine names them). An empty array clears
 * it. Returns {count, missing}: how many nodes carry the ring, and how many
 * asked for are not in the view (or null with nothing drawn). It stays on
 * its nodes through a delta.
 */
export function setOtherSelection(nodes, options) {
  return current?.setOtherSelection?.(nodes, options) ?? null;
}

/** No other client's selection. Whether there was a drawing to clear it in. */
export function clearOtherSelection() {
  return current?.setOtherSelection?.([]) ? true : false;
}

/**
 * Where another client's selection is drawn, for a label beside it ("Claude
 * is looking at 3"): {left, top, right, bottom, width, height, x, y, count}
 * in CSS pixels from the canvas's top left (the box round its nodes and
 * their rings, its centre, and how many shown nodes it has), or null with
 * none. It moves with the camera and the layout: ask again on each frame
 * (onFrame).
 */
export function otherSelectionBox() {
  return current?.otherSelectionBox?.() ?? null;
}

/**
 * Where a label of `size` ({width, height}) goes beside another client's
 * selection, on a canvas whose first `taken.top` and last `taken.bottom`
 * pixels are covered: {x, y} in CSS pixels, or null where it has no place
 * that says which nodes are meant (they are far apart, or out of view), or
 * there is no such selection: the host's legend says it then.
 */
export function otherLabelSpot(size, taken) {
  return current?.otherLabelSpot?.(size, taken) ?? null;
}

/**
 * Preview a proposal: `bytes` is the UGR delta `graph.explore` would return
 * for it. What it would add (and show again) is drawn as ghosts, hollow
 * dashed nodes and dashed edges in --graph-ghost, and the nodes it would
 * hide are struck through, over the view; a new node is drawn where applying
 * the delta would start it (beside the node a new edge joins it to). Nothing
 * is written to the drawing (positions, selection, undo), so exitPreview()
 * leaves it exactly as it was. The camera brings the ghosts into view if they
 * are not, clear of what the host says covers the canvas (`options.covers`:
 * {top, bottom}, in CSS pixels), and exitPreview() puts it back. One preview at a time: this
 * replaces the last, and applying a delta ends it. Returns {nodes, edges,
 * removedNodes, removedEdges, shown}: what would appear and go (removed edges
 * are counted, not drawn), and whether the ghosts are drawn now (not while a
 * coarse level or an aggregated cut is), or null with nothing drawn. Throws
 * if the delta names a node or an edge the drawing has not got.
 */
export function preview(bytes, options) {
  return current?.preview?.(bytes, options) ?? null;
}

/**
 * End the preview, and put the camera back if the preview moved it and
 * nobody has since. With `{accept: true}` its delta is about to be applied:
 * the camera stays, and the new nodes will be where their ghosts were.
 * Returns whether there was one.
 */
export function exitPreview(options) {
  return current?.exitPreview?.(options) ?? false;
}

/** What the preview shows ({nodes, edges, removedNodes, removedEdges}), or null with none. */
export function previewCounts() {
  return current?.view.ghostCounts() ?? null;
}

/**
 * A drawing's state, for graph tabs: {nodes, positions (x then y, a
 * Float32Array), camera ([x, y, pixelsPerUnit, width, height]), following
 * (whether the camera fits the layout as it moves), selection and other
 * (Uint32Arrays of slots), result}: one copy of the positions, a few bytes
 * more; with {result: true}, `result` is the drawing's result as UGR
 * (resultBytes), what show() draws it from again, else null. Null with
 * nothing drawn.
 */
export function snapshotState(options) {
  return current?.snapshot?.(options) ?? null;
}

/**
 * Put a drawing back as snapshotState() saved it: its positions (the layout
 * is put at them, with nothing to run, as an undo does), its camera (or the
 * fit, if it followed) and both selections. The state must be of the drawing
 * shown now (as many nodes); throws otherwise, and for a grouped drawing.
 * Another drawing is drawn again by show() from the saved `result` and
 * `positions` (sent as {ugr, positions}, saved positions: no layout runs),
 * then restored.
 */
export function restoreState(saved) {
  return current?.restore?.(saved) ?? false;
}

/**
 * Call `listener` after each frame drawn, while this drawing is shown: a
 * label beside the agent's selection follows the camera so. Returns a
 * function that stops it.
 */
export function onFrame(listener) {
  const state = current;
  if (!state) return () => {};
  state.frameListeners.add(listener);
  return () => state.frameListeners.delete(listener);
}

/**
 * For each node, how many of its edges in the property graph lead to
 * something not shown (a Uint32Array, the engine's count after the last
 * delta): the tooltip and the header say it as +N. False if it is not of
 * what is drawn now.
 */
export function setNotShown(counts) {
  return current?.setNotShown?.(counts) ?? false;
}

/**
 * Free a view that is done with. A view that cannot be freed (a call that
 * found it borrowed leaves it so, for good: wasm-bindgen counts the caller
 * and throws before it uncounts) is left to the page's memory: the pane it
 * was drawn in is closed or drawn again all the same.
 */
function freeView(view) {
  try {
    view.free();
  } catch (e) {
    console.warn(`a graph view could not be freed: ${String(e?.message ?? e)}`);
  }
}

/** Stop the layout and drop the view and its canvas. */
export function close() {
  seq++;
  const state = current;
  if (!state) return;
  current = null;
  if (state.frame) cancelAnimationFrame(state.frame);
  state.worker?.terminate();
  for (const undo of state.cleanup) undo();
  // Not under a read-back (inked): the view is borrowed until it settles,
  // and freeing a borrowed view throws.
  if (state.reading) state.reading.finally(() => freeView(state.view));
  else freeView(state.view);
  state.canvas.remove();
  state.tip.remove();
  state.inspector?.remove();
}

/** How many `values` there are, and their median, 95th percentile and greatest (null for none). */
function spread(values) {
  const sorted = Float64Array.from(values).sort();
  const at = (q) => (sorted.length ? Math.round(sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))] * 100) / 100 : null);
  return { count: sorted.length, p50: at(0.5), p95: at(0.95), max: at(1) };
}

/**
 * What is selected, for a host that shows it itself: {nodes: [{slot, key,
 * name, degree, values}], edge: {from, to, values} or null}, `values` the
 * drawing's own ([name, text] pairs), nodes in the order selected.
 */
export function selected() {
  if (!current) return { nodes: [], edge: null };
  const { graph, ids, degree, selection, edge } = current;
  const node = (slot) => ({ slot, key: String(ids.get(slot)), name: graph.nameOf(slot), degree: degree[slot], values: slot < graph.n ? graph.valuesOf(slot) : [] });
  return { nodes: selection.map(node), edge: edge && { from: called(edge.src), to: called(edge.dst), values: edge.edge < graph.src.length ? graph.edgeOf(edge.edge).values : [] } };
}

/** How many drawn edges node `slot` has; null with no such node. */
export function degreeAt(slot) {
  return current?.degree[slot] ?? null;
}

/**
 * What the drawing's sizes and colours mean, for a host that says it itself:
 * {nodes, edges, size, weight, color, colors: [{swatch, label, count}]}, the
 * columns' names or null, and each colour's swatch class (graph-pane.css). The
 * communities the view found and coloured itself are not in it.
 * Null with nothing drawn.
 */
export function legendOf() {
  if (!current) return null;
  const { graph, nodes, edges } = current;
  const asked = graph.color && !graph.colorFound;
  const colors = asked ? graph.colorLabels.map((label, i) => ({ swatch: `c${i}`, label, count: graph.colorCounts[i] })) : [];
  const others = (graph.colorOther ?? 0) + (graph.colorMissing ?? 0);
  if (asked && others) colors.push({ swatch: "other", label: graph.colorOther ? "Other" : "No value", count: others });
  return { nodes, edges, size: graph.size ? graph.sizeBy : null, weight: graph.weight ? graph.weightBy : null, color: asked ? graph.colorBy : null, colors };
}

function fieldOf(view) {
  const [edges = 0, landmarks = 0, bytes = 0] = view.fieldInfo();
  return { edges, landmarks, bytes };
}

/** For tests: what is drawn. */
export function info() {
  if (!current) return null;
  const { nodes, edges, backend, iterations, level, levels, layoutDone, frames, hoverPicks } = current;
  // `name` is what the drawing calls the node (null: its key), `label` the
  // vertex table it is of.
  const { graph } = current;
  const node = (index) => ({ index, id: current.ids.get(index), name: graph.nameOf(index), label: graph.labelOf(index), degree: current.degree[index], notShown: current.notShown?.[index] ?? null });
  const selection = current.selection.map(node);
  return {
    nodes,
    edges,
    backend,
    iterations,
    level,
    levels,
    layoutDone,
    // Whether the layout's newest positions wait for the next frame: what
    // is drawn is not yet where the layout has the nodes (URSA-10).
    pending: current.pending !== null,
    // Whether the nodes are where POSITIONS (query) put them (#502): no
    // layout ran.
    saved: current.saved,
    // The selected nodes in the order selected, the last of them, the node
    // under the pointer, and how many times the pointer was looked up.
    selection,
    // The selected edge: its index and its ends.
    edge: current.edge && { index: current.edge.edge, src: node(current.edge.src), dst: node(current.edge.dst) },
    pinned: Array.from(current.pinned ?? [], (i) => current.ids.get(i)),
    // What the last action said, while it is shown.
    said: current.canvas.parentElement?.querySelector(".graph-said")?.textContent ?? "",
    picked: selection.at(-1) ?? null,
    hovered: current.hovered === null ? null : node(current.hovered),
    hoverPicks,
    // How many nodes the search that made the selection matched (0: no
    // search made it), and whether the camera is moving to fit it.
    matched: current.matched,
    fitting: current.fitting,
    // Exploring: the node slots (shown or hidden), the deltas applied, the
    // nodes with a command running or queued, and whether the engine's
    // counts of what is not shown are in.
    slots: current.view.nodeCount,
    deltas: current.deltas,
    // Whether the layout's first positions are in, and the layout's epoch.
    positioned: current.positioned,
    epoch: current.epoch,
    busy: [...current.busy.keys()].map(node),
    notShownKnown: current.notShown !== null,
    frames,
    // The frame budget (#495) and the refinement at rest (#496): {k, nodes,
    // edges, ordered, p95, frames, limit, refining, refined, refinement}
    // (GraphView.frameInfo), whether the canvas lacks anything after the
    // last frame, and the ms the layout worker took to order the edges
    // (null until it has).
    frame: { ...current.view.frameInfo(), partial: current.view.framePartial, orderMs: current.orderMs },
    // The level of the layout's hierarchy drawn in place of the graph
    // (#497): {level, levels, nodes, nodesDrawn, edges, edgesDrawn,
    // totalEdges} (GraphView.levelInfo), or null when the graph is drawn;
    // and the levels that have arrived, coarsest first: [level, nodes].
    coarse: current.view.levelInfo() ?? null,
    // What the frames of the coarse levels cost: how many, and the median,
    // the 95th percentile and the most, in ms (null before any).
    levelFrames: spread(current.levelFrames),
    hierarchy: current.hierarchy.levels.filter(Boolean).map((l) => [l.level, l.n]).reverse(),
    // The aggregated view (#498): the cut drawn in place of the graph,
    // {groups, merged, nodes, groupsDrawn, edges, edgesDrawn, totalEdges}
    // (GraphView.cutInfo), or null when the graph itself is; whether cuts
    // are asked for (a large graph, laid out coarse to fine, full detail
    // not forced), whether an answer is awaited or the last one is still
    // to be drawn (its discs and labels come with the next frame, URSA-19),
    // what the cuts took in the layout worker, in ms, and the labels on
    // the canvas.
    cut: current.view.cutInfo() ?? null,
    // The field of dots: whether the view draws one, how far the edges are
    // dots now (0, lines, to 1), the edges counted into it so far, the nodes
    // over it, what its textures hold, and whether the drawing is coloured
    // by the communities found.
    field: { on: current.dots, shown: current.view.fieldShown, ...fieldOf(current.view), communities: current.graph.colorBy === COMMUNITY && current.communities !== null },
    cuts: { on: current.cuts.on, large: current.cuts.large, detail: !current.cuts.wanted, waiting: current.cuts.waiting || current.cutRest !== 0 || current.cutUndrawn, ms: spread(current.cuts.took), last: current.cuts.took.at(-1) ?? null, prepared: current.cuts.prepared },
    // The nodes' names on the canvas (URSA-26), each {node, text, mark, x,
    // y, width, height} in CSS pixels, and the edges' marks (URSA-27): how
    // many are drawn by weight and how many arrowheads there are, on the
    // edges and on the highlighted ones.
    names: current.names.shown(),
    // What the last step added, marked as new, and whether another client's did.
    fresh: { nodes: [...current.fresh].map(node), theirs: current.freshTheirs },
    marks: Object.fromEntries(["weighted", "arrows", "highlighted"].map((k, i) => [k, current.view.marks()[i]])),
    groupLabels: current.labels.filter((l) => !l.hidden).map((l) => l.textContent),
    // A grouped drawing (#499): what it is grouped by, its groups and the
    // nodes they stand for, the open groups, each open group's radius in
    // the layout's units, and where each node is on the canvas now with
    // its group's node ([x, y, group], in canvas pixels); null otherwise.
    grouped: current.graph.grouped && {
      by: current.graph.grouped.by,
      groups: current.graph.grouped.groups,
      total: current.graph.grouped.total,
      open: current.graph.grouped.open,
      radii: Object.fromEntries(current.radii),
      names: Array.from({ length: Math.min(current.graph.grouped.groups, 50) }, (_, i) => current.graph.grouped.names.get(i)),
      at: Array.from({ length: Math.min(current.view.nodeCount, 5000) }, (_, i) => [...current.view.nodePixel(i), current.graph.grouped.of[i]]),
    },
    camera: Array.from(current.view.camera()),
    // What is kept clear for the inspector's panel: canvas pixels at the
    // left, top, right and bottom, whether the camera follows the layout,
    // and whether a move to make room is waiting or under way.
    room: { inset: current.room, following: current.view.following(), waits: current.roomWaits() },
    drawnAs: current.drawnAs,
    width: current.canvas.width,
    height: current.canvas.height,
  };
}

/**
 * For tests: a frame drawn offscreen, summarised: its size, its corner pixel
 * (the background), how many pixels are not the background, and how many
 * are each palette colour (`palette[i]`, within a small distance: node
 * fills, not their blend with edges).
 */
export async function inked() {
  const state = current;
  if (!state) return null;
  state.paused = true;
  // The view is borrowed until the pixels come: frames, slices and the
  // hover wait (state.paused), and close() frees it afterwards.
  let read;
  state.reading = new Promise((resolve) => (read = resolve));
  try {
    // The view as it is now, not as its last frame was: the layout's
    // newest positions, which wait for the next frame (a grouped drawing's
    // last ones can come with its "done", URSA-10), and a level's or a
    // cut's discs, which are given to the GPU by a frame.
    takePending(state);
    state.view.refreshLevel();
    const px = await state.view.snapshot();
    const hex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
    const { background, palette } = theme();
    const bg = hex(background);
    const colors = palette.map(hex);
    const counts = new Array(colors.length).fill(0);
    let count = 0;
    for (let i = 0; i < px.length; i += 4) {
      const [r, g, b] = [px[i], px[i + 1], px[i + 2]];
      if (Math.abs(r - bg[0]) + Math.abs(g - bg[1]) + Math.abs(b - bg[2]) < 15) continue;
      count++;
      for (let c = 0; c < colors.length; c++) {
        const [cr, cg, cb] = colors[c];
        if (Math.abs(r - cr) + Math.abs(g - cg) + Math.abs(b - cb) < 24) {
          counts[c]++;
          break;
        }
      }
    }
    return { width: state.canvas.width, height: state.canvas.height, inked: count, corner: [px[0], px[1], px[2]], palette: counts };
  } finally {
    state.paused = false;
    state.reading = null;
    read();
    if (current === state) state.redraw?.(false);
  }
}

/**
 * For graphTimings (#430): what drawing and using the view cost, times on
 * the page's clock given from `origin` (the last `.graph`'s Enter). See
 * graph-timings.js's read().
 */
export const readTimings = (origin) => ({ ...timings.read(origin), memory: memoryNow() });

/**
 * For graphTimings (#501): what the two ursa-viz instances hold now, each
 * as {bytes, perEdge}: the bytes of its WebAssembly memory (the view's, on
 * this page; the layout worker's, as its last message gave it) and those
 * bytes per edge slot of the graph drawn (`edges`). Null with nothing
 * drawn. A WebAssembly memory only grows, so each is its instance's peak
 * since it loaded: a spare worker starts fresh with each drawing, and the
 * view's module is this page's for as long as it is open.
 */
function memoryNow() {
  const state = current;
  if (!state) return null;
  const edges = state.view.edgeCount;
  const part = (bytes) => (bytes == null ? null : { bytes, perEdge: edges ? Math.round(bytes / edges) : null });
  return { edges, view: part(vizMemory?.buffer.byteLength), layout: part(state.layoutMemory) };
}
/** For tests: forget the frames and picks timed so far. */
export const resetTimings = () => timings.reset();

/**
 * For graphMemory (#430): `wasm`, the bytes of the view's WebAssembly memory
 * and of the layout worker's (as its last message gave it; null with nothing
 * drawn), and `userAgent`, performance.measureUserAgentSpecificMemory()'s
 * answer ({bytes, breakdown}) for the page and its workers. That needs
 * cross-origin isolation (#429), and the browser may wait for a garbage
 * collection before it answers: after `timeoutMs` (10 s), or without
 * isolation, `userAgent` is null and `userAgentError` says why.
 */
export async function memory({ timeoutMs = 10_000 } = {}) {
  const loaded = viz ? await viz.catch(() => null) : null;
  const out = {
    crossOriginIsolated: globalThis.crossOriginIsolated === true,
    wasm: { view: loaded?.wasm?.memory?.buffer.byteLength ?? null, layout: current?.layoutMemory ?? null },
    userAgent: null,
  };
  if (!out.crossOriginIsolated || !performance.measureUserAgentSpecificMemory) {
    out.userAgentError = out.crossOriginIsolated ? "not supported by this browser" : "the page is not cross-origin isolated";
    return out;
  }
  try {
    let timer;
    const late = new Promise((_, reject) => (timer = setTimeout(() => reject(new Error(`no answer in ${timeoutMs} ms`)), timeoutMs)));
    const m = await Promise.race([performance.measureUserAgentSpecificMemory(), late]).finally(() => clearTimeout(timer));
    out.userAgent = { bytes: m.bytes, breakdown: m.breakdown.filter((b) => b.bytes > 0).map((b) => ({ bytes: b.bytes, types: b.types, urls: b.attribution.map((a) => a.url) })) };
  } catch (e) {
    out.userAgentError = String(e?.message ?? e);
  }
  return out;
}

/**
 * For tests: the view at the layout's newest positions, which the next frame
 * would draw: a test that reads a node's place as the layout ends clicks
 * where the node will be.
 */
function atNewest(state) {
  // Nodes on their way out from their parents (#497): in place.
  const split = state.hierarchy.settle();
  if (split?.level === 0 && split.xy.length === 2 * state.view.nodeCount) state.pending = split.xy;
  if (state.heldMoved) state.pending ??= state.view.positions();
  if (!takePending(state)) return;
  state.redraw?.(false);
}

/**
 * The layout's newest positions (`state.pending`), given to the view now
 * rather than by the next frame; true if there were any. A grouped
 * drawing's discs (#499) are its scene's, which has a node for each node,
 * and are moved with them: given only the graph's, the discs would stay
 * where they were until the layout's next positions, and a grouped
 * layout's last come with its "done".
 */
function takePending(state) {
  if (!state.pending) return false;
  holdPins(state, state.pending);
  state.view.setPositions(state.pending);
  if (state.graph.grouped) state.view.setLevelPositions(state.pending);
  state.pending = null;
  return true;
}

/**
 * Put the pinned nodes, and those being dragged, where they are held, in the
 * positions `xy` (x then y, one per node): the layout may have them
 * elsewhere. Whether that changed any.
 */
function holdPins(state, xy) {
  const n = xy.length / 2;
  let moved = false;
  for (const held of [state.pins, state.held]) {
    for (const [i, at] of held) {
      // (A node dragged from its pin is where it is dragged.)
      if (!at || i >= n || (held === state.pins && state.held.has(i))) continue;
      const [x, y] = at;
      if (xy[i] === Math.fround(x) && xy[i + n] === Math.fround(y)) continue;
      xy[i] = x;
      xy[i + n] = y;
      moved = true;
    }
  }
  return moved;
}

/**
 * For tests: where every shown node is, by its key: {ids, xy} with `xy` the
 * view's positions (x then y, one per node slot), read back from the view
 * once the layout's newest are in it.
 */
export function placement() {
  const state = current;
  if (!state) return null;
  atNewest(state);
  const ids = Array.from({ length: state.ids.length }, (_, i) => String(state.ids.get(i)));
  return { ids, xy: state.view.positions() };
}

/**
 * For tests: where the node with the key `id` is drawn, {index, x, y} in CSS
 * pixels from the canvas's top left, or null with no such node.
 */
export function nodePlace(id) {
  const state = current;
  if (!state) return null;
  atNewest(state);
  for (let index = 0; index < state.ids.length; index++) {
    if (String(state.ids.get(index)) !== String(id)) continue;
    const [x, y] = state.view.nodePixel(index);
    const ratio = state.canvas.width / state.canvas.clientWidth;
    return { index, x: x / ratio, y: y / ratio, hidden: (state.graph.removed[index] & 1) === 1 };
  }
  return null;
}

/**
 * For tests: up to `limit` shown nodes with the most edges not shown (the
 * engine's count), each {index, id, notShown, x, y} with its place in whole
 * CSS pixels of the canvas; only those on the canvas that a click there picks.
 * The inspector's panel can be over one until the camera has made room for it
 * (`graph().room.waits` is false again, #493).
 */
export function expandable(limit = 10) {
  const state = current;
  if (!state?.notShown) return [];
  atNewest(state);
  const ratio = state.canvas.width / state.canvas.clientWidth;
  const order = Array.from(state.notShown.keys())
    .filter((i) => state.notShown[i] > 0 && !(state.graph.removed[i] & 1))
    .sort((a, b) => state.notShown[b] - state.notShown[a] || a - b);
  const out = [];
  for (const index of order) {
    if (out.length >= limit) break;
    // At a whole CSS pixel, as a mouse event gives its place.
    const [x, y] = Array.from(state.view.nodePixel(index), (v) => Math.round(v / ratio));
    if (x < 0 || y < 0 || x >= state.canvas.clientWidth || y >= state.canvas.clientHeight || state.view.pick(x * ratio, y * ratio) !== index) continue;
    out.push({ index, id: state.ids.get(index), notShown: state.notShown[index], x, y });
  }
  return out;
}

/**
 * For tests: where the preview's ghosts are with the nodes they hang from
 * ([left, top, right, bottom], or null with none), and each node the last
 * step added, {id, x, y}. In CSS pixels from the canvas's top left.
 */
export function newPlaces() {
  const state = current;
  if (!state) return null;
  atNewest(state);
  const ratio = state.canvas.width / state.canvas.clientWidth;
  const box = state.view.ghostBox();
  return {
    ghosts: box ? Array.from(box, (v) => v / ratio) : null,
    nodes: Array.from(state.fresh, (i) => {
      const [x, y] = state.view.nodePixel(i);
      return { id: state.ids.get(i), x: x / ratio, y: y / ratio };
    }),
  };
}

/**
 * For tests: the edge a click at (x, y) picks (CSS pixels from the canvas's
 * top left), {index, src, dst} with its ends' keys, or null: none within
 * reach, or a node is there.
 */
export function edgeAt(x, y) {
  const state = current;
  if (!state) return null;
  const ratio = state.canvas.width / state.canvas.clientWidth;
  if (state.view.pick(x * ratio, y * ratio) !== undefined) return null;
  const index = state.view.pickEdge(x * ratio, y * ratio, EDGE_REACH_PX * ratio);
  if (index === undefined) return null;
  return { index, src: state.ids.get(state.graph.src[index]), dst: state.ids.get(state.graph.dst[index]) };
}

/** For tests: what the inspector shows (graph-inspector.js's state()), or null. */
export function inspected() {
  return current?.inspector?.state() ?? null;
}

/** For tests: the node drawn at the canvas pixel (x, y), as a click picks it, or null. */
export function nodeAt(x, y) {
  if (current) atNewest(current);
  const node = current?.view.pick(x, y);
  return node === undefined ? null : node;
}
