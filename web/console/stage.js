// The stage layout's own parts (design/console.md §6, "The stage"): the graph
// has the page, and one panel has the two ways in. The panels themselves are
// the ones every layout has, where layout.js puts them: this module is what
// stands around them.
//
//   import { mountStage } from "/console/stage.js";
//   const stage = mountStage({ layout, results, paired, session, record, mountRecord });
//
// - The panel's two tabs: Ask (the Record as a conversation: history.js,
//   setLayout("stage")) and SQL (the editor, over what the person ran). An
//   agent's note, finding or proposal that comes while Ask is out of sight
//   puts a dot on its tab, and on the button that opens the panel.
// - Under 840px the panel is a sheet. Its bar has the tabs and what the panel
//   has to say in a line (the agent's last word, unread, or what to do); a
//   press or a drag takes it to half the screen, and to all of it.
// - The drawers, opened from the rail: the Sources and Catalog, the Inspector,
//   and the whole Record with its filters and Copy as SQL.
// - What stands over the canvas (the head, the legend, a drawer, the sheet)
//   is told to the graph view (`--graph-clear-*`, in px), which fits the
//   drawing to what is clear.
// - The status bar shows only while it has something to say (not connected, or
//   a request that takes a while), or from the rail's dot.
const $ = (id) => document.getElementById(id);
/** What the canvas's corners keep at the bottom, in px, with no legend: the line about the graph. */
const FOOT = 52;

export function mountStage({ layout, results, paired, session, record, mountRecord }) {
  const root = $("console");
  const main = $("main");
  const panel = $("right");
  const on = () => layout.layout() === "stage";

  // ---------------------------------------------------------------- the Record's other two views

  const all = mountRecord(layout.parts.record.querySelector(".record-body"), { session, results, paired, follow: record });
  const yours = mountRecord(layout.parts.sql.querySelector(".yours"), { session, results, paired, follow: record, list: "yours" });

  // ---------------------------------------------------------------- the panel

  const tabs = [$("tab-ask"), $("tab-sql")];
  const peek = $("entry-peek");
  /** Where typing goes in the tab shown. */
  const input = () => (layout.tab() === "ask" ? document.querySelector("#history .hx-input") : document.querySelector("#editor .cm-content"));
  for (const tab of tabs) {
    // On the sheet's bar a tab says what the bar is for: pressing it opens nothing until it is pressed again.
    tab.addEventListener("click", () => layout.showTab(tab.dataset.tab, { open: layout.sheet() !== "peek" || layout.tab() === tab.dataset.tab }));
    tab.addEventListener("keydown", (e) => {
      const next = { ArrowLeft: tabs[0], ArrowRight: tabs[1], Home: tabs[0], End: tabs[1] }[e.key];
      if (!next) return;
      e.preventDefault();
      layout.showTab(next.dataset.tab, { open: false });
      next.focus();
    });
  }
  peek.addEventListener("click", () => {
    const reading = root.dataset.unread === "true";
    layout.setSheet("half");
    // To read what came, not to type: the keyboard would cover it.
    if (reading) $("history").focus();
    else input()?.focus();
  });
  $("entry-size").addEventListener("click", () => layout.setSheet(layout.sheet() === "full" ? "half" : "full"));
  $("entry-close").addEventListener("click", () => {
    layout.toggle("right", false);
    (layout.sheet() ? peek : $("toggle-right")).focus();
  });

  // The bar drags the sheet: it follows the pointer, and rests at the nearest of its sizes.
  const bar = $("entry-head");
  let dragged = false;
  bar.addEventListener("pointerdown", (e) => {
    if (!layout.sheet() || e.button !== 0) return;
    const from = panel.offsetHeight;
    const y = e.clientY;
    dragged = false;
    const move = (m) => {
      if (!dragged && Math.abs(m.clientY - y) < 6) return;
      if (!dragged) {
        dragged = true;
        panel.classList.add("dragging");
      }
      panel.style.height = `${Math.max(bar.offsetHeight, Math.min(root.clientHeight, from + y - m.clientY))}px`;
    };
    const up = () => {
      for (const [type, fn] of ends) removeEventListener(type, fn);
      if (!dragged) return;
      const share = panel.offsetHeight / root.clientHeight;
      panel.classList.remove("dragging");
      panel.style.removeProperty("height");
      // Toward where it was going: a short pull is enough.
      const rising = panel.dataset.from < share;
      layout.setSheet(share > (rising ? 0.62 : 0.85) ? "full" : share > (rising ? 0.2 : 0.38) ? "half" : "peek");
      // (The click that ends a drag is not a press.)
      setTimeout(() => (dragged = false));
    };
    panel.dataset.from = String(from / root.clientHeight);
    // (On the window: a quick pull has left the bar before its first move is heard.)
    const ends = [["pointermove", move], ["pointerup", up], ["pointercancel", up]];
    for (const [type, fn] of ends) addEventListener(type, fn);
  });
  bar.addEventListener(
    "click",
    (e) => {
      if (!dragged) return;
      e.preventDefault();
      e.stopPropagation();
    },
    true,
  );

  // ---------------------------------------------------------------- what an agent said, unread

  /** The last entry of an agent's that was in sight. */
  let seen = 0;
  const asks = () => on() && layout.tab() === "ask" && layout.shown("right") && layout.sheet() !== "peek";
  function news() {
    const last = record.entries().findLast((e) => e.client?.kind === "agent" && (e.op === "note" || (e.op === "finding" && e.finding?.state === "new") || (e.op === "proposal" && e.proposal?.state === "pending")));
    if (asks()) seen = Math.max(seen, last?.id ?? 0);
    const unread = Boolean(last && last.id > seen);
    root.dataset.unread = String(unread);
    $("tab-ask").setAttribute("aria-label", unread ? "Ask: an agent has answered" : "Ask");
    const words = layout.tab() === "sql" ? "Write SQL" : unread ? (last.finding?.claim ?? last.proposal?.summary ?? last.note?.text ?? last.summary) : (document.querySelector("#history .hx-input")?.placeholder ?? "Ask");
    peek.firstElementChild.textContent = words;
    peek.classList.toggle("news", unread && layout.tab() === "ask");
  }
  // (After each change of the Record, once it is drawn.)
  let soon = 0;
  const newsSoon = () => (soon ||= requestAnimationFrame(() => ((soon = 0), news())));
  record.data.followers.add(newsSoon);
  paired.on("presence", newsSoon);

  // ---------------------------------------------------------------- the rail and the drawers

  for (const [id, name] of [["rail-inspector", "inspector"], ["rail-record", "record"]])
    $(id).addEventListener("click", () => layout.setDrawer(layout.drawer() === name ? null : name));
  for (const button of [...document.querySelectorAll(".drawer-close"), layout.parts.record.querySelector(".drawer-close")].filter((b, i, all) => all.indexOf(b) === i))
    button.addEventListener("click", () => {
      const was = layout.drawer();
      layout.setDrawer(null, { focus: false });
      (layout.sheet() ? $("stage-menu") : $({ left: "rail-files", inspector: "rail-inspector", record: "rail-record" }[was]))?.focus();
    });
  // As a menu, the rail goes once something in it is chosen.
  $("rail").addEventListener("click", (e) => e.target.closest("button") && $("rail").matches(":popover-open") && $("rail").hidePopover(), true);
  $("rail-status").addEventListener("click", () => {
    const open = $("status").classList.toggle("open");
    $("rail-status").setAttribute("aria-expanded", String(open));
  });
  $("to-stage").addEventListener("click", () => {
    layout.setLayout("stage");
    (layout.sheet() ? $("stage-menu") : $("rail-files")).focus();
  });
  const connected = () => ($("rail-status").dataset.state = session.state);
  session.on("state", connected);
  connected();
  /** The theme's button has no room in a phone's one bar: it is in the menu there. */
  const theme = $("theme");
  const themeAt = theme.nextElementSibling;

  // ---------------------------------------------------------------- the legend, folded on a narrow screen

  const key = Object.assign(document.createElement("button"), { type: "button", className: "canvas-key", textContent: "Key" });
  key.title = "What the sizes and colours mean";
  key.setAttribute("aria-expanded", "false");
  key.addEventListener("click", () => {
    const open = main.dataset.key !== "open";
    main.dataset.key = open ? "open" : "closed";
    key.setAttribute("aria-expanded", String(open));
    clear();
  });
  $("results").before(key);

  // ---------------------------------------------------------------- what the canvas has clear

  let told = "";
  function clear() {
    if (!on()) {
      if (told) for (const name of ["--graph-clear-left", "--graph-clear-top", "--graph-clear-bottom", "--drawer-width"]) main.style.removeProperty(name);
      told = "";
      return;
    }
    const sheet = layout.sheet();
    const drawer = layout.drawer() && !sheet ? $(layout.drawer()).offsetWidth : 0;
    const legend = main.querySelector(".graph-legend:not([hidden])");
    const foot = Math.max(FOOT, legend?.offsetHeight ? legend.offsetHeight + (sheet ? 72 : 28) : 0);
    // The sheet covers what is above its bar; all of the screen is no fit for anything.
    const over = sheet && sheet !== "peek" ? Math.min(panel.offsetHeight, root.clientHeight * 0.55) - bar.offsetHeight : 0;
    const now = { left: drawer, top: $("canvas-head").offsetHeight + 8, bottom: Math.round(over > 0 ? over + 8 : foot) };
    const words = JSON.stringify(now);
    if (words === told) return;
    told = words;
    main.style.setProperty("--drawer-width", `${drawer}px`);
    for (const [side, px] of Object.entries(now)) main.style.setProperty(`--graph-clear-${side}`, `${px}px`);
    results.pane()?.clearChanged();
  }
  const sizes = new ResizeObserver(() => clear());
  sizes.observe($("canvas-head"));
  sizes.observe(panel);
  let watched = null;
  results.on("drawing", () => {
    const legend = results.pane()?.element.querySelector(".graph-legend") ?? null;
    if (legend === watched) return;
    if (watched) sizes.unobserve(watched);
    watched = legend;
    if (legend) sizes.observe(legend);
  });

  // ---------------------------------------------------------------- a phone's keyboard

  // It takes the bottom of the screen without the page knowing (iOS): the page is as tall as what is left.
  const seenNow = window.visualViewport;
  const keyboard = () => {
    const up = on() && layout.sheet() && innerHeight - seenNow.height > 120 && seenNow.scale === 1;
    document.body.style.height = up ? `${Math.round(seenNow.height)}px` : "";
    if (up) scrollTo(0, 0);
  };
  seenNow?.addEventListener("resize", keyboard);

  // ---------------------------------------------------------------- the layout

  let was = { on: false };
  function moved() {
    const now = { on: on(), tab: layout.tab(), sheet: layout.sheet(), drawer: layout.drawer(), open: layout.shown("right") };
    if (now.on && now.sheet) {
      if (theme.parentElement !== $("rail")) $("rail").append(theme);
    } else if (theme.parentElement === $("rail")) themeAt.before(theme);
    if (now.on) {
      $("entry-size").setAttribute("aria-label", now.sheet === "full" ? "Make the panel smaller" : "Make the panel taller");
      if (now.drawer === "record" && was.drawer !== "record") all.refresh();
      if (now.tab === "sql" && (was.tab !== "sql" || was.sheet === "peek" || !was.on)) yours.refresh();
      // (Drawn while hidden, the editor measured nothing.)
      if (now.tab === "sql") window.ursaConsole?.editor?.view.requestMeasure();
    } else {
      $("status").classList.remove("open");
      $("rail-status").setAttribute("aria-expanded", "false");
    }
    was = now;
    news();
    clear();
  }
  layout.onStage(moved);
  layout.onLayout(moved);
  moved();

  return {
    /** For tests: {tab, sheet, drawer, unread, peek}. */
    state: () => ({ tab: layout.tab(), sheet: layout.sheet(), drawer: layout.drawer(), unread: root.dataset.unread === "true", peek: peek.textContent }),
    record: all,
    yours,
  };
}
