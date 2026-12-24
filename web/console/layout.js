// The console's layout (design/console.md §6): three columns, sources and
// catalog | the editor over the results | the inspector over the Record, each
// panel a mount point (`panels.editor` and the rest: the panel's body) for
// the issue that fills it.
//
// - The splitters (role="separator") resize the side columns and share each
//   column between its two panels: drag one, or focus it and use the arrow
//   keys (Shift for bigger steps), Home and End; Enter folds a side column
//   away and back; a double-click puts it back as it was at first.
// - Each panel's title folds it to its header, and the panel beside it takes
//   the room.
// - The header's two buttons show and hide the side columns. Under 1024px
//   they are drawers over the editor, one at a time, that Esc closes.
// - F6 and Shift+F6 move the keyboard from panel to panel, and the skip
//   links to the editor, the results, the sources, the inspector and the
//   status bar, opening a closed column first.
//
// The console has two layouts (URSA-95). The above is the workspace. The log
// (design board H2) puts the same Record, as a log with its composer, beside
// the Results panel as one large canvas, with a rail at the left (Log, Graph,
// Files, Search: log.js); the Sources and Catalog are a drawer there. It is
// the same page, session and panels: only where they stand changes, so what
// is open, drawn or selected stays. The rail's Graph goes to the workspace,
// and the workspace's header has a button for the log; `?layout=log` (or
// `workspace`) opens straight into one. F6 there moves between the rail, the
// log, the composer and the canvas.
//
// The layout, the sizes and what is folded are kept in this browser
// (localStorage).

const KEY = "ursa-console-layout";
const NARROW = matchMedia("(max-width: 1023px)");
const LAYOUTS = ["workspace", "log"];
// At 1440 by 900: an editor of about six lines, and the rest of the height
// for the results (a graph of 440 px); a Record wide enough for its cards.
const DEFAULTS = {
  layout: "workspace",
  left: 240, // px
  right: 360,
  rows: { left: 0.5, main: 0.24, right: 0.36 }, // the first panel's share
  open: { left: true, right: true },
  folded: {},
};
/** What the defaults were: a browser that kept them as they were gets today's. */
const WERE = { left: 272, right: 300, rows: { left: 0.5, main: 0.42, right: 0.5 } };
const WIDTH = { min: 200, max: 560, step: 16, bigStep: 64 };
const SHARE = { min: 0.12, max: 0.88, step: 0.04, bigStep: 0.16 };
/** Each column's panels, top first. */
const COLUMNS = { left: ["sources", "catalog"], main: ["editor", "results"], right: ["inspector", "history"] };

const $ = (id) => document.getElementById(id);

function load() {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null");
    if (saved && typeof saved === "object") {
      for (const side of ["left", "right"]) if (saved[side] === WERE[side]) delete saved[side];
      for (const [column, share] of Object.entries(saved.rows ?? {})) if (share === WERE.rows[column]) delete saved.rows[column];
      return { ...DEFAULTS, ...saved, rows: { ...DEFAULTS.rows, ...saved.rows }, open: { ...DEFAULTS.open, ...saved.open }, folded: { ...saved.folded } };
    }
  } catch {}
  return structuredClone(DEFAULTS);
}

/** The layout the page's address asks for (`?layout=log`), or null. */
function asked() {
  const name = new URLSearchParams(location.search).get("layout");
  return LAYOUTS.includes(name) ? name : null;
}

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));

export function setupLayout() {
  const root = $("console");
  const state = load();
  if (!LAYOUTS.includes(state.layout)) state.layout = DEFAULTS.layout;
  state.layout = asked() ?? state.layout;
  /** Whether the log layout is shown, and who hears it change. */
  const log = () => state.layout === "log";
  const listeners = new Set();
  // On a narrow window (and in the log, for the left column), the drawer that is open ("left", "right" or null).
  let drawer = null;

  const save = () => {
    try {
      localStorage.setItem(KEY, JSON.stringify(state));
    } catch {}
  };
  /** A side column's widest: under half the window, with room for the editor. */
  const maxWidth = () => clamp(Math.min(WIDTH.max, root.clientWidth * 0.4), WIDTH.min, WIDTH.max);
  /** Whether a side column shows: open on a wide window, its drawer on a narrow one. */
  const shown = (side) => (log() ? side === "right" || drawer === side : NARROW.matches ? drawer === side : state.open[side]);

  /**
   * Put the panels where the layout has them, in the order they are read:
   * in the log, the Record's column before the canvas, and the Inspector over
   * the canvas. The canvas itself is never moved: its drawing stays.
   */
  function arrange() {
    const main = $("main");
    const right = $("right");
    if (log() === (main.compareDocumentPosition(right) & Node.DOCUMENT_POSITION_PRECEDING) > 0) return;
    if (log()) {
      root.insertBefore(right, main);
      main.append($("inspector"));
    } else {
      root.querySelector('[data-split="right-width"]').after(right);
      right.prepend($("inspector"));
    }
  }

  function apply() {
    const narrow = NARROW.matches;
    root.dataset.narrow = narrow ? "true" : "false";
    document.documentElement.dataset.layout = state.layout;
    arrange();
    // Regions of the log, for F6; the workspace has its panels.
    if (log()) $("main").tabIndex = -1;
    else $("main").removeAttribute("tabindex");
    $("main").setAttribute("aria-label", log() ? "Canvas" : "Query");
    $("right").setAttribute("aria-label", log() ? "Log" : "Inspector and history");
    $("rail-files").setAttribute("aria-expanded", String(log() && drawer === "left"));
    for (const link of document.querySelectorAll(".skip-links a")) {
      const name = link.getAttribute("href").slice(1);
      link.hidden = log() && ["editor", "inspector"].includes(name);
      if (name === "history") link.textContent = log() ? "Skip to the log" : "Skip to the Record";
      if (name === "results") link.textContent = log() ? "Skip to the canvas" : "Skip to the results";
    }
    for (const side of ["left", "right"]) {
      const column = $(side);
      const visible = shown(side);
      column.hidden = !visible;
      root.style.setProperty(`--${side}-width`, `${clamp(state[side], WIDTH.min, maxWidth())}px`);
      $(`toggle-${side}`).setAttribute("aria-expanded", String(visible));
      const splitter = root.querySelector(`[data-split="${side}-width"]`);
      splitter.hidden = narrow || !visible || log();
      const width = Math.round(clamp(state[side], WIDTH.min, maxWidth()));
      splitter.setAttribute("aria-valuemin", String(WIDTH.min));
      splitter.setAttribute("aria-valuemax", String(Math.round(maxWidth())));
      splitter.setAttribute("aria-valuenow", String(width));
      splitter.setAttribute("aria-valuetext", `${width} pixels wide`);
    }
    root.querySelector(".scrim").hidden = !((narrow || log()) && drawer);
    for (const [column, [first, second]] of Object.entries(COLUMNS)) {
      const share = clamp(state.rows[column], SHARE.min, SHARE.max);
      // In the log, only the drawer's panels fold.
      const folds = !log() || column === "left";
      const a = folds && state.folded[first];
      const b = folds && state.folded[second];
      for (const [name, folded, grow] of [
        [first, a, share],
        [second, b, 1 - share],
      ]) {
        const panel = $(name);
        panel.classList.toggle("folded", Boolean(folded));
        // Both folded: the second keeps the room, its body still folded.
        panel.style.flexGrow = folded ? "0" : a || b || !folds ? "1" : String(grow);
        $(`${name}-title`).setAttribute("aria-expanded", String(!folded));
        $(`${name}-body`).hidden = Boolean(folded);
      }
      const splitter = root.querySelector(`[data-split="${column}"]`);
      splitter.hidden = Boolean(a || b) || !folds;
      const percent = Math.round(share * 100);
      splitter.setAttribute("aria-valuemin", String(Math.round(SHARE.min * 100)));
      splitter.setAttribute("aria-valuemax", String(Math.round(SHARE.max * 100)));
      splitter.setAttribute("aria-valuenow", String(percent));
      splitter.setAttribute("aria-valuetext", `${label(first)} ${percent}%, ${label(second)} ${100 - percent}%`);
    }
  }
  /** Change to `layout` ("workspace" or "log"), and keep it. */
  function setLayout(layout) {
    if (!LAYOUTS.includes(layout) || layout === state.layout) return;
    state.layout = layout;
    drawer = null;
    save();
    // The address no longer says otherwise on a reload.
    if (asked()) {
      const url = new URL(location.href);
      url.searchParams.delete("layout");
      history.replaceState(history.state, "", url);
    }
    apply();
    for (const fn of listeners) fn(layout);
  }

  const label = (name) => $(`${name}-title`).textContent.trim();

  /** Show or hide a side column (a drawer on a narrow window). */
  function toggle(side, open = !shown(side)) {
    if (NARROW.matches || log()) drawer = open ? side : drawer === side ? null : drawer;
    else state.open[side] = open;
    save();
    apply();
  }

  for (const side of ["left", "right"]) {
    $(`toggle-${side}`).addEventListener("click", () => {
      const open = !shown(side);
      toggle(side, open);
      // Into the drawer it opened, where the keyboard can reach it.
      if (open && NARROW.matches) $(COLUMNS[side][0]).focus();
    });
  }
  root.querySelector(".scrim").addEventListener("click", () => {
    drawer = null;
    apply();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && (NARROW.matches || log()) && drawer && !e.defaultPrevented) {
      const side = drawer;
      drawer = null;
      apply();
      (log() ? $("rail-files") : $(`toggle-${side}`)).focus();
    }
    if (e.key === "F6") {
      e.preventDefault();
      cycle(e.shiftKey ? -1 : 1);
    }
  });
  NARROW.addEventListener("change", () => {
    drawer = null;
    apply();
  });
  addEventListener("resize", () => apply());

  // Fold a panel to its header.
  for (const names of Object.values(COLUMNS))
    for (const name of names)
      $(`${name}-title`).addEventListener("click", () => {
        state.folded[name] = !state.folded[name];
        save();
        apply();
      });

  for (const splitter of root.querySelectorAll(".splitter")) resizer(splitter);

  function resizer(splitter) {
    const split = splitter.dataset.split;
    const side = split.endsWith("-width") ? split.slice(0, -"-width".length) : null;
    const set = (value) => {
      if (side) state[side] = clamp(value, WIDTH.min, maxWidth());
      else state.rows[split] = clamp(value, SHARE.min, SHARE.max);
      apply();
    };
    const get = () => (side ? clamp(state[side], WIDTH.min, maxWidth()) : clamp(state.rows[split], SHARE.min, SHARE.max));
    splitter.addEventListener("keydown", (e) => {
      const limits = side ? WIDTH : SHARE;
      const step = e.shiftKey ? limits.bigStep : limits.step;
      // The left column grows to the right; the right one to the left; a
      // column's first panel downwards.
      const grow = side === "right" ? ["ArrowLeft"] : side ? ["ArrowRight"] : ["ArrowDown"];
      const shrink = side === "right" ? ["ArrowRight"] : side ? ["ArrowLeft"] : ["ArrowUp"];
      if (grow.includes(e.key)) set(get() + step);
      else if (shrink.includes(e.key)) set(get() - step);
      else if (e.key === "Home") set(side ? WIDTH.min : SHARE.min);
      else if (e.key === "End") set(side ? maxWidth() : SHARE.max);
      else if (e.key === "Enter" && side) {
        toggle(side, false);
        $(`toggle-${side}`).focus();
      } else return;
      e.preventDefault();
      save();
    });
    splitter.addEventListener("dblclick", () => {
      set(side ? DEFAULTS[side] : DEFAULTS.rows[split]);
      save();
    });
    splitter.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      splitter.setPointerCapture(e.pointerId);
      splitter.classList.add("dragging");
      document.body.classList.add(side ? "resizing-columns" : "resizing-rows");
      const column = side ? null : splitter.parentElement;
      const move = (m) => {
        const box = (column ?? root).getBoundingClientRect();
        if (side === "left") set(m.clientX - box.left);
        else if (side === "right") set(box.right - m.clientX);
        else set((m.clientY - box.top) / box.height);
      };
      const up = () => {
        splitter.releasePointerCapture(e.pointerId);
        splitter.classList.remove("dragging");
        document.body.classList.remove("resizing-columns", "resizing-rows");
        splitter.removeEventListener("pointermove", move);
        save();
      };
      splitter.addEventListener("pointermove", move);
      splitter.addEventListener("pointerup", up, { once: true });
      splitter.addEventListener("pointercancel", up, { once: true });
    });
  }

  /** Bring `name`'s panel into view: its column shown, the panel unfolded. */
  function reveal(name) {
    if (log() && !["sources", "catalog"].includes(name)) return;
    const side = Object.entries(COLUMNS).find(([, names]) => names.includes(name))?.[0];
    if (side && side !== "main" && !shown(side)) toggle(side, true);
    if (state.folded[name]) {
      state.folded[name] = false;
      save();
      apply();
    }
  }

  /** F6: the next panel shown (or the status bar), from the one with the keyboard. */
  function cycle(direction) {
    if (log()) return cycleLog(direction);
    const order = [...COLUMNS.left, ...COLUMNS.main, ...COLUMNS.right, "status"].filter((name) => $(name).offsetParent !== null);
    const at = order.findIndex((name) => $(name).contains(document.activeElement));
    const next = order[(at + direction + order.length) % order.length] ?? order[0];
    $(next).focus();
  }

  /** F6 in the log: the rail, the open drawer, the log, the composer and the canvas. */
  function cycleLog(direction) {
    const composer = document.querySelector("#history .hx-input");
    const stops = [$("rail"), drawer && $(COLUMNS.left[0]), $("history"), composer, $("main")].filter(Boolean);
    const active = document.activeElement;
    const at = composer?.closest("form").contains(active) ? stops.indexOf(composer) : drawer && $("left").contains(active) ? 1 : stops.findIndex((stop) => stop.contains(active));
    stops[at < 0 ? (direction > 0 ? 0 : stops.length - 1) : (at + direction + stops.length) % stops.length].focus();
  }

  for (const link of document.querySelectorAll(".skip-links a")) {
    link.addEventListener("click", (e) => {
      const name = link.getAttribute("href").slice(1);
      e.preventDefault();
      reveal(name);
      (log() && name === "results" ? $("main") : $(name)).focus();
    });
  }

  apply();
  save();

  return {
    /** The layout shown: "workspace" or "log". */
    layout: () => state.layout,
    setLayout,
    /** Hear the layout change, fn(layout); returns how to stop. */
    onLayout: (fn) => (listeners.add(fn), () => listeners.delete(fn)),
    /** Whether the left column (the Files drawer, in the log) is shown. */
    shown,
    /** Each panel's mount point: its body, where its issue puts its UI. */
    panels: Object.fromEntries(Object.values(COLUMNS).flat().map((name) => [name, $(`${name}-body`)])),
    reveal,
    toggle,
    state: () => structuredClone({ ...state, drawer, narrow: NARROW.matches }),
  };
}
