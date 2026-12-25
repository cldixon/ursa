// Query parameters: a statement with a knob to turn (URSA-166; presenter
// script: usecases/airlines/console-demo/README.md). Comments at its head
// declare them, `$name` in it is where their values go, and each gets a
// control where the result shows (the log's canvas head, or the workspace's
// tab):
//
//   -- @title Where America flies
//   -- @param month slider FROM (SELECT DISTINCT month FROM routes_monthly ORDER BY month)
//   -- @param measure toggle passengers|freight
//   .graph SELECT src, dst, $measure FROM routes_monthly WHERE month = $month SIZE BY $measure
//
//   -- @param NAME slider|toggle [= FIRST] CHOICES
//
// - CHOICES are written out (`passengers|freight`, `'AA'|'DL'`, `1|5|10`), or
//   the first column of a query, `FROM (query)`, asked once.
// - A choice written out goes in as it is written, so `passengers` can be a
//   column's name and `'AA'` is a string; a queried one goes in as a literal
//   (a number bare, anything else quoted). `$name` may end a longer name:
//   `season_$measure` is `season_freight`. In a string or a comment it is
//   left alone, as is a `$name` no line declares.
// - `@title` names what is drawn, with or without parameters.
// - FIRST is the choice it starts at, as its label reads; else the first.
// - The page puts the values in: the engine, the Record and Copy as SQL see
//   plain SQL, which runs anywhere. A `.graph` may be written over several
//   lines here, and is sent as the one line the shell takes.
//
// parseParams, filled and holdPlaces have no DOM in them
// (tests/params.test.ts). mountParams makes the controls: a range input and a
// group of radio buttons, each with its label, so the keyboard is the
// browser's own. They call `change` once they have rested for SETTLE_MS, and
// never while the last change is still being drawn: a slider dragged over
// twelve months asks for one, where it stops.

/** How long a control rests before its value is asked for. */
export const SETTLE_MS = 250;
/** The most choices each control has. */
const MOST = { slider: 1000, toggle: 6 };
const USAGE = "write -- @param NAME slider FROM (SELECT …), or -- @param NAME toggle this|that";

const HEAD = /^\s*--\s*@(param|title)\b[ \t]*(.*)$/;

const fail = (message) => {
  throw new Error(message);
};

/**
 * `text` cut into its code, strings and comments: [{kind, text}], where kind
 * is "code", "string" (quoted names too) or "comment".
 */
function pieces(text) {
  const token = /--[^\n]*|\/\*[\s\S]*?(?:\*\/|$)|'(?:[^']|'')*(?:'|$)|"(?:[^"]|"")*(?:"|$)/g;
  const out = [];
  let at = 0;
  for (const m of text.matchAll(token)) {
    if (m.index > at) out.push({ kind: "code", text: text.slice(at, m.index) });
    out.push({ kind: /^(--|\/\*)/.test(m[0]) ? "comment" : "string", text: m[0] });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push({ kind: "code", text: text.slice(at) });
  return out;
}

/** A choice as written, and as a person reads it: `'AA'` is AA. */
const written = (sql) => ({ sql, label: /^'[\s\S]*'$/.test(sql) ? sql.slice(1, -1).replaceAll("''", "'") : sql });
/** A queried value (as text, or null) as a choice. */
const queried = (value, numeric) => (numeric ? { sql: String(value), label: String(value) } : { sql: `'${String(value).replaceAll("'", "''")}'`, label: String(value) });

/**
 * A statement with parameters, read: {title, params, body}, or null for one
 * with none and no title (one with only a title has no `params`). Each of `params` is {name, control, from, choices, first}: a
 * query's choices are null until loadChoices(). Throws what is wrong with a
 * declaration.
 */
export function parseParams(text) {
  const params = [];
  let title = null;
  const lines = String(text).split("\n");
  let i = 0;
  for (; i < lines.length; i++) {
    const head = lines[i].match(HEAD);
    if (!head) {
      // Other comments may stand between them.
      if (/^\s*(--.*)?$/.test(lines[i])) continue;
      break;
    }
    const rest = head[2].trim();
    if (head[1] === "title") {
      title = rest || null;
      continue;
    }
    const m = rest.match(/^\$?([A-Za-z_]\w*)\s+(\w+)\s*(?:=\s*('(?:[^']|'')*'|[^\s|]+)\s+)?([\s\S]*)$/) ?? fail(`@param ${rest}: ${USAGE}`);
    const [, name, control, first, choices] = m;
    if (!(control in MOST)) fail(`@param ${name}: '${control}' is not a control; ${USAGE}`);
    if (params.some((p) => p.name === name)) fail(`@param ${name} is declared twice`);
    const from = choices.match(/^FROM\s*\(([\s\S]*)\)\s*;?$/i)?.[1].trim() ?? null;
    const list = from === null ? pieces(choices).reduce((all, p) => {
      // (A | in a string is the string's.)
      const parts = p.kind === "code" ? p.text.split("|") : [p.text];
      all[all.length - 1] += parts[0];
      return all.concat(parts.slice(1));
    }, [""]).map((s) => s.trim()).filter(Boolean) : null;
    if (from === "" || (list && list.length < 2)) fail(`@param ${name} has nothing to choose from: ${USAGE}`);
    const p = { name, control, from, first: first ? written(first).label : null, choices: null };
    if (list) limit(p, list.map(written));
    params.push(p);
  }
  if (!params.length && title === null) return null;
  const body = lines.slice(i).join("\n").trim().replace(/;\s*$/, "");
  if (!body) fail(`there is no statement under the ${params.length ? "@param" : "@title"} line${params.length > 1 ? "s" : ""}`);
  for (const p of params) if (!uses(body, p.name)) fail(`$${p.name} is declared, and the statement does not use it`);
  return { title, params, body };
}

function limit(p, choices) {
  if (!choices.length) fail(`@param ${p.name}: its query gave no rows to choose from`);
  if (choices.length > MOST[p.control]) fail(`@param ${p.name}: ${choices.length} choices are too many for a ${p.control} (at most ${MOST[p.control]})`);
  p.choices = choices;
}

const slot = (name) => new RegExp(`\\$${name}(?!\\w)`, "g");
const uses = (body, name) => pieces(body).some((p) => p.kind === "code" && slot(name).test(p.text));

/**
 * The queried choices of `template`, asked of `query(sql)`: {values (of its
 * first column, as text or null), numeric}. NULLs are left out.
 */
export async function loadChoices(template, query) {
  for (const p of template.params) {
    if (p.choices) continue;
    const { values, numeric } = await query(p.from);
    limit(p, [...new Set(values.filter((v) => v != null).map(String))].map((v) => queried(v, numeric)));
  }
  return template;
}

/** Where each parameter starts: {name: its choice's index}. */
export function firstValues({ params }) {
  return Object.fromEntries(
    params.map((p) => {
      const at = p.first === null ? 0 : p.choices.findIndex((c) => c.label === p.first);
      return [p.name, at < 0 ? fail(`@param ${p.name}: ${p.first} is not one of its choices`) : at];
    }),
  );
}

/** `template`'s statement with `values` ({name: index}) put in: plain SQL, or one `.graph` line. */
export function filled({ params, body }, values) {
  const command = body.startsWith(".");
  let out = "";
  for (const p of pieces(body)) {
    if (p.kind === "comment") out += !command ? p.text : / $/.test(out) ? "" : " ";
    else if (p.kind === "string") out += p.text;
    else {
      const code = params.reduce((t, { name, choices }) => t.replace(slot(name), () => choices[values[name]].sql), p.text);
      out += command ? code.replace(/\s+/g, " ").slice(/ $/.test(out) && /^\s/.test(code) ? 1 : 0) : code;
    }
  }
  return out.trim();
}

/** The values in words: "month 2026-01, measure freight". */
export const valuesText = ({ params }, values) => params.map((p) => `${p.name} ${p.choices[values[p.name]].label}`).join(", ");

/**
 * Where the nodes of a new drawing go so that the map holds still: `places`
 * (id → [x, y]) for those it knows; one it does not, beside its neighbours
 * that it does. `graph` is {n, src, dst, ids: {get(i)}} (graph-data.js's
 * drawingOf). Every x, then every y; null where fewer than half are known: a
 * drawing that is another graph is laid out afresh.
 */
export function holdPlaces(graph, places) {
  const { n, src, dst, ids } = graph;
  const xy = new Float32Array(2 * n);
  const known = new Uint8Array(n);
  let held = 0;
  for (let i = 0; i < n; i++) {
    const at = places.get(String(ids.get(i)));
    if (!at) continue;
    [xy[i], xy[n + i]] = at;
    known[i] = 1;
    held++;
  }
  if (!held || held * 2 < n) return null;
  if (held === n) return xy;
  // How far apart things are here: the spread, over the nodes in a row of it.
  let [left, right, top, bottom] = [Infinity, -Infinity, Infinity, -Infinity];
  for (let i = 0; i < n; i++) {
    if (!known[i]) continue;
    left = Math.min(left, xy[i]);
    right = Math.max(right, xy[i]);
    top = Math.min(top, xy[n + i]);
    bottom = Math.max(bottom, xy[n + i]);
  }
  const gap = Math.max(right - left, bottom - top, 1e-3) / Math.max(4, 2 * Math.sqrt(n));
  // Outwards from the known ones, a ring of neighbours at a time.
  for (let left_ = n - held; left_ > 0; ) {
    const sum = new Map();
    const add = (i, by) => {
      if (known[i] || !known[by]) return;
      const s = sum.get(i) ?? [0, 0, 0];
      sum.set(i, [s[0] + xy[by], s[1] + xy[n + by], s[2] + 1]);
    };
    for (let e = 0; e < src.length; e++) {
      add(src[e], dst[e]);
      add(dst[e], src[e]);
    }
    if (!sum.size) {
      // Tied to nothing placed: in a row under the drawing.
      let k = 0;
      for (let i = 0; i < n; i++) if (!known[i]) [xy[i], xy[n + i]] = [left + gap * k++, top - 2 * gap];
      break;
    }
    for (const [i, [x, y, c]] of sum) {
      // Its own direction, the same each time.
      const turn = i * 2.399963;
      xy[i] = x / c + gap * Math.cos(turn);
      xy[n + i] = y / c + gap * Math.sin(turn);
      known[i] = 1;
    }
    left_ -= sum.size;
  }
  return xy;
}

/**
 * The controls of `template` at `values`: {element, values(), set(values),
 * failed()}. `change(values)` is called once they rest, and awaited before
 * it is called again; if it resolves to false, the controls go back to what
 * is drawn.
 */
export function mountParams(template, values, change) {
  values = { ...values };
  let drawn = { ...values };
  const element = document.createElement("div");
  element.className = "params";
  element.setAttribute("role", "group");
  element.setAttribute("aria-label", "Parameters");
  const id = `params-${++mountParams.made}`;
  const shows = [];
  let timer = 0;
  let running = null;
  const same = (a, b) => template.params.every((p) => a[p.name] === b[p.name]);

  function changed() {
    show();
    clearTimeout(timer);
    timer = setTimeout(settle, SETTLE_MS);
    element.dataset.state = "waiting";
  }
  async function settle() {
    // The one being drawn first; then only where the controls are by then.
    if (running) return;
    if (same(values, drawn)) return void (element.dataset.state = "drawn");
    const wanted = { ...values };
    element.dataset.state = "drawing";
    running = change(wanted);
    const ok = await running.catch(() => false);
    running = null;
    if (ok !== false) drawn = wanted;
    else if (same(values, wanted)) values = { ...drawn };
    show();
    if (same(values, drawn)) element.dataset.state = "drawn";
    else settle();
  }
  const show = () => shows.forEach((fn) => fn());

  for (const p of template.params) {
    const label = (c) => c.label;
    if (p.control === "slider") {
      const row = document.createElement("label");
      row.className = "params-slider";
      const name = Object.assign(document.createElement("span"), { className: "params-name", textContent: p.name });
      const input = Object.assign(document.createElement("input"), { type: "range", min: "0", max: String(p.choices.length - 1), step: "1", id: `${id}-${p.name}` });
      input.dataset.param = p.name;
      const value = Object.assign(document.createElement("output"), { className: "params-value" });
      value.htmlFor = input.id;
      // As wide as its longest value: the head does not shift as it moves.
      value.style.minWidth = `${Math.max(...p.choices.map((c) => c.label.length))}ch`;
      // (An output is live by itself; the slider's own value is what is said.)
      value.setAttribute("aria-live", "off");
      input.addEventListener("input", () => {
        values[p.name] = Number(input.value);
        changed();
      });
      shows.push(() => {
        input.value = String(values[p.name]);
        input.style.setProperty("--at", String(values[p.name] / Math.max(1, p.choices.length - 1)));
        value.textContent = label(p.choices[values[p.name]]);
        input.setAttribute("aria-valuetext", value.textContent);
      });
      row.append(name, input, value);
      element.append(row);
    } else {
      const group = document.createElement("div");
      group.className = "params-toggle";
      group.setAttribute("role", "radiogroup");
      group.setAttribute("aria-label", p.name);
      const inputs = p.choices.map((c, i) => {
        const option = document.createElement("label");
        const input = Object.assign(document.createElement("input"), { type: "radio", name: `${id}-${p.name}`, value: String(i) });
        input.dataset.param = p.name;
        input.addEventListener("change", () => {
          values[p.name] = i;
          changed();
        });
        option.append(input, Object.assign(document.createElement("span"), { textContent: label(c) }));
        group.append(option);
        return input;
      });
      shows.push(() => inputs.forEach((input, i) => (input.checked = i === values[p.name])));
      element.append(group);
    }
  }
  show();
  element.dataset.state = "drawn";
  return {
    element,
    template,
    /** The values of the controls now. */
    values: () => ({ ...values }),
    /** Move them, as a hand does; the drawing follows. */
    set(next) {
      values = { ...values, ...next };
      show();
      clearTimeout(timer);
      return settle();
    },
  };
}
mountParams.made = 0;

/**
 * Hold a picture of the drawing in `stage` over `host` (positioned) while it
 * is drawn again; resolves to what fades it out. `frame(fn)` calls fn just
 * after the canvas's next frame, when its pixels can be read.
 */
export async function holdPicture(stage, host, frame) {
  const canvas = stage.querySelector("canvas");
  const still = document.createElement("div");
  still.className = "params-still";
  still.setAttribute("aria-hidden", "true");
  const copy = document.createElement("canvas");
  [copy.width, copy.height] = [canvas.width, canvas.height];
  const taken = await new Promise((done) => {
    const late = setTimeout(() => done(false), 400);
    frame(() => {
      clearTimeout(late);
      copy.getContext("2d").drawImage(canvas, 0, 0);
      done(true);
    });
  });
  if (!taken) return () => {};
  // The nodes' names are elements over the canvas (graph-labels.js).
  still.append(copy, ...[...stage.querySelectorAll(":scope > .graph-names")].map((names) => names.cloneNode(true)));
  const [at, to] = [stage.getBoundingClientRect(), host.getBoundingClientRect()];
  Object.assign(still.style, { left: `${at.left - to.left}px`, top: `${at.top - to.top}px`, width: `${at.width}px`, height: `${at.height}px` });
  host.append(still);
  let lifted = false;
  return () => {
    if (lifted) return;
    lifted = true;
    still.classList.add("lifting");
    setTimeout(() => still.remove(), 260);
  };
}
