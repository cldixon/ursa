// The nodes' names over the graph view (URSA-26).
//
// ursa-viz chooses which nodes are named and where (GraphView.labels: the
// hovered and the selected, then the largest, within a budget and never one
// over another); this measures the text and keeps an element for each name.
// They are elements over the canvas and not drawn in it: the browser has the
// page's font, its shaping and its theme already, and a hundred or so of them
// moved by a transform cost a frame little (ursa-viz/README.md).
//
// On a graph of up to CHOOSE_MOVING nodes the choice is made again each frame.
// On a larger one, while the view moves, the names there are follow their
// nodes, and the choice is made again once it has rested for REST_MS, in a
// task of its own.

/** The most nodes whose names are chosen again every frame. */
const CHOOSE_MOVING = 5000;
/** How long the view rests before a larger graph's names are chosen, in ms. */
const REST_MS = 80;
/** A name for each of this many square CSS pixels of canvas, within the bounds. */
const AREA = 7000;
const LEAST = 40;
const MOST = 150;
/** A label's height and its distance from the disc, in CSS pixels. */
const HEIGHT = 16;
const GAP = 3;
/** What the selected and the hovered node's label adds to its text's width. */
const CHIP = 12;
/** The longest name, in characters; the tooltip and the inspector have all of it. */
const LONGEST = 28;

/** `text` in at most LONGEST characters. */
export function shorten(text) {
  const line = text.replace(/\s+/g, " ").trim();
  const chars = [...line];
  return chars.length > LONGEST ? `${chars.slice(0, LONGEST - 1).join("").trimEnd()}…` : line;
}

/** Names are trimmed (plainNames) on drawings of up to this many nodes, where this share of them are longer than LONG. */
const TRIM_NODES = 20_000;
const TRIM_SHARE = 0.25;
const LONG = 20;
/** A last word this share of the names have, and at least so many of them, tells none apart. */
const COMMON_SHARE = 0.1;
const COMMON_LEAST = 3;

/**
 * What the canvas calls the nodes `name(i)` names, `n` of them. Long names
 * mostly end alike, and the end is what a label has no room for: "Denver
 * International Airport" is "Denver" among airports. So where many names are
 * long, the last words that many of them share are left off, unless two
 * nodes would then have one name. The tooltip, the header and the inspector
 * have the whole name. Returns a function of the node; null for no name.
 */
export function plainNames(n, name) {
  if (n > TRIM_NODES) return name;
  const all = [];
  for (let i = 0; i < n; i++) {
    const text = name(i);
    if (text) all.push(text);
  }
  if (all.filter((t) => t.length > LONG).length < TRIM_SHARE * all.length) return name;
  const words = (t) => t.trim().split(/\s+/);
  // The last word, if the rest is a name without it: not the AK of "Nome, AK".
  const end = (w) => (w.length > 1 && /[\p{L}\p{N}.)'’]$/u.test(w.at(-2)) ? w.at(-1) : null);
  const least = Math.max(COMMON_LEAST, COMMON_SHARE * all.length);
  // The words common at the end, then at the end of what is left, and so on:
  // "Airport", then "International", "Regional" and "Municipal".
  const rounds = [];
  let left = all.map(words);
  while (rounds.length < 4) {
    const ends = new Map();
    for (const w of left) if (end(w)) ends.set(end(w), (ends.get(end(w)) ?? 0) + 1);
    const common = new Set([...ends].filter(([, k]) => k >= least).map(([w]) => w));
    if (!common.size) break;
    rounds.push(common);
    left = left.map((w) => (common.has(end(w)) ? w.slice(0, -1) : w));
  }
  if (!rounds.length) return name;
  const trim = (text) => {
    let w = words(text);
    for (const common of rounds) if (common.has(end(w))) w = w.slice(0, -1);
    return w.join(" ");
  };
  const times = new Map();
  for (const text of all) times.set(trim(text), (times.get(trim(text)) ?? 0) + 1);
  return (i) => {
    const text = name(i);
    if (!text) return text;
    const short = trim(text);
    return times.get(short) > 1 ? text : short;
  };
}

/** A label for a box of nodes goes beside it when the box is no larger than this, in CSS pixels. */
const COMPACT = 180;

/**
 * Where a label of `width` by `height` goes beside `box` ({left, top, right,
 * bottom}: the nodes it is of), on a canvas `w` by `h` whose first `top` and
 * last `bottom` pixels are taken: {x, y}, or null where no place beside the
 * box says which nodes are meant (they are far apart, or out of view), and
 * the label belongs in the legend. All in CSS pixels.
 */
export function besideBox(box, { width, height }, { w, h, top = 0, bottom = 0 }) {
  if (box.right - box.left > COMPACT || box.bottom - box.top > COMPACT) return null;
  const [x, y] = [(box.left + box.right) / 2, (box.top + box.bottom) / 2];
  if (x < 0 || x > w || y < top || y > h - bottom) return null;
  const places = [
    [box.right + 8, box.top - 2],
    [box.left - 8 - width, box.top - 2],
    [x - width / 2, box.top - 6 - height],
    [x - width / 2, box.bottom + 6],
  ];
  const fits = ([px, py]) => px >= 6 && px + width <= w - 6 && py >= top + 6 && py + height <= h - bottom - 6;
  const at = places.find(fits);
  return at ? { x: at[0], y: at[1] } : null;
}

/** How many names a canvas of `width` by `height` CSS pixels takes. */
export function budgetOf(width, height) {
  return Math.max(LEAST, Math.min(MOST, Math.round((width * height) / AREA)));
}

/**
 * The names over `canvas` in `stage`. `view()` is the GraphView, `text(i)`
 * node i's label (shorten()ed), `marked(i)` "selected", "hovered", "fresh" (the last step
 * added it) or null, `theirs()` whether another client's step did, and `ready()`
 * whether the nodes are where they will stay.
 */
export function createNames({ stage, canvas, dpr, view, nodes, text, marked, theirs = () => false, ready }) {
  const layer = document.createElement("div");
  layer.className = "graph-names";
  layer.setAttribute("aria-hidden", "true");
  canvas.after(layer);
  const pen = document.createElement("canvas").getContext("2d");
  const font = () => {
    const css = getComputedStyle(layer);
    return `${css.fontWeight} ${css.fontSize} ${css.fontFamily}`;
  };
  pen.font = font();
  // Text -> its width in CSS pixels.
  let widths = new Map();
  const widthOf = (t) => {
    let w = widths.get(t);
    if (w === undefined) {
      if (widths.size > 20000) widths = new Map();
      widths.set(t, (w = pen.measureText(t).width));
    }
    return w;
  };
  // Elements, and what each says: {el, node, dx, dy, text, mark}, dx and dy
  // from the node's centre in canvas pixels.
  const pool = [];
  const chip = (mark) => mark === "selected" || mark === "hovered";
  let count = 0;
  let timer = 0;

  const put = (slot, x, y) => {
    // Whole device pixels: text between them is blurred.
    const at = `translate(${Math.round(x) / dpr}px, ${Math.round(y) / dpr}px)`;
    if (slot.at !== at) slot.el.style.transform = slot.at = at;
  };
  const choose = () => {
    clearTimeout(timer);
    timer = 0;
    const v = view();
    const wide = (i) => {
      const t = text(i);
      return t && (Math.ceil(widthOf(t)) + (chip(marked(i)) ? CHIP : 0)) * dpr;
    };
    const found = v.labels(budgetOf(canvas.clientWidth, canvas.clientHeight), HEIGHT * dpr, GAP * dpr, wide);
    count = found.length / 4;
    while (pool.length < count) {
      const el = document.createElement("div");
      el.className = "graph-name";
      el.hidden = true;
      layer.append(el);
      pool.push({ el, node: -1, dx: 0, dy: 0, text: "", mark: null, at: "" });
    }
    for (let k = 0; k < pool.length; k++) {
      const slot = pool[k];
      const shown = k < count;
      if (slot.el.hidden === shown) slot.el.hidden = !shown;
      if (!shown) continue;
      const [node, x, y] = found.subarray(4 * k, 4 * k + 3);
      const t = text(node);
      if (slot.text !== t) slot.el.textContent = slot.text = t;
      const said = marked(node);
      const mark = said === "fresh" && theirs() ? "fresh theirs" : said;
      if (slot.mark !== mark) {
        slot.mark = mark;
        slot.el.className = mark ? `graph-name ${mark}` : "graph-name";
      }
      const [cx, cy] = v.nodePixel(node);
      Object.assign(slot, { node, dx: x - cx, dy: y - cy });
      put(slot, x, y);
    }
  };
  // The names there are, moved with their nodes.
  const follow = () => {
    const v = view();
    for (const slot of pool.slice(0, count)) {
      const [x, y] = v.nodePixel(slot.node);
      put(slot, x + slot.dx, y + slot.dy);
    }
  };
  const clear = () => {
    clearTimeout(timer);
    timer = 0;
    count = 0;
    for (const { el } of pool) el.hidden = true;
  };

  return {
    /** After a frame; `moving` is whether the camera or the nodes are. */
    frame(moving) {
      if (!ready()) return clear();
      if (nodes() <= CHOOSE_MOVING) return choose();
      // Never in the frame itself, which a click waits for.
      follow();
      clearTimeout(timer);
      timer = setTimeout(() => ready() && choose(), moving ? REST_MS : 0);
    },
    /** The nodes have other indexes or names (a delta): nothing is kept. */
    clear,
    /** The font has come, or changed: measure again. */
    measure() {
      pen.font = font();
      widths = new Map();
    },
    /** For tests: each name shown, {node, text, mark, x, y, width, height} in CSS pixels. */
    shown: () => pool.slice(0, count).map(({ el, node, text: t, mark }) => {
      const [a, b] = [el.getBoundingClientRect(), stage.getBoundingClientRect()];
      return { node, text: t, mark, x: a.left - b.left, y: a.top - b.top, width: a.width, height: a.height };
    }),
    remove() {
      clear();
      layer.remove();
    },
  };
}
