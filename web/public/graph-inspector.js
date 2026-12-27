// The inspector: a panel of the Graph view that shows everything known about
// what is selected (design/graph-explorer.md §4, #444).
//
//   a node         its key and label, its degree as drawn and its
//                  neighbours in the whole graph, the values drawn (SIZE BY, COLOR BY, a hop's
//                  distance), buttons (expand, hide, pin, path from here) and
//                  its row of the vertex table
//   an edge        its two ends, its edge columns and its row of the edge
//                  table
//   several nodes  how many, the edges among them, and a WHERE clause to copy
//
// It is self-contained, so it can move to ursa-viz/ui/ as it is: it has no
// import, and knows nothing of the view, the engine or the terminal. Its host
// (graph.js) describes what is selected as plain data (`show`) and gives it
// callbacks: `fetchRow` and `fetchNeighbours` ask the engine, `run` runs a
// command (the pane's commands sink: the shell's terminal), `pin` and `select` change the view. Its styles are
// graph-inspector.css beside it, which it links on first use.
//
// Every value is set with textContent: nothing from the data is ever HTML.
//
// Keys: the host focuses it (`focus()`, on `i`); Esc inside it hands the
// focus back (`onLeave`).
//
// Floating or docked: by default the panel floats over the view (its host
// puts it in the stage, and the view keeps what it draws clear of it). A
// host with a place of its own for it (the Ursa Console's Inspector panel,
// through graph-pane.js's `inspector` option) passes `docked: true`: the
// panel is then a plain block that fills that place, with no close button
// (it shows what is selected for as long as it is selected).

let styled = false;
/** Link graph-inspector.css, once. */
function style() {
  if (styled) return;
  styled = true;
  const link = document.createElement("link");
  link.rel = "stylesheet";
  link.href = new URL("./graph-inspector.css", import.meta.url).href;
  document.head.append(link);
}

const number = (n) => n.toLocaleString("en-US");
const plural = (n, one) => `${number(n)} ${one}${n === 1 ? "" : "s"}`;

/**
 * A node's degree, said once: `values` are its columns ([name, text]) and
 * `drawn` how many edges are drawn at it. A result with a `degree` of its
 * own (`degree(g)`'s) has it in `values` too: {value, others}, that text (or
 * null, where it is what is drawn) and the other columns.
 */
export function degreeOf(values, drawn) {
  const own = values.find(([name]) => name === "degree");
  if (!own) return { value: null, others: values };
  const same = Number(String(own[1]).replaceAll(",", "")) === drawn;
  return { value: same ? null : own[1], others: values.filter((v) => v !== own) };
}

/** What a node is called: its name with its key after it, or its key alone. */
export function calledOf({ key, name }) {
  return name && name !== key ? `${name} (${key})` : key;
}

/** `name` as SQL reads an identifier: bare if it is a plain lower-case name, else quoted. */
export function identifier(name) {
  return /^[a-z_][a-z0-9_]*$/.test(name) ? name : `"${name.replaceAll('"', '""')}"`;
}

/** `key` as a SQL literal: a number as it is for an "int" key, else a string. */
export function literal(key, type) {
  return type === "int" && /^-?\d+$/.test(key) ? key : `'${String(key).replaceAll("'", "''")}'`;
}

/**
 * The `.graph` command `command` with its `clause` ("SIZE BY" or "COLOR BY")
 * naming the column `name`: the clause's name replaced where the command has
 * the clause, and else the clause added at the end.
 */
export function withClause(command, clause, name) {
  const words = clause.trim().split(/\s+/).join("\\s+");
  const has = new RegExp(`(\\b${words}\\s+)("(?:[^"]|"")*"|[^\\s;]+)`, "i");
  const text = command.trim().replace(/;\s*$/, "");
  if (has.test(text)) return text.replace(has, (_, lead) => `${lead}${identifier(name)}`);
  return `${text} ${clause} ${identifier(name)}`;
}

/**
 * A WHERE clause that keeps the nodes with the keys `keys` (each {key, type},
 * type "int" or "text"): `WHERE id IN (33, 0)`.
 */
export function whereOf(keys) {
  return `WHERE id IN (${keys.map((k) => literal(k.key, k.type)).join(", ")})`;
}

/** A node's id as an explore command's word: quoted when it is not one word. */
export const word = (id) => (/^[\w.:@-]+$/.test(id) && !/^(--sql|all|others|at)$/i.test(id) ? id : `'${String(id).replace(/'/g, "''")}'`);

/**
 * The `.path` command between two drawn nodes (each {key}): it adds one
 * shortest path to the drawing and highlights it, keeping the rest.
 */
export function pathCommand(from, to) {
  return `.path ${word(from.key)} ${word(to.key)}`;
}

/**
 * An inspector. `host` gives:
 *
 *   fetchRow(subject)     -> Promise of {table, sql, columns: [{name, numeric}],
 *                            rows: [[text | null]], row, note}: the subject's
 *                            row of the graph's tables
 *   fetchNeighbours(subject) -> Promise of how many neighbours a node has in
 *                            the whole graph, or null
 *   run(command)          run a command (the pane's commands sink)
 *   pin(index)            pin a node, or unpin it: `pinned(on)` says so once it is
 *   path                  {from}: the node a path starts from, once "path from here"
 *                         was chosen ({key, type, graph}, or null), shared with the
 *                         host's own menu
 *   select(index)         select a node alone (an edge's end)
 *   onLeave()             Esc was pressed in the panel: take the focus back
 *   onShow({kind, title}) the panel shows a new subject
 *   onClose()             the panel has closed
 *   docked                true: a block in the host's place, not floating
 *
 * It returns {element, show(subject), close(), focus(), state()}. `element`
 * is the panel, hidden until `show`. A subject may say which `side` of the
 * view the panel takes: "right" (the right, or the bottom where it is a sheet
 * across a narrow view), or "left" (the left, or the top) when what is
 * selected is drawn under where the panel would be. A subject is one of:
 *
 *   {kind: "node", index, key, name, keyType, label, graph, command, degree, values,
 *    pinned, styled}: `graph` is the property graph drawn (or null), `command`
 *    the `.graph` command that drew it, `name` what the drawing calls the
 *    node (or null: its key), `degree` the edges drawn at the node,
 *    `values` its [name, text] pairs, and `styled` whether SIZE BY and COLOR BY
 *    can name a column of its row
 *   {kind: "edge", index, src, dst, label, row, values}: `src` and `dst` are
 *    {index, key, name}
 *   {kind: "nodes", nodes: [{index, key, keyType}], edges}: several nodes, and
 *    how many drawn edges join two of them
 */
export function createInspector(host) {
  style();
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };
  const button = (text, title, onClick) => {
    const b = el("button", null, text);
    b.type = "button";
    if (title) b.title = title;
    b.addEventListener("click", onClick);
    return b;
  };

  const root = el("aside", host.docked ? "graph-inspector docked" : "graph-inspector");
  root.hidden = true;
  root.tabIndex = -1;
  root.setAttribute("aria-label", "Inspector");
  const head = el("div", "inspector-head");
  const title = el("h2", "inspector-title");
  const closeButton = button("", "Close the inspector (the selection stays)", () => close());
  closeButton.className = "inspector-close";
  closeButton.setAttribute("aria-label", "Close the inspector");
  closeButton.textContent = "×";
  // Docked, it closes with the selection: a close button would hide what is selected.
  if (host.docked) head.append(title);
  else head.append(title, closeButton);
  const body = el("div", "inspector-body");
  root.append(head, body);

  // Esc hands the focus back, and goes no further: the pane's own Esc would
  // clear the selection.
  root.addEventListener("keydown", (e) => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    host.onLeave?.();
  });
  // A click in the panel is not a click on the graph under it.
  for (const type of ["pointerdown", "pointerup", "dblclick", "wheel"]) root.addEventListener(type, (e) => e.stopPropagation());

  // What is shown, for state(): tests and the host read it.
  let shown = null;
  // Bumped by every show and close: an answer for an older subject is dropped.
  let seq = 0;
  // The node a path starts from, once "path from here" was pressed: {key, type, graph}.
  const path = host.path ?? { from: null };
  // The button that pins the node shown.
  let pinButton = null;

  /** A list of name and value lines; `tools(name, value)` may give buttons for one. */
  const properties = (pairs, tools) => {
    const list = el("dl", "inspector-props");
    for (const [name, value] of pairs) {
      const dt = el("dt", null, name);
      const dd = el("dd");
      if (value === null) dd.append(el("span", "null", "NULL"));
      else dd.append(el("span", "value", value));
      const extra = tools?.(name, value) ?? [];
      if (extra.length) {
        const bar = el("span", "inspector-tools");
        bar.append(...extra);
        dd.append(bar);
      }
      list.append(dt, dd);
    }
    return list;
  };
  const section = (name) => {
    const s = el("section", "inspector-section");
    if (name) s.append(el("h3", null, name));
    return s;
  };

  /** The subject's table row, asked of the engine and filled in when it comes. */
  const rowSection = (subject, mine, started) => {
    const s = section("row");
    const wait = el("p", "inspector-note", "Reading its row…");
    s.append(wait);
    s.read = Promise.resolve()
      .then(() => host.fetchRow(subject))
      .then(
        (found) => {
          if (mine !== seq) return;
          s.replaceChildren();
          const heading = el("h3", null, found.table ? `row of ${found.table}` : "row");
          if (found.sql) heading.title = found.sql;
          s.append(heading);
          const tools =
            subject.kind === "node" && subject.styled
              ? (name) => {
                  const column = found.columns.find((c) => c.name === name);
                  const out = [button("colour by", `Colour the nodes by ${name}`, () => host.run(withClause(subject.command, "COLOR BY", name)))];
                  if (column?.numeric) out.push(button("size by", `Size the nodes by ${name}`, () => host.run(withClause(subject.command, "SIZE BY", name))));
                  return out;
                }
              : null;
          found.rows.forEach((row, i) => {
            if (found.rows.length > 1) s.append(el("h4", null, `row ${i + 1} of ${found.rows.length}`));
            s.append(properties(found.columns.map((c, j) => [c.name, row[j]]), tools));
          });
          if (found.note) s.append(el("p", "inspector-note", found.note));
          if (found.sql) {
            const sql = el("code", "inspector-sql", found.sql);
            sql.title = "The query that reads this row";
            s.append(sql);
          }
          shown.table = found.table ?? null;
          shown.note = found.note ?? null;
          shown.sql = found.sql ?? null;
          shown.rows = found.rows.map((row) => found.columns.map((c, j) => [c.name, row[j]]));
          shown.rowMs = performance.now() - started;
          shown.engineMs = found.ms ?? null;
          shown.indexed = found.indexed ?? null;
        },
        (e) => {
          if (mine !== seq) return;
          wait.textContent = `Its row could not be read: ${String(e?.message ?? e)}`;
          shown.note = wait.textContent;
          shown.rows = [];
        },
      );
    return s;
  };

  const showNode = (subject, mine, started) => {
    // In a grouped drawing (#499) a node is a group ("open" or "closed")
    // or a member of an open one ("member").
    const isGroup = subject.group === "open" || subject.group === "closed";
    title.textContent = `${isGroup ? "group" : "node"} ${isGroup ? subject.key : calledOf(subject)}`;
    title.title = title.textContent;
    const facts = [];
    if (subject.label) facts.push(["label", subject.label]);
    const degree = el("span", "value", number(subject.degree));
    const list = properties(facts);
    const dd = el("dd");
    // The result's own degree, if it has one, is said here and not again below.
    const { value: own, others } = degreeOf(subject.values, subject.degree);
    if (own !== null) dd.append(el("span", "value", own), el("span", "inspector-unit", " · "));
    dd.append(degree, el("span", "inspector-unit", " drawn"));
    list.append(el("dt", null, "degree"), dd);
    const top = section();
    top.append(list);
    // The row first: the engine answers one question at a time.
    const row = rowSection(subject, mine, started);
    if (subject.graph !== null) {
      row.read
        .then(() => (mine === seq ? host.fetchNeighbours(subject) : null))
        .then(
          (whole) => {
            if (mine !== seq || whole === null || whole === undefined) return;
            shown.neighbours = whole;
            // The result's degree is that count already.
            if (own !== null && Number(own) === whole) return;
            dd.append(el("span", "inspector-unit", " · "), el("span", "value", number(whole)), el("span", "inspector-unit", ` ${whole === 1 ? "neighbour" : "neighbours"} in ${subject.graph}`));
          },
          () => {},
        );
    }
    if (others.length) top.append(properties(others));

    const actions = el("div", "inspector-actions");
    // What a command names it by: its key, or a group's "group:3".
    const key = isGroup ? subject.id : word(subject.key);
    if (subject.group === "open") actions.append(button("collapse", `Close this group (.collapse ${key})`, () => host.run(`.collapse ${key}`)));
    else if (isGroup) actions.append(button("expand", `Open this group: its members, in its disc (.expand ${key})`, () => host.run(`.expand ${key}`)));
    else if (!subject.group) actions.append(button("expand", `Add this node's neighbours (.expand ${key})`, () => host.run(`.expand ${key}`)));
    actions.append(button("hide", `Take this ${isGroup ? "group" : "node"} out of the view (.hide ${key})`, () => host.run(`.hide ${key}`)));
    // (A grouped drawing's nodes are placed by their groups: no pins.)
    if (!subject.group) {
      pinButton = button("pin", "Hold this node where it is (.pin); dragging a node pins it too", () => host.pin(subject.index));
      actions.append(pinButton);
      pinned(!!subject.pinned);
    }
    if (subject.graph !== null && !isGroup) {
      const here = { key: subject.key, type: subject.keyType, graph: subject.graph };
      if (path.from && path.from.graph === subject.graph && path.from.key !== here.key) {
        const from = path.from;
        actions.append(
          button(`path from ${from.key} to here`, `Add the shortest path from ${from.key} to ${key}, highlighted (.path)`, () => {
            path.from = null;
            host.run(pathCommand(from, here));
          }),
        );
      }
      const start = button("path from here", "Then select another node, and draw the shortest path to it", () => {
        path.from = here;
        start.textContent = "path from here: select the other end";
        start.disabled = true;
        shown.pathFrom = key;
      });
      if (path.from?.key === here.key && path.from.graph === subject.graph) {
        start.textContent = "path from here: select the other end";
        start.disabled = true;
      }
      actions.append(start);
    }
    top.append(actions);
    body.replaceChildren(top, row);
  };

  const showEdge = (subject, mine, started) => {
    title.textContent = `edge ${subject.src.name ?? subject.src.key} → ${subject.dst.name ?? subject.dst.key}`;
    title.title = title.textContent;
    const top = section();
    const ends = el("dl", "inspector-props");
    for (const [name, end] of [
      ["from", subject.src],
      ["to", subject.dst],
    ]) {
      const dd = el("dd");
      const bar = el("span", "inspector-tools");
      bar.append(button("select", `Select node ${end.key}`, () => host.select(end.index)));
      dd.append(el("span", "value", calledOf(end)), bar);
      ends.append(el("dt", null, name), dd);
    }
    top.append(ends);
    const facts = [];
    if (subject.label) facts.push(["label", subject.label]);
    if (subject.row !== null) facts.push(["row", subject.row]);
    if (facts.length || subject.values.length) top.append(properties([...facts, ...subject.values]));
    body.replaceChildren(top, rowSection(subject, mine, started));
  };

  const showNodes = (subject) => {
    const { nodes } = subject;
    title.textContent = `${number(nodes.length)} nodes`;
    title.title = "";
    const top = section();
    top.append(
      properties([
        ["nodes", number(nodes.length)],
        ["edges among them", number(subject.edges)],
        ["keys", nodes.map((n) => n.key).join(", ")],
      ]),
    );
    const actions = el("div", "inspector-actions");
    const keys = nodes.map((n) => (n.id && n.id !== n.key ? n.id : word(n.key))).join(" ");
    actions.append(button("hide", "Take these nodes out of the view", () => host.run(`.hide ${keys}`)));
    if (nodes.length === 2 && subject.graph !== null) {
      const [a, b] = nodes.map((n) => ({ key: n.key, type: n.keyType }));
      actions.append(button("path between", `Add the shortest path from ${a.key} to ${b.key}, highlighted (.path)`, () => host.run(pathCommand(a, b))));
    }
    top.append(actions);

    const where = whereOf(nodes.map((n) => ({ key: n.key, type: n.keyType })));
    const s = section("as SQL");
    const line = el("div", "inspector-copy");
    const code = el("code", "inspector-sql", where);
    const copy = button("copy", "Copy this WHERE clause", async () => {
      try {
        await navigator.clipboard.writeText(where);
        copy.textContent = "copied";
      } catch {
        // No clipboard (an insecure page, a refusal): select it, to copy by hand.
        const range = document.createRange();
        range.selectNodeContents(code);
        const selection = getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
        copy.textContent = "selected";
      }
      setTimeout(() => (copy.textContent = "copy"), 1500);
    });
    line.append(code, copy);
    s.append(line, el("p", "inspector-note", "Keeps these nodes in a query on a table keyed by id."));
    body.replaceChildren(top, s);
    shown.where = where;
    shown.edges = subject.edges;
    shown.count = nodes.length;
  };

  /** Whether the node shown is pinned: its button says what it does now. */
  function pinned(on) {
    if (!pinButton || !shown) return;
    pinButton.textContent = on ? "unpin" : "pin";
    pinButton.setAttribute("aria-pressed", String(on));
    shown.pinned = on;
  }

  /** Show `subject`, replacing what was shown. */
  function show(subject) {
    pinButton = null;
    const mine = ++seq;
    const started = performance.now();
    shown = { kind: subject.kind, index: subject.index ?? null, rows: null, table: null, note: null, sql: null, rowMs: null, engineMs: null };
    if (subject.kind === "node") showNode(subject, mine, started);
    else if (subject.kind === "edge") showEdge(subject, mine, started);
    else showNodes(subject);
    shown.title = title.textContent;
    shown.side = subject.side === "left" ? "left" : "right";
    root.classList.toggle("left", shown.side === "left");
    root.hidden = false;
    host.onShow?.({ kind: shown.kind, title: shown.title });
  }

  function state() {
    if (!shown) return null;
    return { ...shown, text: root.innerText, focused: root.contains(document.activeElement), buttons: Array.from(root.querySelectorAll("button"), (b) => b.textContent) };
  }

  /** Hide the panel. The host's selection is its own affair. */
  function close() {
    seq++;
    const had = root.contains(document.activeElement);
    root.hidden = true;
    shown = null;
    body.replaceChildren();
    if (had) host.onLeave?.();
    host.onClose?.();
  }

  return {
    element: root,
    show,
    close,
    pinned,
    /** Move the focus into the panel, if it is open. Returns whether it did. */
    focus() {
      if (root.hidden) return false;
      root.focus();
      return true;
    },
    /**
     * What is shown, or null: {kind, title, table, rows (each a list of
     * [name, value] pairs; null until they are read), note, sql, rowMs (from
     * show to the row drawn), engineMs (the engine's part of it), indexed
     * (an edge's rows came through the graph's index, not a scan), text
     * (the panel's text), focused, …}.
     */
    state,
  };
}
