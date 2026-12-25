// The view's metrics (URSA-30, design/console.md §6): a summary of the graph
// shown, in the Inspector while nothing is selected.
//
//   import { mountMetrics } from "/console/metrics.js";
//   const metrics = mountMetrics(element, { results, paired, session });
//
// - It shows how many nodes and edges are shown, and are in the graph; their
//   density; the components of the view; a histogram of their degrees (20
//   bins at most); and, where the nodes are coloured by a category, each
//   category's size.
// - Each figure has its SQL to copy: a query over `explorer.nodes` and
//   `explorer.edges` (§4.8), of the graph tab shown.
// - The page works the figures out itself, from the drawing it has (its UGR,
//   as graph.js draws it), and does not run that SQL: the session enters
//   every `query` in the Record, for every client, and has no way to ask for
//   one that is nobody's step. The two agree, which tests/console-metrics.ts
//   checks by running each.
// - The one figure the drawing does not have, how many nodes and edges the
//   property graph has beyond it, is counted when it is asked for: that is
//   the user's own query, and is in the Record as one.
// - They are worked out again after each change to the drawing, while the
//   section is open and on screen; above 200,000 edges, when asked for.
//
// `figuresOf` and `sqlFor` are plain functions, of a drawing and a tab's id.
import { tableFromIPC } from "./vendor/arrow.mjs";
import { quoteIdent, quoteString } from "./actions.js";

/** The most edges the figures are worked out for without being asked. */
export const LARGE_EDGES = 200_000;
/** The most bars the histogram has. */
export const BINS = 20;
/** The most categories listed; the rest are one line. */
const CATEGORIES = 12;
/** The most nodes the components' SQL is one recursive query for. */
const RECURSIVE_NODES = 1000;
/** Whether the section is open is kept in the browser. */
const OPEN_KEY = "ursa-console-metrics";

// ---------------------------------------------------------------- the figures

/**
 * The figures of `drawing` (graph-data.js's drawingOf) of `result` (ugr.js's
 * readResult): {nodes, edges, directed, density (null for under two nodes),
 * components, degrees: {width, bins: [{from, to, nodes}]}, categories: {by,
 * sizes: [{name, nodes, color}], missing} or null, repeated (a key that two
 * vertex tables share is shown: SQL reads its nodes as one)}. Only what is
 * shown counts: a hidden node keeps its slot, and its edges with it.
 */
export function figuresOf(drawing, result) {
  const { n, src, dst, removed, edgeRemoved } = drawing;
  const degree = new Uint32Array(n);
  // Union-find, halving paths: the components.
  const parent = Uint32Array.from({ length: n }, (_, i) => i);
  const root = (i) => {
    while (parent[i] !== i) i = parent[i] = parent[parent[i]];
    return i;
  };
  let nodes = 0;
  for (let i = 0; i < n; i++) if (!(removed[i] & 1)) nodes++;
  let components = nodes;
  let edges = 0;
  const pairs = drawing.directed ? null : new Float64Array(src.length);
  let paired = 0;
  for (let e = 0; e < src.length; e++) {
    const a = src[e];
    const b = dst[e];
    if (edgeRemoved[e] & 1 || removed[a] & 1 || removed[b] & 1) continue;
    edges++;
    degree[a]++;
    degree[b]++;
    if (a === b) continue;
    if (pairs) pairs[paired++] = Math.min(a, b) * n + Math.max(a, b);
    const [x, y] = [root(a), root(b)];
    if (x !== y) {
      parent[x] = y;
      components--;
    }
  }
  // As density(g) counts: a directed graph's edges over its ordered pairs;
  // else the pairs joined over the pairs.
  let density = null;
  if (nodes > 1) {
    if (!pairs) density = edges / (nodes * (nodes - 1));
    else {
      const sorted = pairs.subarray(0, paired).sort();
      let distinct = 0;
      for (let i = 0; i < paired; i++) if (i === 0 || sorted[i] !== sorted[i - 1]) distinct++;
      density = (2 * distinct) / (nodes * (nodes - 1));
    }
  }
  return { nodes, edges, directed: drawing.directed, density, components, degrees: histogram(degree, removed), categories: categoriesOf(drawing, result), repeated: repeatedKeys(drawing, result) };
}

/** The shown nodes' degrees in at most BINS bins of one whole width, from the least degree. */
function histogram(degree, removed) {
  let lo = Infinity;
  let hi = -Infinity;
  for (let i = 0; i < degree.length; i++) {
    if (removed[i] & 1) continue;
    if (degree[i] < lo) lo = degree[i];
    if (degree[i] > hi) hi = degree[i];
  }
  if (lo > hi) return { width: 1, bins: [] };
  const width = Math.ceil((hi - lo + 1) / BINS);
  const bins = Array.from({ length: Math.floor((hi - lo) / width) + 1 }, (_, b) => ({ from: lo + b * width, to: lo + (b + 1) * width - 1, nodes: 0 }));
  for (let i = 0; i < degree.length; i++) if (!(removed[i] & 1)) bins[Math.floor((degree[i] - lo) / width)].nodes++;
  return { width, bins };
}

/** Each category's shown nodes, in the legend's order (its colours are by it), or null. */
function categoriesOf(drawing, result) {
  if (!drawing.colorBy || drawing.grouped) return null;
  const column = result.nodes.columns.find((c) => c.name === result.encodings.color_by);
  const sizes = Array.from({ length: column.dict.length }, (_, i) => ({ name: column.dict.get(i), nodes: 0, color: i < 8 ? i : null }));
  let missing = 0;
  for (let i = 0; i < drawing.n; i++) {
    if (drawing.removed[i] & 1) continue;
    const size = sizes[column.values[i]];
    if (size) size.nodes++;
    else missing++;
  }
  return { by: drawing.colorBy, sizes: sizes.filter((s) => s.nodes), missing };
}

/** Whether two shown nodes have one key: nodes of two vertex tables. */
function repeatedKeys(drawing, result) {
  if (result.nodes.labelNames.length < 2) return false;
  const seen = new Set();
  for (let i = 0; i < drawing.n; i++) {
    if (drawing.removed[i] & 1) continue;
    const key = drawing.ids.get(i);
    if (seen.has(key)) return true;
    seen.add(key);
  }
  return false;
}

// ---------------------------------------------------------------- their SQL

/** The algorithms that make categories, called as COLOR BY calls them (ursa-engine's style.rs, default_call). */
const ALGORITHMS = {
  louvain: "louvain(seed => 1)",
  leiden: "leiden(seed => 1)",
  label_propagation: "label_propagation(seed => 1)",
  connected_components: "connected_components()",
};

/**
 * The SQL of each figure of graph tab `graph` ("g1"), as it is typed in the
 * editor: {nodes, edges, density, components, degrees, categories (null
 * where the colours are not from a table, a query or an algorithm this can
 * name)}. `drawing` is as figuresOf takes it, `catalog` the session's, and
 * `size` how many nodes are shown.
 */
export function sqlFor(graph, drawing, catalog = null, size = 0) {
  const tab = quoteString(graph);
  const here = `WHERE graph = ${tab}`;
  const nodes = `SELECT count(*) AS nodes FROM explorer.nodes ${here}`;
  const edges = `SELECT count(*) AS edges FROM explorer.edges ${here}`;
  const density = drawing.directed
    ? `SELECT m / nullif(CAST(n AS DOUBLE) * (n - 1), 0) AS density
FROM (SELECT count(*) AS n FROM explorer.nodes ${here})
CROSS JOIN (SELECT count(*) AS m FROM explorer.edges ${here})`
    : `SELECT 2 * m / nullif(CAST(n AS DOUBLE) * (n - 1), 0) AS density
FROM (SELECT count(*) AS n FROM explorer.nodes ${here})
CROSS JOIN (
  SELECT count(*) AS m FROM (
    SELECT DISTINCT least(src, dst) AS a, greatest(src, dst) AS b
    FROM explorer.edges ${here} AND src <> dst))`;
  // One statement, which compares each node with those it reaches; a larger
  // view is made a property graph of its own, for connected_components().
  const view = `view_${graph}`;
  const components = size > RECURSIVE_NODES
    ? `CREATE OR REPLACE VIEW ${view}_nodes AS SELECT id FROM explorer.nodes ${here};
CREATE OR REPLACE VIEW ${view}_edges AS SELECT src, dst FROM explorer.edges ${here};
CREATE OR REPLACE PROPERTY GRAPH ${view}
  VERTEX TABLES (${view}_nodes KEY (id))
  EDGE TABLES (${view}_edges SOURCE KEY (src) REFERENCES ${view}_nodes (id) DESTINATION KEY (dst) REFERENCES ${view}_nodes (id));
SELECT count(DISTINCT connected_components) AS components FROM connected_components(${view})`
    : `WITH RECURSIVE ties AS (
  SELECT src AS a, dst AS b FROM explorer.edges ${here}
  UNION
  SELECT dst, src FROM explorer.edges ${here}
), reached AS (
  SELECT id, id AS least FROM explorer.nodes ${here}
  UNION
  SELECT ties.b AS id, reached.least
  FROM reached JOIN ties ON ties.a = reached.id
  WHERE reached.least < ties.b
)
SELECT count(*) AS components
FROM (SELECT id, min(least) AS least FROM reached GROUP BY id)
WHERE id = least`;
  const degrees = `WITH degrees AS (
  SELECT n.id, count(e.id) AS degree
  FROM explorer.nodes n
  LEFT JOIN (
    SELECT src AS id FROM explorer.edges ${here}
    UNION ALL
    SELECT dst FROM explorer.edges ${here}
  ) e ON e.id = n.id
  WHERE n.graph = ${tab}
  GROUP BY n.id
), bins AS (
  SELECT min(degree) AS least, (max(degree) - min(degree) + ${BINS}) / ${BINS} AS width FROM degrees
)
SELECT least + (degree - least) / width * width AS degree, count(*) AS nodes
FROM degrees CROSS JOIN bins
GROUP BY 1
ORDER BY 1`;
  return { nodes, edges, density, components, degrees, categories: categoriesSql(tab, drawing, catalog) };
}

/**
 * The SQL of the categories' sizes, from where COLOR BY took them (style.rs's
 * resolve), or null. A node added since the drawing (`.expand`) has no
 * colour, and so no category: the values are of the nodes the query drew.
 */
function categoriesSql(tab, drawing, catalog) {
  const { colorBy: by, name, provenance } = drawing;
  if (!by) return null;
  const from = (values) => `SELECT v.category, count(*) AS nodes
FROM explorer.nodes n
LEFT JOIN (
  ${values}
) v ON v.id = n.id
WHERE n.graph = ${tab}
GROUP BY v.category
ORDER BY nodes DESC`;
  const column = quoteIdent(by);
  const text = (key) => `CAST(${quoteIdent(key)} AS VARCHAR)`;
  const sql = provenance?.sql?.trim().replace(/;\s*$/, "") || null;
  const role = (r) => provenance?.roles?.find((c) => c.role === r)?.column;
  // The rows drawn have it themselves: a query's own column (a node's least,
  // where several rows are of it: its distance from the nearest seed).
  if (sql && role("node") && provenance.roles.some((r) => r.column === by)) {
    // (A hop's rows have its seeds beside them, not as rows: distance 0.)
    const seeds = role("seed") && by === role("distance") ? ` UNION ALL SELECT ${text(role("seed"))}, 0 FROM (${sql}\n  )` : "";
    return from(`SELECT id, min(category) AS category FROM (SELECT ${text(role("node"))} AS id, ${column} AS category FROM (${sql}\n  )${seeds}) GROUP BY id`);
  }
  // Else it is the graph's, for the nodes the query drew.
  let drawn = "";
  if (sql) {
    const ends = role("node") ? [role("node"), role("seed")].filter(Boolean) : role("src") && role("dst") ? [role("src"), role("dst")] : null;
    if (!ends) return null;
    drawn = ` WHERE CAST(id AS VARCHAR) IN (${ends.map((end) => `SELECT ${text(end)} FROM (${sql}\n  )`).join(" UNION ")})`;
  }
  const graph = catalog?.graphs?.find((g) => g.name === name);
  const has = graph?.vertices.filter((v) => columnsOf(catalog, v.table)?.includes(by)) ?? [];
  if (has.length) return from(has.map((v) => `SELECT ${text(v.key)} AS id, ${column} AS category FROM ${v.table}${drawn.replace("CAST(id AS VARCHAR)", () => text(v.key))}`).join(" UNION ALL "));
  if (name && ALGORITHMS[by]) return from(`SELECT CAST(id AS VARCHAR) AS id, ${column} AS category FROM algorithms(${quoteIdent(name)}, ${column} => ${ALGORITHMS[by]})${drawn}`);
  if (by === "label") return `SELECT label, count(*) AS nodes\nFROM explorer.nodes WHERE graph = ${tab}\nGROUP BY label\nORDER BY nodes DESC`;
  return null;
}

/** The columns of `table` (as the catalog's graphs name it: `members`, `db.main.members`), or null. */
function columnsOf(catalog, table) {
  const parts = table.split(".");
  const name = parts.at(-1);
  const schema = parts.at(-2);
  for (const d of catalog.databases)
    for (const s of d.schemas) {
      if (schema && s.name !== schema) continue;
      const t = s.tables.find((t) => t.name === name);
      if (t) return t.columns.map((c) => c.name);
    }
  return null;
}

// ---------------------------------------------------------------- the section

const COPY = '<svg viewBox="0 0 16 16" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5V4A1.5 1.5 0 0 0 9 2.5H4A1.5 1.5 0 0 0 2.5 4v5A1.5 1.5 0 0 0 4 10.5h1.5"/></g></svg>';
const CHEVRON = '<svg class="chevron" viewBox="0 0 12 12" aria-hidden="true"><path d="M3 4.5 6 7.5 9 4.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const el = (tag, className, attrs = {}, words) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  if (words !== undefined) node.textContent = words;
  return node;
};
const number = (n) => n.toLocaleString("en-US");
const plural = (n, one) => `${number(n)} ${n === 1 ? one : `${one}s`}`;
/** A density: three significant digits, and no exponent until it needs one. */
const dense = (d) => (d === null ? "–" : d === 0 ? "0" : d < 1e-6 ? d.toExponential(2) : String(Number(d.toPrecision(3))));

/** A button that copies `sql`, the query of `what`, and says so with `say(text)`; "" where there is none. */
export function copier(what, sql, say) {
  if (!sql) return "";
  const b = el("button", "mx-copy", { type: "button", "aria-label": `Copy SQL: ${what}`, title: `Copy SQL\n\n${sql}`, "data-figure": what });
  b.innerHTML = COPY;
  b.addEventListener("click", async () => {
    const done = await navigator.clipboard.writeText(`${sql};`).then(() => true, () => false);
    say(done ? `Copied the SQL for ${what}` : "Could not copy");
    b.classList.toggle("copied", done);
    setTimeout(() => b.classList.remove("copied"), 1400);
  });
  return b;
}

/**
 * The section in `mount`, hidden while no graph is shown: see the top of
 * this file. `onChange({nodes, edges} | null)` hears what is shown, as soon
 * as the drawing says (before any figure is worked out).
 */
export function mountMetrics(mount, { results, paired, session, onChange = () => {} }) {
  const section = el("section", "mx", { hidden: "", "aria-label": "Metrics of the view" });
  const toggle = el("button", "mx-toggle", { type: "button", "aria-controls": "metrics-body" });
  toggle.innerHTML = CHEVRON;
  toggle.append(el("span", "", {}, "This view"));
  const heading = el("h3", "mx-head");
  heading.append(toggle);
  const body = el("div", "mx-body", { id: "metrics-body" });
  const live = el("span", "visually-hidden", { "aria-live": "polite" });
  section.append(heading, body, live);
  mount.append(section);

  let open = true;
  try {
    open = localStorage.getItem(OPEN_KEY) !== "closed";
  } catch {}

  /** Bumped when the drawing may have changed: figures of an older one are worked out again. */
  let stamp = 0;
  /** What the section shows: {stamp, graph, figures, sql, ms, view} or null. */
  let shown = null;
  /** The large drawing the figures were asked for: they are kept up for it. */
  let asked = null;
  /** Property graph → {nodes, edges}, counted when asked for; the catalog, asked for once (null: ask). */
  const totals = new Map();
  let catalog = null;
  let modules = null;
  let timer = 0;
  let wanted = true;

  const onScreen = () => wanted && open && section.isConnected && body.checkVisibility();
  /** The tab whose graph is shown and what its view says of it, or null. */
  function current() {
    const tab = results.shownGraph();
    const info = tab && results.pane()?.view()?.info();
    return info ? { tab, info } : null;
  }

  /** What is drawn may have changed: once this turn's changes are in. */
  function changed() {
    stamp++;
    soon();
  }
  function soon(ms = 0) {
    clearTimeout(timer);
    timer = setTimeout(() => update().catch((e) => console.error(e)), ms);
  }

  async function update() {
    const now = current();
    onChange(now && { nodes: now.info.nodes, edges: now.info.edges });
    section.hidden = !now || !wanted;
    toggle.setAttribute("aria-expanded", String(open));
    body.hidden = !open;
    if (!now) shown = null;
    if (!now || !onScreen() || (shown?.stamp === stamp && shown.figures)) return;
    const { tab, info } = now;
    if (info.edges > LARGE_EDGES && asked !== tab.button) {
      shown = { stamp, graph: tab.graphTab, figures: null, sql: null, ms: 0, view: { nodes: info.nodes, edges: info.edges } };
      renderLarge(tab);
      return;
    }
    // Reading the drawing would end a camera move: it is let finish.
    if (info.fitting) return soon(60);
    const at = stamp;
    modules ??= Promise.all([import("/ugr.js"), import("/graph-data.js")]);
    const [{ readResult }, { drawingOf }] = await modules;
    if (at !== stamp || !onScreen()) return;
    const start = performance.now();
    const bytes = results.pane()?.snapshotState({ result: true })?.result;
    if (!bytes) return;
    const result = readResult(bytes);
    const drawing = drawingOf(result);
    const figures = figuresOf(drawing, result);
    // `.graph NAME` draws the whole graph, and a hidden node keeps its slot.
    if (drawing.name && drawing.provenance?.rule === "graph" && !drawing.grouped) totals.set(drawing.name, { nodes: drawing.n, edges: drawing.src.length });
    const sql = tab.graphTab && tab.kind !== "preview" ? sqlFor(tab.graphTab, drawing, catalog, figures.nodes) : null;
    shown = { stamp: at, graph: tab.graphTab, name: drawing.name, grouped: Boolean(drawing.grouped), behind: tab.behind, figures, sql, ms: 0, view: { nodes: info.nodes, edges: info.edges } };
    render();
    shown.ms = performance.now() - start;
    // The categories' SQL names the table their colour is a column of.
    if (sql && figures.categories && !catalog && session.client) {
      const mine = shown;
      catalog = await session.client.call("catalog", {}).catch(() => null);
      if (shown !== mine || !catalog) return;
      mine.sql = sqlFor(mine.graph, drawing, catalog, figures.nodes);
      render();
    }
  }

  // ---------------------------------------------------------------- drawing it

  const said = (text) => (live.textContent = text);

  /** One figure's line: its name, its value (and what is beside it), its SQL. */
  function line(name, value, { note = "", sql = null, title = "" } = {}) {
    const row = el("div", "mx-line", { "data-figure": name });
    const dd = el("dd");
    dd.append(el("span", "mx-value", {}, value), note);
    row.append(el("dt", "", title ? { title } : {}, name), dd, copier(name, sql, said));
    return row;
  }

  /** Bars: `rows` [{name, spoken, nodes, swatch?}], each with its count in text. */
  function bars(label, rows) {
    const list = el("ol", "mx-bars", { "aria-label": label });
    const most = Math.max(...rows.map((r) => r.nodes), 1);
    for (const r of rows) {
      const li = el("li", r.nodes ? "" : "none");
      const track = el("span", "mx-track", { "aria-hidden": "true" });
      const bar = el("span", `mx-bar${r.swatch ? ` swatch ${r.swatch}` : ""}`);
      bar.style.width = `${(100 * r.nodes) / most}%`;
      track.append(bar);
      li.append(
        el("span", "visually-hidden", {}, `${r.spoken}: ${plural(r.nodes, "node")}`),
        el("span", "mx-name", { "aria-hidden": "true", title: r.name }, r.name),
        track,
        el("span", "mx-count", { "aria-hidden": "true" }, number(r.nodes)),
      );
      list.append(li);
    }
    return list;
  }

  function group(name, sql, ...content) {
    const box = el("div", "mx-group", { "data-figure": name });
    const head = el("h4", "mx-group-head");
    head.append(el("span", "", {}, name), copier(name, sql, said));
    box.append(head, ...content);
    return box;
  }

  /** What replaces `body`'s content keeps the keyboard where it was. */
  function put(...content) {
    const had = body.contains(document.activeElement) ? document.activeElement.dataset.figure : undefined;
    const top = mount.scrollTop;
    body.replaceChildren(...content);
    mount.scrollTop = top;
    if (had !== undefined) (body.querySelector(`button[data-figure="${CSS.escape(had)}"]`) ?? toggle).focus();
  }

  function render() {
    const { figures: f, sql, name, grouped, behind } = shown;
    const lines = el("dl", "mx-lines");
    const total = name && !grouped ? totals.get(name) : null;
    const of = (n) => (total ? el("span", "mx-of", {}, ` of ${number(n)}`) : "");
    lines.append(
      line("nodes", number(f.nodes), { sql: sql?.nodes, note: of(total?.nodes) }),
      line("edges", number(f.edges), { sql: sql?.edges, note: of(total?.edges) }),
      line("density", dense(f.density), { sql: sql?.density, title: f.directed ? "The edges, over every ordered pair of nodes" : "The pairs of nodes joined, over every pair" }),
      line("components", number(f.components), { sql: sql?.components, title: "The parts of the view with no edge between them" }),
    );
    const content = [lines];
    if (name && !grouped && !total) {
      const b = el("button", "mx-link", { type: "button", "data-figure": "count", title: `Runs ${countSql(name)}` }, `Count all of ${name}`);
      b.addEventListener("click", () => countAll(name, b));
      content.push(b);
    }
    if (f.degrees.bins.length) {
      const { width, bins } = f.degrees;
      const range = (b) => (width === 1 ? number(b.from) : `${number(b.from)}–${number(b.to)}`);
      content.push(group("degree", sql?.degrees, bars("Nodes by degree", bins.map((b) => ({ name: range(b), spoken: `degree ${range(b)}`, nodes: b.nodes })))));
    }
    if (f.categories) {
      const { by, sizes, missing } = f.categories;
      const rows = sizes.slice(0, CATEGORIES).map((s) => ({ name: s.name, spoken: `${by} ${s.name}`, nodes: s.nodes, swatch: s.color === null ? "other" : `c${s.color}` }));
      const rest = sizes.slice(CATEGORIES);
      if (rest.length) rows.push({ name: `${number(rest.length)} more`, spoken: `${number(rest.length)} more`, nodes: rest.reduce((n, s) => n + s.nodes, 0), swatch: "other" });
      if (missing) rows.push({ name: "no value", spoken: "no value", nodes: missing, swatch: "other" });
      content.push(group(by, sql?.categories, bars(`Nodes by ${by}`, rows)));
    }
    if (behind) content.push(el("p", "mx-note", {}, "Of the graph as drawn here: it has changed in the session since. Update draws it."));
    if (f.repeated && sql) content.push(el("p", "mx-note", {}, "Nodes of different tables share keys here. The SQL reads those with one key as one node; these figures do not."));
    put(...content);
  }

  /** A large view: its counts, and the rest when asked for. */
  function renderLarge(tab) {
    const { nodes, edges } = shown.view;
    const sql = tab.graphTab ? sqlFor(tab.graphTab, { directed: true }) : null;
    const lines = el("dl", "mx-lines");
    lines.append(line("nodes", number(nodes), { sql: sql?.nodes }), line("edges", number(edges), { sql: sql?.edges }));
    const b = el("button", "mx-link", { type: "button", "data-figure": "large" }, "Work out the rest");
    b.addEventListener("click", () => {
      asked = tab.button;
      soon();
    });
    put(lines, el("p", "mx-note", {}, `Over ${number(LARGE_EDGES)} edges, the other figures wait to be asked for.`), b);
  }

  // ---------------------------------------------------------------- the whole graph

  const countSql = (name) => `SELECT (SELECT count(*) FROM ${quoteIdent(name)}.nodes) AS nodes, (SELECT count(*) FROM ${quoteIdent(name)}.edges) AS edges`;
  /** Count the property graph: the user's own query, in the Record. */
  async function countAll(name, button) {
    button.disabled = true;
    try {
      const reply = await session.run("query", { sql: countSql(name), rows: 1 }, { label: `count ${name}` });
      const row = tableFromIPC(reply.arrow).get(0);
      totals.set(name, { nodes: Number(row.nodes), edges: Number(row.edges) });
      if (reply.result) session.client?.call("close", { result: reply.result }).catch(() => {});
      live.textContent = `${name} has ${plural(Number(row.nodes), "node")} and ${plural(Number(row.edges), "edge")}`;
      if (shown?.figures) render();
    } catch (e) {
      live.textContent = `Could not count ${name}: ${e.message}`;
      button.disabled = false;
      button.textContent = `Could not count ${name}. Try again`;
      button.title = e.message;
    }
  }

  // ---------------------------------------------------------------- when

  toggle.addEventListener("click", () => {
    open = !open;
    try {
      localStorage.setItem(OPEN_KEY, open ? "open" : "closed");
    } catch {}
    update();
  });
  results.on("drawing", changed);
  // The catalog changed: another table may have the colour, and the graph other rows.
  session.onEvent("catalog", () => {
    catalog = null;
    totals.clear();
    changed();
  });
  // Shown again (the panel unfolded, the log's line opened): what waited is worked out.
  new ResizeObserver(() => onScreen() && shown?.stamp !== stamp && soon()).observe(section);
  paired.on("connect", changed);
  update();

  return {
    element: section,
    /** Whether the host shows it (nothing is selected). */
    want(on) {
      if (wanted === on) return;
      wanted = on;
      update();
    },
    focus: () => toggle.focus(),
    /** For tests: {open, and with figures shown graph, figures, sql, total, ms (to work out and draw them), current (they are of the drawing as it is)}. */
    state: () => !shown ? { open, figures: null, current: false } : { open, graph: shown.graph, figures: shown.figures, sql: shown.sql, total: totals.get(shown.name) ?? null, ms: shown.ms, current: shown.stamp === stamp },
  };
}
