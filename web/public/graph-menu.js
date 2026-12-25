// The Graph view's actions on its nodes, as a menu and as keys
// (design/graph-explorer.md §4 and §7, URSA-28): what each is called, which
// key does it, the context menu that offers them, the list of keys (`?`), and
// the list of the nodes for a screen reader.
//
// It knows nothing of the view or the engine: graph.js says what is selected
// and does what is chosen. Everything here is plain DOM, and every text of the
// data's is set with textContent.

/** Up to this many nodes shown, the view has a list of them too (createList). */
export const MAX_LISTED = 200;

/**
 * The keys of the Graph view, with the focus on it (or on its list of nodes):
 * [keys, what they do]. `?` shows them, and tests/e2e.ts presses each.
 */
export const GRAPH_KEYS = [
  ["Arrows", "Pan (in the list of nodes: move through it)"],
  ["+, -", "Zoom in, zoom out"],
  ["0", "Fit the graph in view"],
  ["f", "Fit the selection"],
  ["Alt+Arrows", "Select the nearest node that way"],
  ["[, ]", "Select the previous or next neighbour of the node"],
  ["Enter", "Expand the selection; with Shift, with no limit up to 5,000"],
  ["h, Delete", "Hide the selection"],
  ["H", "Hide the others: keep only the selection"],
  ["p", "Pin the selection where it is, or unpin it"],
  ["u, Ctrl+Z", "Undo"],
  ["U, Ctrl+Shift+Z", "Redo"],
  ["i", "Go to the inspector; Esc comes back"],
  ["/", "Find nodes"],
  ["a", "Draw every node and edge of a large graph, or its groups again"],
  ["Menu, Shift+F10", "Open the menu of the selection (also a right click)"],
  ["?", "Show these keys"],
  ["Esc", "Clear the selection, then close the view"],
];

/**
 * What the menu offers for `target`, an array of items and `null`s (the lines
 * between them); an item is {id, label, keys?, disabled?}.
 *
 *   nodes      how many nodes it is of (0: the view's own menu)
 *   pinned     whether all of them are pinned
 *   group      in a grouped drawing: "open" or "closed" for a group, "member"
 *              for a member of an open one; else null
 *   grouped    whether the drawing is grouped (nothing is pinned there)
 *   graph      whether it is of a property graph, which has neighbours and paths
 *   pathFrom   what "Path from here" was last chosen on ({key}), or null
 *   key        the node's key, for one node
 *   hidden     how many nodes are hidden
 */
export function menuItems({ nodes, pinned = false, group = null, grouped = false, graph = true, pathFrom = null, key = null, hidden = 0 }) {
  const history = [
    { id: "undo", label: "Undo", keys: "u" },
    { id: "redo", label: "Redo", keys: "U" },
  ];
  if (!nodes) {
    return [
      ...history,
      { id: "showAll", label: hidden ? `Show the hidden nodes (${hidden.toLocaleString("en-US")})` : "Show the hidden nodes", disabled: !hidden },
      null,
      { id: "fit", label: "Fit the graph", keys: "0" },
      { id: "find", label: "Find nodes…", keys: "/" },
      { id: "keys", label: "Keys…", keys: "?" },
    ];
  }
  const items = [];
  if (group === "open") items.push({ id: "expand", label: "Close the group", keys: "Enter" });
  else if (group === "closed") items.push({ id: "expand", label: "Open the group", keys: "Enter" });
  else if (!grouped) items.push({ id: "expand", label: "Expand", keys: "Enter", disabled: !graph }, { id: "expandAll", label: "Expand all", keys: "Shift+Enter", disabled: !graph });
  if (items.length) items.push(null);
  items.push({ id: "hide", label: "Hide", keys: "h" }, { id: "hideOthers", label: "Hide others", keys: "H" });
  if (!grouped) {
    items.push({ id: "pin", label: pinned ? "Unpin" : "Pin", keys: "p" });
    if (graph) {
      items.push(null);
      if (nodes === 1) {
        items.push({ id: "pathFrom", label: "Path from here" });
        const from = pathFrom && pathFrom.key !== key ? pathFrom.key : null;
        items.push({ id: "pathTo", label: from === null ? "Path to here" : `Path to here from ${from}`, disabled: from === null });
      } else {
        items.push({ id: "pathBetween", label: "Path between them", disabled: nodes !== 2 });
      }
    }
  }
  items.push(null, { id: "inspect", label: "Inspect", keys: "i" }, { id: "copy", label: nodes === 1 ? "Copy id" : "Copy ids" });
  return items;
}

/**
 * What a graph command did, as a sentence for the status line: `out` is what
 * the engine printed for `command` (".hide 33", "-1 node, -17 edges").
 */
export function spoken(command, out) {
  const text = String(out ?? "")
    .replace(/\x1b\[[0-9;]*m/g, "")
    .trim()
    .split(/\r?\n/)[0];
  const [, name, what] = /^\.(\w+)\s*(.*)$/.exec(command.trim().replace(/;\s*$/, "")) ?? [];
  const m = /^([+-])([\d,]+ nodes?), ([+-])([\d,]+ edges?)(.*)$/.exec(text);
  if (!m || !name) return text;
  const verb = { expand: "Expanded", collapse: "Closed", hide: "Hid", show: "Showed", path: "Path" }[name];
  if (!verb) return text;
  const ids = what.length > 60 ? `${what.slice(0, 59)}…` : what;
  const [, a, nodes, b, edges, rest] = m;
  const others = name === "hide" && /^others\s/i.test(ids);
  const change = a === b || /^0 /.test(nodes) || /^0 /.test(edges) ? `${nodes} and ${edges} ${(/^0 /.test(nodes) ? b : a) === "+" ? "added" : "gone"}` : `${a}${nodes}, ${b}${edges}`;
  return `${others ? `Hid every node but ${ids.replace(/^others\s+/i, "")}` : `${verb}${ids ? ` ${ids}` : ""}`}: ${change}${rest}`;
}

const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
};

// A menu key as aria-keyshortcuts writes it.
const ariaKeys = (keys) => ({ H: "Shift+H", U: "Shift+U" })[keys] ?? keys;

/**
 * Open a menu called `label` with `items` (menuItems) in `parent`, its corner
 * at `x`, `y` (CSS pixels of the window), kept inside the window. The first
 * item has the focus: the arrows, Home and End move it, a letter goes to the
 * next item that starts with it, Enter and Space choose, and Esc and Tab close
 * it. `choose(id)` is called with the menu closed, and `closed(chosen)` first,
 * to put the focus back. Returns {element, close()}.
 */
export function openMenu({ parent, label, items, x, y, choose, closed = () => {} }) {
  const menu = el("div", "graph-menu");
  menu.setAttribute("role", "menu");
  menu.setAttribute("aria-label", label);
  menu.tabIndex = -1;
  const head = el("div", "graph-menu-head", label);
  head.setAttribute("aria-hidden", "true");
  menu.append(head);
  const rows = [];
  for (const item of items) {
    if (!item) {
      const line = el("div", "graph-menu-line");
      line.setAttribute("role", "separator");
      menu.append(line);
      continue;
    }
    const row = el("div", "graph-menu-item");
    row.setAttribute("role", "menuitem");
    row.dataset.action = item.id;
    row.tabIndex = -1;
    row.append(el("span", "what", item.label));
    if (item.disabled) row.setAttribute("aria-disabled", "true");
    if (item.keys) {
      row.setAttribute("aria-keyshortcuts", ariaKeys(item.keys));
      const keys = el("kbd", null, item.keys);
      keys.setAttribute("aria-hidden", "true");
      row.append(keys);
    }
    row.addEventListener("click", () => pick(item));
    row.addEventListener("pointermove", () => document.activeElement !== row && row.focus({ preventScroll: true }));
    menu.append(row);
    rows.push(row);
  }
  let open = true;
  const close = (chosen = false) => {
    if (!open) return;
    open = false;
    document.removeEventListener("pointerdown", outside, true);
    window.removeEventListener("resize", away);
    window.removeEventListener("blur", away);
    menu.remove();
    closed(chosen);
  };
  const away = () => close();
  const outside = (e) => {
    if (!menu.contains(e.target)) close();
  };
  const pick = (item) => {
    if (item.disabled) return;
    close(true);
    choose(item.id);
  };
  menu.addEventListener("keydown", (e) => {
    // Nothing typed here is for the view, or the page, under it.
    e.stopPropagation();
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const at = rows.indexOf(document.activeElement);
    const go = (i) => rows[(i + rows.length) % rows.length].focus();
    if (e.key === "ArrowDown") go(at + 1);
    else if (e.key === "ArrowUp") go(at < 0 ? -1 : at - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(-1);
    else if (e.key === "Enter" || e.key === " ") rows[at]?.click();
    else if (e.key === "Escape" || e.key === "Tab") close();
    else if (e.key.length === 1) {
      const low = e.key.toLowerCase();
      const next = [...rows.keys()].map((i) => (at + 1 + i) % rows.length).find((i) => rows[i].textContent.toLowerCase().startsWith(low));
      if (next !== undefined) go(next);
    } else return;
    e.preventDefault();
  });
  menu.addEventListener("contextmenu", (e) => e.preventDefault());
  for (const type of ["pointerdown", "pointerup", "dblclick", "wheel"]) menu.addEventListener(type, (e) => e.stopPropagation());
  parent.append(menu);
  // Inside the window: up from the bottom, back from the right.
  const [w, h] = [menu.offsetWidth, menu.offsetHeight];
  const place = (v, size, all) => Math.max(8, v + size + 8 <= all ? v : Math.min(v - size, all - size - 8));
  menu.style.left = `${place(x, w, innerWidth)}px`;
  menu.style.top = `${place(y, h, innerHeight)}px`;
  document.addEventListener("pointerdown", outside, true);
  window.addEventListener("resize", away);
  window.addEventListener("blur", away);
  (rows.find((r) => r.getAttribute("aria-disabled") !== "true") ?? rows[0])?.focus({ preventScroll: true });
  return { element: menu, close: () => close() };
}

/** Show the keys (GRAPH_KEYS) over `parent`; `closed()` puts the focus back. Returns {element, close()}. */
export function openKeys({ parent, closed = () => {} }) {
  const box = el("div", "graph-keys");
  box.setAttribute("role", "dialog");
  box.setAttribute("aria-label", "Keys of the graph view");
  box.tabIndex = -1;
  const head = el("div", "graph-keys-head");
  const x = el("button", null, "×");
  x.type = "button";
  x.setAttribute("aria-label", "Close the list of keys");
  head.append(el("h2", null, "Keys of the graph view"), x);
  const list = el("dl");
  for (const [keys, what] of GRAPH_KEYS) {
    const dt = el("dt");
    keys.split(", ").forEach((k, i) => dt.append(...(i ? [" "] : []), el("kbd", null, k)));
    list.append(dt, el("dd", null, what));
  }
  box.append(head, list);
  let open = true;
  const close = () => {
    if (!open) return;
    open = false;
    box.remove();
    closed();
  };
  x.addEventListener("click", close);
  box.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key !== "Escape" && e.key !== "?") return;
    e.preventDefault();
    close();
  });
  for (const type of ["pointerdown", "pointerup", "dblclick", "wheel", "contextmenu"]) box.addEventListener(type, (e) => e.stopPropagation());
  parent.append(box);
  box.focus({ preventScroll: true });
  return { element: box, close };
}

/**
 * The nodes as a list (a listbox), for a screen reader and for the keyboard:
 * out of sight until it has the focus. The arrows, Home and End move through
 * it and select, Shift with them adds to the selection, Space takes the node
 * in or out of it, and `keydown(e)` hears every other key: the view's own.
 *
 * `select(nodes)` is told the nodes chosen (node indexes). Returns
 * {element, update(options, selected), remove()}: `options` are the nodes'
 * {index, text}, in order (none, or null, hides the list), and `selected`
 * the indexes selected in the view.
 */
export function createList({ parent, prefix = "graph", select, keydown }) {
  const list = el("ul", "graph-list");
  list.hidden = true;
  list.tabIndex = 0;
  list.setAttribute("role", "listbox");
  list.setAttribute("aria-multiselectable", "true");
  list.setAttribute("aria-label", "Nodes of the graph");
  parent.append(list);
  let nodes = [];
  let chosen = [];
  // The node the arrows move from.
  let active = null;
  let shown = "";
  const rowOf = (index) => list.querySelector(`[data-node="${index}"]`);
  const mark = () => {
    const among = new Set(chosen);
    for (const row of list.children) {
      const index = Number(row.dataset.node);
      row.setAttribute("aria-selected", String(among.has(index)));
      row.classList.toggle("active", index === active);
    }
    const row = active === null ? null : rowOf(active);
    if (row) list.setAttribute("aria-activedescendant", row.id);
    else list.removeAttribute("aria-activedescendant");
    if (document.activeElement === list) row?.scrollIntoView({ block: "nearest" });
  };
  const go = (at, extend) => {
    if (!nodes.length) return;
    active = nodes[Math.max(0, Math.min(nodes.length - 1, at))].index;
    select(extend ? [...chosen.filter((i) => i !== active), active] : [active]);
    mark();
  };
  list.addEventListener("keydown", (e) => {
    const at = nodes.findIndex((n) => n.index === active);
    if (!e.ctrlKey && !e.metaKey && !e.altKey) {
      const to = { ArrowDown: at + 1, ArrowUp: at < 0 ? 0 : at - 1, Home: 0, End: nodes.length - 1 }[e.key];
      if (to !== undefined) {
        e.preventDefault();
        return go(to, e.shiftKey);
      }
      if (e.key === " " && active !== null) {
        e.preventDefault();
        select(chosen.includes(active) ? chosen.filter((i) => i !== active) : [...chosen, active]);
        return mark();
      }
    }
    keydown(e);
  });
  list.addEventListener("click", (e) => {
    const row = e.target.closest("[data-node]");
    if (row) go(nodes.findIndex((n) => n.index === Number(row.dataset.node)), e.shiftKey);
  });
  list.addEventListener("focus", mark);
  for (const type of ["pointerdown", "pointerup", "dblclick", "wheel"]) list.addEventListener(type, (e) => e.stopPropagation());
  return {
    element: list,
    update(options, selected) {
      nodes = options ?? [];
      const had = document.activeElement === list;
      const text = nodes.map((n) => `${n.index}\t${n.text}`).join("\n");
      if (text !== shown) {
        shown = text;
        list.replaceChildren(
          ...nodes.map(({ index, text }) => {
            const row = el("li", null, text);
            row.id = `${prefix}-node-${index}`;
            row.dataset.node = index;
            row.setAttribute("role", "option");
            return row;
          }),
        );
      }
      list.hidden = nodes.length === 0;
      chosen = [...selected];
      const there = (index) => nodes.some((n) => n.index === index);
      // Where the view's selection is; or where it was, near what has gone.
      if (chosen.length && !(chosen.includes(active) && there(active))) active = chosen.at(-1);
      else if (active !== null && !there(active)) active = (nodes.find((n) => n.index > active) ?? nodes.at(-1))?.index ?? null;
      mark();
      return !(had && list.hidden);
    },
    remove: () => list.remove(),
  };
}
