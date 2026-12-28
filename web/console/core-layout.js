// How the Console's core (core.js) is laid out: the result has the whole
// window, and everything else lies over it and can be put away.
//
//   left    a column: the query, then the panels opened under it (Data,
//           History). The query collapses to one small line and opens again
//           where it was, with its cursor; its right edge drags it wider.
//   right   what is selected, while something is.
//   clear   one button puts all of it away but itself, and brings it back as
//           it was. What is picked meanwhile still shows.
//
// Keys, anywhere on the page: Mod-E collapses or opens the query, Mod-\\
// clears the view or brings it back.
//
// The graph does not know any of this: it rests in the middle of the window
// (core.css's --graph-clear-*, which never change) and moves only when it is
// moved. A table is for reading, so it alone keeps clear of what is open
// (--table-*). What is open and how wide is kept in the browser.
const $ = (id) => document.getElementById(id);
const KEY = "ursa-console-core";
const MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
const MOD = MAC ? "⌘" : "Ctrl ";
const NARROWEST = 360;
/** The column's width until it is dragged: enough for a line of SQL, and most of the window left to the result. */
const usual = () => Math.round(Math.min(720, Math.max(480, innerWidth * 0.45)));
/** Beside a panel, the least room worth fitting a table in; with less, it goes under. */
const ROOM = 360;
const GAP = 16;

export function createLayout() {
  const body = document.body;
  const result = $("result");
  const phone = matchMedia("(max-width: 760px)");
  const open = { query: !phone.matches, data: false, history: false, dragged: 0 };
  try {
    const was = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    for (const k of Object.keys(open)) if (typeof was[k] === typeof open[k]) open[k] = was[k];
  } catch {}
  const keep = () => {
    try {
      localStorage.setItem(KEY, JSON.stringify(open));
    } catch {}
  };
  const width = () => open.dragged || usual();

  function apply() {
    $("query").dataset.small = String(!open.query);
    $("query-size").setAttribute("aria-expanded", String(open.query));
    $("query-size").title = `${open.query ? "Collapse" : "Open"} the query (${MOD}E)`;
    for (const name of ["data", "history"]) {
      $(name).hidden = !open[name];
      $(`open-${name}`).setAttribute("aria-expanded", String(open[name]));
    }
    size();
    measure();
  }
  function size() {
    $("query").style.setProperty("--width", `${width()}px`);
    $("width").setAttribute("aria-valuenow", String(width()));
  }
  function set(name, on) {
    if (open[name] === on) return;
    const before = name === "query" ? $("query").getBoundingClientRect() : null;
    open[name] = on;
    if (on && name !== "query" && phone.matches) open[name === "data" ? "history" : "data"] = false;
    keep();
    apply();
    if (before?.height) morph(before);
  }
  /** The query goes from the size it had to the one it has. */
  function morph(from) {
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const node = $("query");
    for (const a of node.getAnimations()) a.cancel();
    const to = node.getBoundingClientRect();
    const size = ({ width, height }) => ({ width: `${width}px`, height: `${height}px`, overflow: "hidden" });
    node.animate([size(from), size(to)], { duration: 180, easing: "cubic-bezier(0.2, 0, 0, 1)" });
    for (const part of node.children) part.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: "ease-out" });
  }
  /** Collapse the query, or open it with the keyboard in it. */
  function toggleQuery() {
    if (body.hasAttribute("data-clear")) {
      toggleClear();
      set("query", true);
    } else set("query", !open.query);
    if (open.query) window.ursaConsole.editor?.focus();
    else $("query-line").focus({ preventScroll: true });
  }
  $("query-size").addEventListener("click", toggleQuery);
  $("query-line").addEventListener("click", toggleQuery);
  for (const name of ["data", "history"]) $(`open-${name}`).addEventListener("click", () => set(name, !open[name]));

  // ---------------------------------------------------------------- clear

  function toggleClear() {
    const cleared = !body.hasAttribute("data-clear");
    body.toggleAttribute("data-clear", cleared);
    body.removeAttribute("data-peek");
    const words = cleared ? "Bring everything back" : "Clear the view";
    $("clear").title = `${words} (${MOD}\\)`;
    $("clear").setAttribute("aria-label", words);
    measure();
  }
  $("clear").addEventListener("click", toggleClear);
  $("clear").title += ` (${MOD}\\)`;
  addEventListener(
    "keydown",
    (e) => {
      if (!(MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) || e.altKey || e.shiftKey) return;
      const act = { e: toggleQuery, "\\": toggleClear }[e.key.toLowerCase()];
      if (!act) return;
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) act();
    },
    true,
  );

  // ---------------------------------------------------------------- the column's width

  const widest = () => Math.max(NARROWEST, Math.round(innerWidth * 0.7));
  const widen = (px) => {
    open.dragged = Math.round(Math.min(widest(), Math.max(NARROWEST, px)));
    size();
  };
  $("width").addEventListener("pointerdown", (e) => {
    e.preventDefault();
    const from = e.clientX - $("query").offsetWidth;
    $("width").setPointerCapture(e.pointerId);
    const move = (e) => widen(e.clientX - from);
    $("width").addEventListener("pointermove", move);
    $("width").addEventListener("lostpointercapture", () => ($("width").removeEventListener("pointermove", move), keep()), { once: true });
  });
  $("width").addEventListener("keydown", (e) => {
    const by = { ArrowLeft: -24, ArrowRight: 24 }[e.key];
    if (!by) return;
    e.preventDefault();
    widen(width() + by);
    keep();
  });

  // ---------------------------------------------------------------- where a table goes

  /** Beside what is open at the left where there is room, else under it; and beside the selection. */
  function measure() {
    const shows = (node) => node.offsetHeight > 0;
    const over = [...$("left").children].filter(shows).map((n) => n.getBoundingClientRect());
    const right = Math.max(0, ...over.map((b) => b.right));
    const lowest = Math.max(0, ...over.map((b) => b.bottom));
    const head = document.querySelector(".core-title").offsetHeight ? document.querySelector(".core-head").offsetHeight : 0;
    const now = { left: 0, top: head || GAP, right: 0 };
    // The query's one line leaves a table the window's width.
    const line = over.length === 1 && !open.query;
    if (over.length && !line && !phone.matches && innerWidth - right >= ROOM) now.left = Math.round(right + GAP);
    else if (over.length) now.top = Math.round(Math.min(lowest + 12, innerHeight * 0.6));
    const panel = $("picked").offsetWidth + 2 * GAP;
    if (shows($("picked")) && !phone.matches && innerWidth - now.left - panel >= ROOM) now.right = panel;
    for (const [side, px] of Object.entries(now)) result.style.setProperty(`--table-${side}`, `${px}px`);
    // (The key's height bounds the column.)
    body.style.setProperty("--foot", `${shows($("key")) ? $("key").offsetHeight + 8 : GAP}px`);
  }
  const sizes = new ResizeObserver(measure);
  for (const node of [document.querySelector(".core-head"), $("key"), $("picked"), $("left"), ...$("left").children]) sizes.observe(node);
  addEventListener("resize", () => (size(), measure()));
  phone.addEventListener("change", apply);
  apply();

  return {
    set,
    measure,
    phone: () => phone.matches,
    /** Something was picked: its panel shows, though the view is cleared. */
    peek: () => body.toggleAttribute("data-peek", body.hasAttribute("data-clear")),
  };
}
