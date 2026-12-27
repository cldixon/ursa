// Rank the graph by a metric (URSA-30, design/console.md §6): in the
// Inspector while nothing is selected, over the view's figures (metrics.js).
//
//   import { mountRank } from "/console/rank.js";
//   const rank = mountRank(element, { results, session, say });
//
// - The person picks a metric (degree, PageRank, betweenness, …) and runs it
//   on the property graph of the tab shown. It is one of the engine's graph
//   table functions, run as ordinary SQL (`query`), so it is the user's own
//   entry in the Record, and Copy SQL gives the same statement. It is of the
//   whole graph, whatever part of it is drawn.
// - The result is a ranked list: nodes by value, or communities by size, each
//   called by its best connected member. A row selects its nodes in the view;
//   a node that is not drawn says so.
// - "Size nodes" or "Colour nodes" gives the drawing the values (graph.js's
//   mark()), with its legend. Nothing is drawn again: the layout, the camera
//   and the steps explored stay. It is this page's look, kept by graph tab
//   until the tab closes or the page reloads; it is not in the session.
// - Edges are read both ways, as SIZE BY and COLOR BY read them (style.rs's
//   default_call), so the two give the same values.
import { tableFromIPC } from "./vendor/arrow.mjs";
import { quoteIdent } from "./actions.js";
import { columnsOf, copier } from "./metrics.js";

/** The most nodes a metric is fetched for: the highest, should there be more. */
const MOST_ROWS = 200_000;
/** The rows listed at first, and once more are asked for. */
const FIRST = 10;
const MORE = 100;

/**
 * `call`'s rows, the id and then `column`, by `order`, the highest first. With
 * `name`, a column of the nodes' table, what each is called comes last: most
 * of the ranking may not be in the view, which knows only its own nodes' names.
 */
const rows = (graph, name, column, call, order = column) =>
  name === null || [column, order].includes(name)
    ? `SELECT id, ${column} FROM ${call} ORDER BY ${order} DESC, id`
    : `SELECT id, ${column}, n.${quoteIdent(name)} FROM ${call} JOIN ${graph}.nodes n USING (id) ORDER BY ${order} DESC, id`;
const by = (fn, args = ", direction => 'both'") => (g, name) => rows(g, name, fn, `${fn}(${g}${args})`);
const groups = (column, call) => (g, name) => rows(g, name, column, `algorithms(${g}, ${column} => ${call}, degree => degree(direction => 'both'))`, "degree");
/** What can be run: `sql(graph, name)`'s columns are the id, the value and, asked for, the name. `groups`: it is a category. */
export const METRICS = [
  { id: "degree", name: "Degree", about: "How many edges a node has", sql: by("degree") },
  { id: "pagerank", name: "PageRank", about: "Linked to by nodes that are themselves well linked", sql: by("pagerank") },
  { id: "betweenness", name: "Betweenness", about: "On the shortest paths between other nodes. Exact, so slow on a large graph", sql: by("betweenness") },
  { id: "closeness", name: "Closeness", about: "Few steps from every other node", sql: by("closeness") },
  { id: "core_number", name: "Core number", about: "In a part where every node has at least this many neighbours", sql: by("core_number", "") },
  { id: "community", name: "Communities", about: "Louvain: groups with more edges inside than between", groups: true, sql: groups("community", "louvain(seed => 1)") },
  { id: "component", name: "Components", about: "The parts of the graph with no edge between them", groups: true, sql: groups("component", "connected_components()") },
];

const el = (tag, className, attrs = {}, words) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  if (words !== undefined) node.textContent = words;
  return node;
};
const number = (n) => n.toLocaleString("en-US");
/** A value: whole numbers and large ones in full, else three significant digits. */
export const shownValue = (v) => (Number.isInteger(v) || Math.abs(v) >= 1000 ? number(Math.round(v)) : Math.abs(v) < 1e-6 ? v.toExponential(2) : String(Number(v.toPrecision(3))));

/**
 * What `rows` ([key, value] in the statement's order) are: {values: key →
 * value, list: [{keys, value}]}, the list being the ranking. A category's
 * is its groups, the largest first, `keys` its members by degree.
 */
export function rankingOf(metric, rows) {
  const values = new Map(rows);
  if (!metric.groups) return { values, list: rows.map(([key, value]) => ({ keys: [key], value })) };
  const members = new Map();
  for (const [key, group] of rows) {
    if (!members.has(group)) members.set(group, []);
    members.get(group).push(key);
  }
  return { values, list: [...members].map(([group, keys]) => ({ group, keys, value: keys.length })).sort((a, b) => b.value - a.value) };
}

/** The section in `mount`, hidden while no graph is shown: see the top of this file. */
export function mountRank(mount, { results, session, say }) {
  const section = el("section", "rk", { hidden: "", "aria-label": "Rank the graph by a metric" });
  const form = el("form", "rk-form");
  const select = el("select", "rk-select", { "aria-label": "Metric" });
  for (const m of METRICS) select.append(el("option", "", { value: m.id, title: m.about }, m.name));
  const go = el("button", "rk-run", { type: "submit" }, "Run");
  form.append(el("label", "rk-label", {}, "Rank by"), select, go);
  const body = el("div", "rk-body");
  section.append(form, body);
  mount.append(section);

  /** Graph tab → {graph, metric, sql, ranking, more, all, running, error, size, color}. */
  const kept = new Map();
  const view = () => results.pane()?.view();
  /** What is shown: {key (its graph tab), drawn (graph.js's marked())}, or null. */
  function current() {
    const tab = results.shownGraph();
    const drawn = tab && tab.kind !== "preview" && view()?.marked();
    return drawn ? { key: tab.graphTab ?? tab.id, drawn } : null;
  }

  /** Give the drawing shown the marks its tab has, if it lacks them. */
  function dressUp(now, state) {
    const marks = state?.size || state?.color ? { size: state.size ?? null, color: state.color ?? null } : null;
    const has = now.drawn.marks;
    if ((has?.size ?? null) === (marks?.size ?? null) && (has?.color ?? null) === (marks?.color ?? null)) return;
    view().mark(marks);
    now.drawn = view().marked();
  }

  function update() {
    const now = current();
    section.hidden = !now;
    if (!now) return;
    let state = kept.get(now.key);
    // The tab draws another graph now: the values are not its nodes'.
    if (state && state.graph !== now.drawn.graph) {
      kept.delete(now.key);
      state = null;
    }
    dressUp(now, state);
    section.toggleAttribute("data-coloured", Boolean(state?.color));
    render(now, state);
  }

  // ---------------------------------------------------------------- running one

  /** The column that names `graph`'s nodes, if the one the view names them by is their table's; else null. */
  async function nameColumn(graph, labelBy) {
    if (!labelBy || labelBy === "id") return null;
    const catalog = await session.client?.call("catalog", {}).catch(() => null);
    const vertices = catalog?.graphs?.find((g) => g.name === graph)?.vertices ?? [];
    return vertices.length === 1 && columnsOf(catalog, vertices[0].table)?.includes(labelBy) ? labelBy : null;
  }

  async function run() {
    const now = current();
    if (!now?.drawn.graph) return;
    const metric = METRICS.find((m) => m.id === select.value);
    const { key } = now;
    const { graph, labelBy } = now.drawn;
    const sql = metric.sql(quoteIdent(graph), await nameColumn(graph, labelBy));
    if (kept.get(key)?.running) return;
    const before = kept.get(key);
    const reply = session.run("query", { sql, rows: MOST_ROWS }, { label: `${metric.name} of ${graph}` });
    const running = { reply, metric };
    kept.set(key, { ...(before ?? {}), graph, running, error: null });
    update();
    let next;
    try {
      const r = await reply;
      const table = tableFromIPC(r.arrow);
      const [ids, values] = [table.getChildAt(0), table.getChildAt(1)];
      const rows = Array.from({ length: table.numRows }, (_, i) => [String(ids.get(i)), metric.groups ? String(values.get(i)) : Number(values.get(i))]);
      const called = table.getChildAt(2);
      const names = new Map(called ? rows.flatMap(([id], i) => (called.get(i) ? [[id, String(called.get(i))]] : [])) : []);
      if (r.result) session.client?.call("close", { result: r.result }).catch(() => {});
      next = { metric, sql, names, ranking: rankingOf(metric, rows), more: r.more, all: false };
      say(`${metric.name} of ${graph}: ${number(next.ranking.list.length)} ${metric.groups ? "groups" : "nodes"}, ranked`);
    } catch (e) {
      const cancelled = e.kind === "cancelled";
      next = { error: cancelled ? null : `Could not run ${metric.name}: ${e.message}` };
      say(next.error ?? `${metric.name} cancelled`);
    }
    const state = kept.get(key);
    // Its tab closed, or draws another graph, meanwhile.
    if (state?.running !== running) return;
    kept.set(key, { ...state, ...next, running: null });
    // What is sized or coloured by the metric follows it.
    if (next.ranking && kept.get(key)[metric.groups ? "color" : "size"]) mark(key, true);
    update();
  }
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    const running = kept.get(current()?.key)?.running;
    if (running) session.cancel(running.reply);
    else run();
  });

  /** Size or colour the nodes of graph tab `key` by its ranking, or not. */
  function mark(key, on) {
    const state = kept.get(key);
    const { metric, ranking } = state;
    if (!metric.groups) state.size = on ? { by: metric.id, values: ranking.values } : null;
    else {
      // A label is only a number: a group goes by its best connected member.
      const names = new Map(ranking.list.map((g) => [g.group, `${g.keys[0]}’s`]));
      state.color = on ? { by: metric.id, values: ranking.values, nameOf: (group) => names.get(group) } : null;
    }
  }

  // ---------------------------------------------------------------- drawing it

  function render({ key, drawn }, state) {
    const had = body.contains(document.activeElement) ? document.activeElement.dataset.key : undefined;
    const ok = Boolean(drawn.graph);
    select.disabled = !ok;
    go.disabled = !ok;
    go.textContent = state?.running ? "Cancel" : "Run";
    body.setAttribute("aria-busy", String(Boolean(state?.running)));
    const content = [];
    if (!ok) content.push(el("p", "mx-note", {}, "Metrics run on a property graph. This view is drawn from a query's rows."));
    if (state?.running) content.push(el("p", "mx-note", {}, `Running ${state.running.metric.name} on ${state.graph}…`));
    if (state?.error) content.push(el("p", "mx-note rk-error", {}, state.error));
    if (ok && state?.ranking) content.push(...ranked(key, drawn, state));
    body.replaceChildren(...content);
    if (had !== undefined) (body.querySelector(`[data-key="${CSS.escape(had)}"]`) ?? select).focus();
  }

  function ranked(key, drawn, state) {
    const { metric, ranking, sql, graph } = state;
    const which = metric.groups ? "color" : "size";
    const head = el("div", "rk-head");
    const toggle = el("button", "rk-mark", { type: "button", "aria-pressed": String(state[which]?.values === ranking.values), "data-key": "mark" }, metric.groups ? "Colour nodes" : "Size nodes");
    if (drawn.grouped) {
      toggle.disabled = true;
      toggle.title = "This view draws groups, not nodes";
    }
    toggle.addEventListener("click", () => {
      mark(key, toggle.getAttribute("aria-pressed") !== "true");
      update();
    });
    head.append(el("span", "rk-title", { title: metric.about }, `${metric.name} in all of ${graph}`), toggle, copier(metric.name, sql, say));

    const shown = ranking.list.slice(0, state.all ? MORE : FIRST);
    const found = view().nodesOf(shown.flatMap((r) => (metric.groups ? r.keys : r.keys.slice(0, 1))));
    const list = el("ol", "rk-list", { "aria-label": `${metric.groups ? "Groups by size" : "Nodes"}: ${metric.name}` });
    shown.forEach((r, i) => {
      const first = found.get(r.keys[0]);
      const slots = r.keys.map((k) => found.get(k)?.slot).filter((s) => s !== undefined);
      const name = first?.name ?? state.names.get(r.keys[0]) ?? r.keys[0];
      const value = metric.groups ? `${number(r.value)} ${r.value === 1 ? "node" : "nodes"}` : shownValue(r.value);
      const row = el("button", "rk-row", { type: "button", "data-key": `row ${r.group ?? r.keys[0]}` });
      const called = name !== r.keys[0] ? `${name} (${r.keys[0]})` : name;
      row.setAttribute("aria-label", `${i + 1}. ${metric.groups ? "The group of " : ""}${called}: ${value}${slots.length ? "" : ", not in this view"}`);
      row.title = slots.length ? (metric.groups ? `The group of ${called}. Select the ${number(slots.length)} in this view` : called) : `${called} is not in this view`;
      const at = drawn.categories?.indexOf(r.group) ?? -1;
      const swatch = state.color?.values === ranking.values ? el("span", `rk-swatch swatch ${at >= 0 ? `c${at}` : "other"}`) : "";
      row.append(el("span", "rk-n", {}, String(i + 1)), swatch, el("span", "rk-name", {}, name), called === name ? "" : el("span", "rk-key", {}, r.keys[0]), el("span", "rk-value", {}, metric.groups ? number(r.value) : value));
      if (slots.length)
        row.addEventListener("click", () => {
          view().selectFound(slots);
          // The panel shows the selection now: the keyboard goes to the view.
          results.pane().element.querySelector(".graph-stage canvas")?.focus();
        });
      else row.setAttribute("aria-disabled", "true");
      const li = el("li");
      li.append(row);
      list.append(li);
    });
    const out = [head, list];
    const rest = Math.min(MORE, ranking.list.length);
    if (!state.all && rest > FIRST) {
      const more = el("button", "mx-link", { type: "button", "data-key": "more" }, `Show ${number(rest)}`);
      more.addEventListener("click", () => {
        state.all = true;
        update();
        body.querySelectorAll(".rk-row")[FIRST]?.focus();
      });
      out.push(more);
    }
    if (state.more) out.push(el("p", "mx-note", {}, `Of the first ${number(MOST_ROWS)} nodes: ${graph} has more.`));
    return out;
  }

  let timer = 0;
  results.on("drawing", () => {
    clearTimeout(timer);
    timer = setTimeout(update);
  });
  results.on("close", (tab) => kept.delete(tab.graphTab ?? tab.id));
  update();

  return {
    element: section,
    /** Move the keyboard here; false where there is nothing to run. */
    focus() {
      if (section.hidden || select.disabled) return false;
      select.focus();
      return true;
    },
    /** For tests: the shown tab's {metric, sql, running, error, size, color}, or null. */
    state() {
      const s = kept.get(current()?.key);
      return s ? { metric: s.metric?.id ?? null, sql: s.sql ?? null, running: Boolean(s.running), error: s.error ?? null, size: s.size?.by ?? null, color: s.color?.by ?? null } : null;
    },
  };
}
