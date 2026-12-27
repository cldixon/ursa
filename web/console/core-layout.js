// How the Console's core (core.js) is laid out: the result has the whole
// window, and everything else lies over it and can be put away.
//
//   left    a column: the query, then the panels opened under it (Data,
//           History). The query minimizes to one line, and its right edge
//           drags the column wider.
//   right   what is selected, while something is.
//   clear   one button puts all of it away but itself, and brings it back as
//           it was. What is picked meanwhile still shows.
//
// What is open and how wide is kept in the browser. How much of the window
// is covered goes to the drawing and the table as `--graph-clear-*`
// (graph.js's hostInset), so that both use what is clear.
const $ = (id) => document.getElementById(id);
const KEY = "ursa-console-core";
const [NARROWEST, WIDTH] = [360, 480];
/** Beside a panel, the least room worth fitting a result in; with less, it goes under. */
const ROOM = 360;
const GAP = 16;

export function createLayout({ pane }) {
  const body = document.body;
  const result = $("result");
  const phone = matchMedia("(max-width: 760px)");
  const open = { query: !phone.matches, data: false, history: false, width: WIDTH };
  try {
    const was = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    for (const k of Object.keys(open)) if (typeof was[k] === typeof open[k]) open[k] = was[k];
  } catch {}
  const keep = () => {
    try {
      localStorage.setItem(KEY, JSON.stringify(open));
    } catch {}
  };
  /** Whether the drawing makes room for the selection's panel, which it does only where that covers what was picked. */
  let aside = false;

  function apply() {
    $("query").dataset.small = String(!open.query);
    $("query-size").setAttribute("aria-expanded", String(open.query));
    $("query-size").title = open.query ? "Minimize the query" : "Open the query";
    for (const name of ["data", "history"]) {
      $(name).hidden = !open[name];
      $(`open-${name}`).setAttribute("aria-expanded", String(open[name]));
    }
    $("left").style.setProperty("--width", `${open.width}px`);
    $("width").setAttribute("aria-valuenow", String(open.width));
    measure();
  }
  function set(name, on) {
    open[name] = on;
    if (on && name !== "query" && phone.matches) open[name === "data" ? "history" : "data"] = false;
    keep();
    apply();
  }
  $("query-size").addEventListener("click", () => set("query", !open.query));
  $("query-line").addEventListener("click", () => {
    set("query", true);
    window.ursaConsole.editor?.focus();
  });
  for (const name of ["data", "history"]) $(`open-${name}`).addEventListener("click", () => set(name, !open[name]));

  // ---------------------------------------------------------------- clear

  $("clear").addEventListener("click", () => {
    const cleared = !body.hasAttribute("data-clear");
    body.toggleAttribute("data-clear", cleared);
    body.removeAttribute("data-peek");
    const words = cleared ? "Bring everything back" : "Clear the view";
    $("clear").title = words;
    $("clear").setAttribute("aria-label", words);
    measure();
  });

  // ---------------------------------------------------------------- the column's width

  const widest = () => Math.max(NARROWEST, Math.round(innerWidth * 0.7));
  const widen = (px) => {
    open.width = Math.round(Math.min(widest(), Math.max(NARROWEST, px)));
    $("left").style.setProperty("--width", `${open.width}px`);
    $("width").setAttribute("aria-valuenow", String(open.width));
  };
  $("width").addEventListener("pointerdown", (e) => {
    e.preventDefault();
    const from = e.clientX - $("left").offsetWidth;
    $("width").setPointerCapture(e.pointerId);
    const move = (e) => widen(e.clientX - from);
    $("width").addEventListener("pointermove", move);
    $("width").addEventListener("lostpointercapture", () => ($("width").removeEventListener("pointermove", move), keep()), { once: true });
  });
  $("width").addEventListener("keydown", (e) => {
    const by = { ArrowLeft: -24, ArrowRight: 24 }[e.key];
    if (!by) return;
    e.preventDefault();
    widen(open.width + by);
    keep();
  });

  // ---------------------------------------------------------------- what is clear

  let told = "";
  function measure() {
    const shows = (node) => node.offsetHeight > 0;
    const column = $("left").getBoundingClientRect();
    const over = [...$("left").children].filter(shows);
    const lowest = Math.max(0, ...over.map((n) => n.getBoundingClientRect().bottom));
    const head = document.querySelector(".core-title").offsetHeight ? document.querySelector(".core-head").offsetHeight : 0;
    const now = { left: 0, top: head || GAP, right: 0, bottom: shows($("key")) ? $("key").offsetHeight + 8 : GAP };
    // One line of query leaves the window's width; more of the column is worth going beside.
    const line = over.length === 1 && !open.query;
    if (over.length && !line && !phone.matches && innerWidth - column.right >= ROOM) now.left = Math.round(column.right + GAP);
    else if (over.length) now.top = Math.round(Math.min(lowest + 12, innerHeight * 0.6));
    const panel = shows($("picked")) && !phone.matches && innerWidth - now.left - $("picked").offsetWidth - 2 * GAP >= ROOM ? $("picked").offsetWidth + 2 * GAP : 0;
    if (aside) now.right = panel;
    const words = JSON.stringify([now, panel]);
    if (words !== told) tell(now, panel);
    told = words;
    // (A drawing behind the table has no size to be fitted to: it hears when it is shown.)
    if (shows($("graph"))) pane.clearChanged();
  }
  function tell(now, panel) {
    for (const [side, px] of Object.entries(now)) result.style.setProperty(`--graph-clear-${side}`, `${px}px`);
    result.style.setProperty("--table-right", `${panel}px`);
    // (The key's height bounds the column.)
    body.style.setProperty("--foot", `${now.bottom}px`);
  }
  const sizes = new ResizeObserver(measure);
  for (const node of [document.querySelector(".core-head"), $("key"), $("picked"), $("left"), ...$("left").children]) sizes.observe(node);
  addEventListener("resize", measure);
  phone.addEventListener("change", apply);
  apply();

  return {
    set,
    measure,
    phone: () => phone.matches,
    /** Something was picked: its panel shows, though the view is cleared. */
    peek: () => body.toggleAttribute("data-peek", body.hasAttribute("data-clear")),
    /** The selection's panel has changed; `at` is where what was picked is drawn ({x, y}), or null. */
    pickedAt(at) {
      const box = $("picked").getBoundingClientRect();
      if (!box.width) aside = false;
      else if (at && at.x > box.left - 24 && at.y < box.bottom + 24) aside = true;
      measure();
    },
  };
}
