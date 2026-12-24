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

/** How many names a canvas of `width` by `height` CSS pixels takes. */
export function budgetOf(width, height) {
  return Math.max(LEAST, Math.min(MOST, Math.round((width * height) / AREA)));
}

/**
 * The names over `canvas` in `stage`. `view()` is the GraphView, `text(i)`
 * node i's name, `marked(i)` "selected", "hovered" or null, and `ready()`
 * whether the nodes are where they will stay.
 */
export function createNames({ stage, canvas, dpr, view, nodes, text, marked, ready }) {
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
      const t = shorten(text(i));
      return t && (Math.ceil(widthOf(t)) + (marked(i) ? CHIP : 0)) * dpr;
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
      const t = shorten(text(node));
      if (slot.text !== t) slot.el.textContent = slot.text = t;
      const mark = marked(node);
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
