// The Record (URSA-17, URSA-93, URSA-94; design/console.md §4.8, §6 and §9):
// what ran in the session, who ran it and how it went, and in paired mode
// (C4) what a human and an agent said to each other about it: notes,
// findings and proposals. It was the History panel; the module keeps its
// name, and mountHistory its export.
//
//   import { mountRecord } from "/console/history.js";
//   const record = mountRecord(panels.history, { session, results });
//   results.setCommandsSink(record.sink);   // the graph pane's commands
//
// - The list is the session's, not the page's: the session sends every
//   connection an `activity` event when a request that runs something (a
//   query, a statement, a graph step) starts, with `state: "running"`, and
//   again when it ends, with `state: "done"` and the same `id`, naming the
//   client that ran it (`hello`'s `{id, name, kind}`). It keeps the last 500
//   for `history`, which this panel asks for on every (re)connect. So a
//   second tab on the shared session, or an agent's steps, show here as they
//   happen, and a page opened later sees what came before. Entries merge by
//   their `id`: a running entry is replaced in place by its end.
// - Each entry has a bar in its author's colour (violet for you, mint for an
//   agent; dashed while it runs) and says the statement or command, then who
//   ran it, when, what it gave and how long it took. A running one ticks and
//   has Cancel: `cancel {client}` for an agent's, the status bar's cancel for
//   this page's own. Graph steps (a double-click's `.expand 33`) are grouped
//   under the drawing they belong to (`drawing`, which `graph.open` starts),
//   and a drawing under the query whose result it drew.
// - Notes, findings and proposals (§4.8) are entries too (`op` `note`,
//   `finding`, `proposal`), shown as cards. A finding and a proposal change
//   in place, on the `finding` and `proposal` events (paired.js keeps them):
//     finding:  drafting → new → opened → kept or dismissed (Undo: new);
//     proposal: pending ⇄ previewing → applied, declined (Undo), stale, or
//     withdrawn by its author.
//   A proposal still open when a step changes its graph is checked against
//   it by the session: pending again if it still applies (its preview's
//   counts here are of the old graph, and go), stale if it does not.
//   A finding's key number (`figure`) heads its card, and the canvas has it
//   too (results.js). What an agent read of yours (`op` `read`) is no row of
//   its own: the log says it beside the agent's steps, the workspace on the
//   note ("read by Claude").
//   Opening a finding shows its graph; Preview, Apply and Dismiss act on a
//   proposal (through the Results panel's previewProposal, applyProposal and
//   exitPreview where it has them, else paired.js directly); an applied
//   step's entry credits both ("Claude proposed · you applied").
// - The filters (All, You, the agent, Findings) are kept in the browser.
// - The composer under the list takes a note, SQL (run as the editor runs it)
//   or a dot-command (a graph's is run in the graph pane, another through
//   `feed`, which prints under its entry, or in the log's canvas). intent.js
//   tells them apart: text that begins with an SQL word but reads as prose is
//   a note. The button says Post or Run, and where it could be either, a
//   switch beside it says which it was taken for and changes it; `#` in front
//   makes a note, `;` at the end makes SQL. A note can be anchored to the
//   human's selection on the graph they show (attach selection), or to the
//   finding or proposal it replies to.
// - Choosing an entry (click, Enter) shows its result's tab if the page
//   still has it (a drawing's or a step's: its Graph view); else it offers
//   to run it again, or to put it in the editor.
// - Copy as SQL copies the Record as a script the shell replays: the
//   statements and graph steps that succeeded and changed something, in
//   order, as the shell's share link keeps them (`.tables` and other
//   commands that only look are left out; a drawing is `.graph`, or `.graph
//   <query>` when it is not of the result just before it). An applied
//   proposal is its step; a kept finding is a `-- finding: <claim>` line.
//   Notes, other findings and proposals not applied are left out.
// - The graph pane's commands come here (`sink`, given to the Results
//   panel's setCommandsSink): each runs in the pane, and its entry says what
//   asked for it (the graph, its inspector, the search).
// - Keyboard: one Tab stop for the list; Up and Down move between entries
//   (steps and cards included), Home and End, Enter or Space chooses, Tab
//   from a card reaches its buttons, Escape closes an offer or ends a
//   preview. New entries are announced politely, and an agent's findings
//   and proposals by what they say ("Claude found: …").
// - The log layout (URSA-95, log.js) is this Record drawn another way
//   (setLayout("log")), with the same entries, cards and composer: your
//   queries as code with their counts, what an agent ran in a row as one line
//   ("ties · .expand · betweenness, 3 steps · 6.1 s") that opens to its
//   entries, and a finding after the steps it rests on. An entry chosen there
//   is focused: `onFocus` (log.js's canvas) shows what it points at, and
//   nothing else moves the canvas.
// - The stage layout (stage.js) has the Record three times, drawn from one set
//   of entries: this one, as the conversation of its Ask tab
//   (setLayout("stage"): the notes, the findings and proposals, and each
//   thing an agent ran in a line of plain words that opens to its SQL); and
//   two that follow it (`follow`: this one): the whole of it in a drawer, as
//   the workspace has it, and what the person ran, newest first
//   (`list: "yours"`), under the editor. What is chosen or pressed in those
//   is this one's to do.
import { shorten } from "./results.js";
import { statements } from "./statements.js";
import { intent } from "./intent.js";
import { paired as sessionPaired } from "./paired.js";

/** Commands that only look: Copy as SQL leaves them out, as the shell's Share does (app.js's LOOKS). */
const LOOKS = /^\s*\.(help|tables|graphs|describe|functions|version|print|history|files|share|quit|exit|dataset|schema|indexes|show)\b/i;
/** Graph steps that change the drawing, and so replay. */
const REPLAYS = /^\s*\.(expand|collapse|hide|show|undo|redo)\b/i;
/** What asked for a pane command, in words. */
const VIA = { view: "from the graph", inspector: "from the inspector", search: "from the search" };
/** The ops that are the Record's own items, not something that ran. */
const ITEMS = new Set(["note", "finding", "proposal"]);
/** Where the filter is kept. */
const FILTER_KEY = "ursa-console-record-filter";
/** Where the entry the log's canvas shows is kept, across a reload: its id and when it ran. */
const SHOWN_KEY = "ursa-console-shown";
/** Where the log's question is kept for a session that keeps none (an older server's): the session's id and its text. */
const QUESTION_KEY = "ursa-console-question";
/** What Ask Claude to redo says. */
const REDO = "Please redo this on the graph as it is now";

const svg = (inner, box = 16) => `<svg viewBox="0 0 ${box} ${box}" aria-hidden="true">${inner}</svg>`;
const ICON = {
  query: svg('<g fill="none" stroke="currentColor" stroke-width="1.3"><rect x="2" y="3" width="12" height="10" rx="1.5"/><path d="M2 6.5h12M6 6.5V13"/></g>'),
  graph: svg('<g fill="none" stroke="currentColor" stroke-width="1.3"><path d="M4.5 11 8 4.5l3.5 6.5M4.5 11h7"/></g><g fill="currentColor"><circle cx="8" cy="4.5" r="1.9"/><circle cx="4.5" cy="11" r="1.9"/><circle cx="11.5" cy="11" r="1.9"/></g>'),
  step: svg('<g fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><circle cx="5" cy="8" r="2"/><path d="M7 8h6M10.5 5.5 13 8l-2.5 2.5"/></g>'),
  copy: svg('<g fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5V4a1.5 1.5 0 0 0-1.5-1.5H4A1.5 1.5 0 0 0 2.5 4v5A1.5 1.5 0 0 0 4 10.5h1.5"/></g>'),
  again: svg('<g fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 8a4.5 4.5 0 1 1-1.3-3.2M12.5 2.8v2.4h-2.4"/></g>'),
  edit: svg('<g fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><path d="M3 13l.6-2.6L10.4 3.6a1.3 1.3 0 0 1 1.9 0l.1.1a1.3 1.3 0 0 1 0 1.9L5.6 12.4Z"/></g>'),
  ring: svg('<circle cx="8" cy="8" r="4.5" fill="none" stroke="currentColor" stroke-width="1.5"/>'),
  dot: svg('<circle cx="8" cy="8" r="4.5" fill="currentColor"/>'),
  chevron: svg('<path d="m6 4.5 3.5 3.5L6 11.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>'),
  close: svg('<path d="m4.5 4.5 7 7m0-7-7 7" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>'),
};

const el = (tag, className, attrs = {}) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  for (const [k, v] of Object.entries(attrs)) if (v !== undefined && v !== null && v !== false) node.setAttribute(k, v === true ? "" : v);
  return node;
};
const text = (tag, className, value, attrs) => {
  const node = el(tag, className, attrs);
  node.textContent = value;
  return node;
};

const count = (n, one, many = `${one}s`) => `${Number(n).toLocaleString("en-US")} ${n === 1 ? one : many}`;
/** A change in a count, signed: +46, −3. */
const signed = (n) => (n >= 0 ? `+${Number(n).toLocaleString("en-US")}` : `−${Number(-n).toLocaleString("en-US")}`);

/** How long it took: 4.2 ms, 312 ms, 1.4 s, 2 min 5 s. */
export function duration(ms) {
  if (!(ms >= 0)) return "";
  if (ms < 10) return `${ms.toFixed(1)} ms`;
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
  return `${Math.floor(ms / 60_000)} min ${Math.round((ms % 60_000) / 1000)} s`;
}

/** How long it has run, ticking: 0.4 s, 4.2 s, 1 min 5 s. */
function elapsed(ms) {
  ms = Math.max(0, ms);
  return ms < 60_000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.floor(ms / 60_000)} min ${Math.floor((ms % 60_000) / 1000)} s`;
}

/** When it started, as a clock: 14:02. */
function clock(at) {
  return new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
}
/** And to the second, for its title and a screen reader: 14:02:31. */
function clockFull(at) {
  return new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
}

/** `sql`'s last statement, without the `;`: what `.graph <query>` takes. */
function lastStatement(sql) {
  const statements = sql
    .split(/;\s*(?:\n|$)/)
    .map((s) => s.trim())
    .filter(Boolean);
  return (statements.at(-1) ?? "").replace(/;\s*$/, "");
}

/** A statement as a script line: ending in `;`, unless it is a dot-command. */
const terminated = (s) => (s.trim().startsWith(".") || /;\s*$/.test(s) ? s.trim() : `${s.trim()};`);

/**
 * The Record's `entries` (oldest first) as a script the shell replays: see
 * the top of this file. Returns {script, commands}.
 */
export function scriptOf(entries) {
  const commands = [];
  /** Query results, by id, and the last one the script made. */
  const queries = new Map();
  let lastResult = null;
  /** The drawings the script opened: only their steps replay. */
  const drawn = new Set();
  for (const e of entries) {
    if (e.error || e.state === "running") continue;
    if (e.op === "finding") {
      // A kept finding, as a comment where it was found.
      const claim = (e.finding?.claim ?? e.summary ?? "").replace(/\s+/g, " ").trim();
      if (e.finding?.state === "kept" && claim) commands.push(`-- finding: ${claim}`);
      continue;
    }
    const summary = (e.summary ?? "").trim();
    if (!summary) continue;
    switch (e.op) {
      case "query":
        commands.push(terminated(summary));
        if (e.result) {
          queries.set(e.result, summary);
          lastResult = e.result;
        }
        break;
      case "feed":
        if (LOOKS.test(summary)) break;
        commands.push(terminated(summary));
        // The shell's last result is now that statement's; the Record knows no id for it.
        lastResult = null;
        break;
      case "sources.attach":
        commands.push(terminated(summary));
        break;
      case "graph.open": {
        let line = summary;
        if (summary === ".graph" && e.result && e.result !== lastResult) {
          const sql = queries.get(e.result);
          if (!sql) break;
          line = `.graph ${lastStatement(sql)}`;
        }
        commands.push(line);
        if (e.drawing) drawn.add(e.drawing);
        break;
      }
      case "graph.explore":
        if (REPLAYS.test(summary) && drawn.has(e.drawing)) commands.push(summary);
        break;
    }
  }
  return { script: commands.length ? `${commands.join("\n")}\n` : "", commands };
}

/** Where a table function is called in `sql`, from `after` on: {name, call (with its arguments)}, or null. */
function callIn(sql) {
  const m = sql.match(/\b(?:from|join|lateral)\s+((?!select\b|values\b|unnest\b)[a-z_]\w*)\s*\(/i) ?? sql.match(/,\s*lateral\s+([a-z_]\w*)\s*\(/i);
  if (!m) return null;
  // To the bracket that closes it, over strings and brackets inside.
  const open = m.index + m[0].length - 1;
  let depth = 0;
  for (let i = open; i < sql.length; i++) {
    if (sql[i] === "'") i = sql.indexOf("'", i + 1) < 0 ? sql.length : sql.indexOf("'", i + 1);
    else if (sql[i] === "(") depth++;
    else if (sql[i] === ")" && --depth === 0) return { name: m[1], call: `${m[1]}${sql.slice(open, i + 1).replace(/\s+/g, " ")}` };
  }
  return { name: m[1], call: `${m[1]}${sql.slice(open).replace(/\s+/g, " ")}` };
}

/** An agent's marker that it read a note or the selection: no entry of its own on the page. */
const isRead = (e) => e.op === "read";

/** Whether `e` read what is selected in the session (the `explorer.selection` table). */
const readsSelection = (e) => e.op === "query" && /\bexplorer\.selection\b/i.test(e.summary ?? "");

/** A step in a word or two, for an agent's collapsed line: betweenness, .expand 32, ties. */
export function stepName(e) {
  const summary = (e.summary ?? "").trim();
  const command = summary.match(/^\.\w+/)?.[0];
  // What it computes says more than the table it reads.
  const from = (sql) => {
    if (/\bgraph_table\s*\(/i.test(sql)) return "match";
    return callIn(sql)?.name ?? sql.match(/\b(?:from|join)\s+([a-z_][\w.]*)/i)?.[1] ?? null;
  };
  if (command) return summary.length <= 14 ? summary : command;
  return from(summary) ?? summary.split(/\s+/)[0].toLowerCase();
}

/** The words the author of `sql` put over it: its first comment, unless it is a `-- @param` line. */
function saidOver(sql) {
  const m = sql.match(/^\s*(?:--[ \t]*(?:@title[ \t]+)?(?!@)(\S[^\n]*)|\/\*\s*([\s\S]*?)\s*\*\/)/);
  return (m?.[1] ?? m?.[2] ?? "").replace(/\s+/g, " ").trim().replace(/[.:;]$/, "");
}
/** `sql` without its comments, on one line. */
const uncommented = (sql) =>
  String(sql ?? "")
    .replace(/'(?:[^']|'')*'|--[^\n]*|\/\*[\s\S]*?\*\//g, (m) => (m[0] === "'" ? m : " "))
    .replace(/\s+/g, " ")
    .trim();

/** What a dot-command did, by its name; with what it acted on after it, where that is short. */
const DID = { graph: "Drew a graph", find: "Selected nodes", expand: "Expanded", collapse: "Collapsed", hide: "Hid", show: "Showed again", pin: "Pinned", unpin: "Unpinned", undo: "Undid a step", redo: "Redid a step" };

/**
 * What `e` did, in plain words, whatever the data: what its author wrote over
 * the statement, where they wrote something, else what the statement is.
 * `title` is what its graph is called, for a drawing, and `on` which graph a
 * search was on: "your graph".
 */
export function didWords(e, title = null, on = null) {
  const sql = e.summary ?? "";
  const said = saidOver(sql);
  if (said) return said;
  const bare = uncommented(sql);
  const command = bare.match(/^\.(\w+)\s*(.*)$/);
  if (command) {
    const [, name, rest] = command;
    // (A graph with no title of its own is called by its statement.)
    if (name === "graph" && title && !bare.includes(title.replace(/…$/, ""))) return `Drew “${title}”`;
    if (name === "find" && on) return `Selected nodes on ${on}`;
    const did = DID[name.toLowerCase()];
    if (!did) return `Ran .${name}`;
    return / /.test(did) || !rest ? did : `${did} ${rest.length <= 24 ? rest : "nodes"}`;
  }
  if (/\bexplorer\.selection\b/i.test(bare)) return "Read what is selected";
  if (/\bgraph_table\s*\(/i.test(bare)) {
    const graph = bare.match(/\bgraph_table\s*\(\s*([\w.$"]+)/i)?.[1];
    return `Matched a pattern${graph ? ` in ${graph}` : ""}`;
  }
  const call = callIn(bare);
  if (call) return `Ran ${call.name}`;
  const made = bare.match(/^(create|drop|alter)\s+(?:or\s+replace\s+)?(?:temp(?:orary)?\s+)?(table|view|property\s+graph|schema)\s+(?:if\s+(?:not\s+)?exists\s+)?([\w.$"]+)/i);
  if (made) return `${{ create: "Created", drop: "Dropped", alter: "Changed" }[made[1].toLowerCase()]} the ${made[2].toLowerCase().replace(/^property\s+/, "")} ${made[3]}`;
  const from = bare.match(/\b(?:from|into|update)\s+([a-z_][\w.$]*)/i)?.[1];
  return from ? `${/^\s*(insert|update|delete|copy)\b/i.test(bare) ? "Changed" : "Queried"} ${from}` : "Ran a statement";
}

/** A step a finding rests on, in a line: the call it makes, where it makes one, else its statement. */
function evidenceOf(e) {
  const summary = (e.summary ?? "").replace(/\s+/g, " ").trim();
  return (e.op === "query" && callIn(uncommented(e.summary))?.call) || summary;
}

/** Two letters for a client's disc: "Claude" C, "Chris Lee" CL. */
function initials(name) {
  const words = String(name ?? "?").trim().split(/\s+/).filter(Boolean);
  if (words.length > 1) return (words[0][0] + words[1][0]).toUpperCase();
  return (words[0]?.[0] ?? "?").toUpperCase();
}

/** The Record in `mount`: see the top of this file. */
export function mountRecord(mount, { session, results = null, paired = sessionPaired, onFocus = null, follow = null, list: which = "all" } = {}) {
  mount.replaceChildren();
  mount.classList.add("history-panel", "record-panel");

  // ---------------------------------------------------------------- the frame

  const tools = el("div", "panel-tools hx-tools");
  const filters = el("div", "hx-filters", { role: "group", "aria-label": "Show" });
  const FILTERS = [
    ["all", "All"],
    ["you", "You"],
    ["agent", "Agents"],
    ["findings", "Findings"],
  ];
  for (const [key, label] of FILTERS) {
    const b = text("button", "hx-filter", label, { type: "button", "data-filter": key, "aria-pressed": "false" });
    b.addEventListener("click", () => setFilter(key));
    filters.append(b);
  }
  const copyButton = el("button", "tool-button hx-copy", { type: "button", title: "Copy the Record as a script the shell replays: its statements and graph steps, in order" });
  copyButton.innerHTML = `${ICON.copy}<span>Copy as SQL</span>`;
  // The log's head: the session's question, and how much is in it.
  const title = el("div", "hx-title");
  const question = el("input", "hx-question", { type: "text", placeholder: "What is the question?", "aria-label": "The session's question", autocomplete: "off", spellcheck: "false", maxlength: "160" });
  const extent = el("span", "hx-extent");
  title.append(question, extent);
  tools.append(title, filters, copyButton);

  const list = el("ol", "hx-list", { "aria-label": "Record: queries, graph steps, notes, findings and proposals, oldest first" });
  const empty = el("div", "hx-empty");
  const live = el("div", "visually-hidden", { role: "status", "aria-live": "polite" });
  const scroller = el("div", "hx-scroll");
  scroller.append(list, empty);

  // The composer: a note, SQL or a dot-command.
  const composer = el("form", "hx-compose", { "aria-label": "Post a note, or run SQL or a command" });
  const chips = el("div", "hx-chips");
  const anchorChip = el("span", "hx-chip hx-anchor-chip");
  const attachChip = el("button", "hx-chip hx-attach", { type: "button", "aria-pressed": "false" });
  // Where the text could be a note or SQL: which it is taken for.
  const kindSwitch = el("button", "hx-kind", { type: "button", hidden: "" });
  chips.append(anchorChip, attachChip, kindSwitch);
  const field = el("div", "hx-field");
  const input = el("textarea", "hx-input", {
    rows: "1",
    placeholder: "SQL, a .command, or # a note",
    "aria-label": "A note, SQL or a dot-command: Enter posts or runs it",
    autocomplete: "off",
    spellcheck: "false",
  });
  const send = el("button", "hx-send", { type: "submit" });
  field.append(input, send);
  /** Why what was sent did not run (the workspace: the log's canvas says it there). */
  const problem = el("p", "hx-problem", { role: "alert", hidden: "" });
  composer.append(chips, field, problem);
  if (follow) mount.append(...(which === "yours" ? [] : [tools]), scroller, live);
  else mount.append(tools, scroller, composer, live);

  /** What the page has of the Record, once: the Records that follow this one draw from the same. */
  const data = follow?.data ?? { entries: new Map(), previews: new Map(), printed: new Map(), followers: new Set() };
  /** Every entry, by id. */
  const { entries } = data;
  /** The session the entries are of (hello's session id), and the highest id seen. */
  let sessionId;
  let highest = 0;
  /** The entry whose offer (run again, edit) is open, by its key. */
  let offering = null;
  /** The pane commands this page is running, waiting for their entries: [{command, via}]. */
  const pendingVia = [];
  /** A proposal's preview counts, by its id: {nodes, edges}. */
  const { previews } = data;
  /** The proposal this page previews, by id, or null. */
  let previewing = null;
  /** What the next note replies to: {finding} or {proposal}, or null. */
  let replyTo = null;
  /** Whether the next note carries the selection. */
  let attach = false;
  /** What the composer's author chose its text to be ("note" or "sql"), or null: intent.js says. */
  let forced = null;
  /** What this page's dot-commands printed, by their entry's id: the session's entries do not carry it. */
  const { printed } = data;
  /** Which layout the Record is drawn for: "workspace", "log" or "stage". */
  let layout = "workspace";
  /** Beside a canvas, whose entry it marks: the log, and the stage's conversation. */
  const inLog = () => layout !== "workspace";
  const inStage = () => layout === "stage";
  /** The entry the canvas shows (the log's), by id, and the agents' runs of steps opened. */
  let focusedId = null;
  const opened = new Set();
  /** The filter: all, you, agent or findings. */
  let filter = "all";
  try {
    const kept = localStorage.getItem(FILTER_KEY);
    if (FILTERS.some(([k]) => k === kept)) filter = kept;
  } catch {}

  // ---------------------------------------------------------------- who

  const mine = (client) => paired.isMe(client);
  /** Who, in words: "You" for this page, else the client's name. */
  const who = (client) => (mine(client) ? "You" : (client?.name ?? "an unnamed client"));
  /** Whose colour: you, agent or other. */
  const actor = (client) => (mine(client) ? "you" : client?.kind === "agent" ? "agent" : "other");
  /** The agents' name for the filter: one agent's own, else "Agents". */
  function agentName() {
    const names = new Set(paired.agents.map((c) => c.name).filter(Boolean));
    if (!names.size) for (const e of entries.values()) if (e.client?.kind === "agent" && e.client.name) names.add(e.client.name);
    return names.size === 1 ? [...names][0] : "Agents";
  }

  // ---------------------------------------------------------------- data

  /** Whether `entry` replaces `old`, of the same id: a running entry's end, or an item's later state. */
  function newer(old, entry) {
    if (old.state === "running") return true;
    if (entry.state === "running") return false;
    return ITEMS.has(entry.op);
  }

  function add(entry, { announce = false } = {}) {
    if (!entry || typeof entry.id !== "number") return;
    const old = entries.get(entry.id);
    if (old && !newer(old, entry)) return;
    if (old?.via) entry.via = old.via;
    else if (entry.op?.startsWith("graph.")) {
      const mineVia = pendingVia.findIndex((p) => p.command === entry.summary);
      if (mineVia >= 0) {
        entry.via = pendingVia[mineVia].via;
        // Its end comes with the same summary: keep it for that.
        if (entry.state !== "running") pendingVia.splice(mineVia, 1);
      }
    }
    // A finding or proposal its event has moved on keeps the later state.
    if (old?.finding && entry.finding) entry.finding = paired.findings.get(entry.finding.id) ?? entry.finding;
    if (old?.proposal && entry.proposal) entry.proposal = paired.proposals.get(entry.proposal.id) ?? entry.proposal;
    entries.set(entry.id, entry);
    highest = Math.max(highest, entry.id);
    // Said once, when done: a running step is said by its end, a note,
    // finding or proposal when it first comes (its later states have their
    // own words, from the `finding` and `proposal` events).
    if (announce && !isRead(entry) && entry.state !== "running" && (!old || old.state === "running")) say(spoken(entry, true));
    schedule();
  }

  /** The entries, oldest first. */
  const ordered = () => [...entries.values()].sort((a, b) => a.id - b.id);

  // (One that follows another hears nothing itself: that one keeps the entries for both.)
  if (!follow) session.onEvent("activity", (event) => {
    const { event: _, ...entry } = event;
    add(entry, { announce: true });
  });

  /** The entry of finding or proposal `id` (`key` "finding" or "proposal"). */
  function itemEntry(key, id) {
    for (const e of entries.values()) if (e[key]?.id === id) return e;
    return null;
  }

  if (!follow) paired.on("finding", ({ finding }) => {
    const e = itemEntry("finding", finding.id);
    if (!e) return;
    const was = e.finding?.state;
    e.finding = finding;
    if (finding.claim) e.summary = finding.claim;
    if (was === "drafting" && finding.state === "new") say(spoken(e, true));
    schedule();
  });
  if (!follow) paired.on("proposal", ({ proposal }) => {
    const e = itemEntry("proposal", proposal.id);
    if (proposal.state !== "previewing" && previewing === proposal.id) previewing = null;
    if (!e) return;
    const was = e.proposal?.state;
    // On another version of its graph, its preview is another.
    if (e.proposal?.version !== proposal.version) previews.delete(proposal.id);
    e.proposal = proposal;
    if (proposal.state === "pending" && was && was !== "pending" && was !== "previewing" && was !== "declined") say(spoken(e, true));
    schedule();
  });
  // Presence names the agents (the filter) and the graph this page shows (attach selection).
  // They change often (each click selects): only the composer and the
  // filter's name follow them, not the list.
  const light = () => {
    renderComposer();
    filters.querySelector('[data-filter="agent"]').textContent = agentName();
  };
  paired.on("presence", light);
  paired.on("selection", light);
  paired.on("connect", () => schedule());

  async function load(hello) {
    const id = hello?.session?.id ?? null;
    const first = sessionId === undefined;
    if (id !== sessionId) {
      // Another session (the server restarted): its own Record.
      sessionId = id;
      entries.clear();
      printed.clear();
      highest = 0;
      schedule();
    }
    let reply;
    try {
      reply = await session.client.call("history", {});
    } catch (e) {
      // An engine without history (an older one): only what happens from now.
      return;
    }
    const got = reply.entries ?? [];
    // A worker started afresh counts from 1 again.
    if (got.length && got.at(-1).id < highest) {
      entries.clear();
      printed.clear();
      highest = 0;
    }
    for (const entry of got) {
      // paired.js keeps the findings and proposals the Record replays.
      paired.entry?.(entry);
      add(entry);
    }
    schedule();
    if (first) showAgain();
  }
  /** After a reload, the log's canvas shows what it did. */
  async function showAgain() {
    let kept = null;
    try {
      kept = JSON.parse(sessionStorage.getItem(SHOWN_KEY) ?? "null");
    } catch {}
    const e = kept && entries.get(kept.id);
    // (A session started again has other entries by the same ids.)
    if (!e || e.at !== kept.at) return;
    if (!paired.graphs.length) await new Promise((done) => setTimeout(done, 300));
    if (inLog() && focusedId === null) focusEntry(e);
  }
  const keepShown = (e) => {
    try {
      if (e?.id) sessionStorage.setItem(SHOWN_KEY, JSON.stringify({ id: e.id, at: e.at }));
    } catch {}
  };
  if (!follow) session.on("connect", load);
  if (!follow && session.client && session.hello) load(session.hello);

  // ---------------------------------------------------------------- what shows

  /** Whether an applied proposal has its step's entry here, which stands for it. */
  function appliedStep(p) {
    for (const e of entries.values()) if (e.proposed?.id === p.id) return e;
    return null;
  }

  /** `list`, with each applied proposal's step where its card was: applying it moves nothing. */
  function inPlace(list) {
    const place = (e) => (e.proposed && itemEntry("proposal", e.proposed.id)?.id) || e.id;
    return list.some((e) => e.proposed) ? [...list].sort((a, b) => place(a) - place(b) || a.id - b.id) : list;
  }

  /** Whether the filter shows `e`. */
  function shows(e) {
    if (isRead(e)) return false;
    if (e.op === "proposal" && e.proposal?.state === "applied" && appliedStep(e.proposal)) return false;
    switch (filter) {
      case "you":
        return mine(e.client);
      case "agent":
        return e.client?.kind === "agent" || e.proposed?.client?.kind === "agent";
      case "findings":
        return e.op === "finding";
      default:
        return true;
    }
  }

  /**
   * The entries shown as a tree: queries (and other statements, and the
   * Record's items) at the top, each query's drawings under it, each
   * drawing's steps under that. A drawing or step whose parent is not shown
   * stands at the top.
   */
  function tree() {
    const all = ordered().filter(shows);
    const byResult = new Map();
    const drawings = new Map();
    const top = [];
    const node = (entry) => ({ entry, children: [] });
    for (const e of inPlace(all)) {
      if (e.proposed) {
        // It stands where its proposal's card did, not among its drawing's steps.
        top.push(node(e));
      } else if (e.op === "graph.open") {
        const n = node(e);
        if (e.drawing) drawings.set(e.drawing, n);
        const parent = e.result ? byResult.get(e.result) : null;
        (parent ? parent.children : top).push(n);
      } else if (e.op === "graph.explore" || e.op === "graph.find") {
        const parent = e.drawing ? drawings.get(e.drawing) : null;
        (parent ? parent.children : top).push(node(e));
      } else {
        const n = node(e);
        if (e.op === "query" && e.result) byResult.set(e.result, n);
        top.push(n);
      }
    }
    return top;
  }

  // ---------------------------------------------------------------- rendering

  let frame = 0;
  // Drawing the list replaces its buttons, and a click is lost if its button
  // goes between the press and the release: while an agent works, that is
  // often. What comes meanwhile is drawn once the pointer is up.
  let pressed = false;
  let waiting = false;
  const release = () => {
    pressed = false;
    // After the click, which follows the release.
    if (waiting) setTimeout(schedule);
    waiting = false;
  };
  list.addEventListener("pointerdown", () => (pressed = true));
  addEventListener("pointerup", release, true);
  addEventListener("pointercancel", release, true);
  function schedule() {
    // The one that gathers tells those that follow it; they draw themselves alone.
    if (!follow) for (const draw of data.followers) draw();
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      // (One that follows and is out of sight is drawn when it comes: refresh.)
      if (follow && !mount.checkVisibility()) return;
      if (pressed) waiting = true;
      else render();
    });
  }

  /** The kept tab of `result` in this page, if it has one. */
  function tabOf(result) {
    if (!result || !results) return null;
    return results.tabs().find((t) => t.id === result && !t.dropped && !t.closed) ?? null;
  }

  /** What an entry is, in a word, for its row and for a screen reader. */
  function kind(e) {
    if (e.op === "graph.open") return "drawing";
    if (e.op === "graph.explore") return "graph step";
    if (e.op === "graph.find") return "search";
    if (e.op === "sources.attach") return "attach";
    if (e.op === "feed") return e.summary?.trim().startsWith(".") ? "command" : "statement";
    if (ITEMS.has(e.op)) return e.op;
    return "query";
  }
  /** Its outcome, short: 34 rows, 37 nodes · 84 edges, OK. */
  function outcome(e) {
    if (e.state === "running") return "running";
    if (e.error) return e.error === "cancelled" ? "cancelled" : "failed";
    if (e.op === "query") return typeof e.rows === "number" ? count(e.rows, "row") : "OK";
    if (e.op.startsWith("graph.") && typeof e.nodes === "number") return `${count(e.nodes, "node")} · ${count(e.edges, "edge")}`;
    return "OK";
  }
  /** An entry in words, for its label and the live region; `news` words an agent's item as news. */
  function spoken(e, news = false) {
    const by = who(e.client);
    if (e.op === "note") return `${by} ${news ? "posted a note" : "noted"}: ${shorten(e.note?.text ?? e.summary ?? "", 120)}`;
    if (e.op === "finding") {
      const f = e.finding ?? {};
      if (f.state === "drafting") return `${by} is drafting a finding`;
      return news ? `${by} found: ${f.claim ?? e.summary}` : `Finding by ${by}, ${findingState(f)}: ${f.claim ?? e.summary}`;
    }
    if (e.op === "proposal") {
      const p = e.proposal ?? {};
      return news ? `${by} proposes: ${p.summary ?? e.summary}` : `Proposal by ${by}, ${p.state}: ${p.summary ?? e.summary}, ${p.command ?? ""}`;
    }
    const what = e.op === "graph.open" && e.summary === ".graph" && e.result ? `a drawing of ${e.result}` : `${kind(e)} ${shorten(e.summary ?? "", 60)}`;
    if (e.state === "running") return `${by} ${mine(e.client) ? "are" : "is"} running ${what}`;
    const how = e.error ? (e.error === "cancelled" ? "cancelled" : `failed: ${e.error}`) : outcome(e);
    const proposed = e.proposed ? `, proposed by ${who(e.proposed.client)}` : "";
    return `${by} ran ${what}${proposed}: ${how}, in ${duration(e.ms)}`;
  }
  const findingState = (f) => ({ new: "new", opened: "open", kept: "kept", dismissed: "dismissed", drafting: "drafting" })[f.state] ?? f.state;

  const sep = () => text("span", "hx-sep", "·", { "aria-hidden": "true" });
  const time = (at) => {
    const t = text("time", "hx-time", clock(at), { datetime: new Date(at).toISOString() });
    t.title = new Date(at).toLocaleString();
    return t;
  };
  /** The author's name, in their colour. */
  const author = (client) => {
    const span = text("span", `hx-client ${actor(client)}${client?.kind === "agent" ? " agent" : " human"}`, who(client));
    span.title = client ? `${client.name} (${client.kind})` : "Its client gave no name";
    return span;
  };

  /** A row for something that ran: a query, a statement, a graph step. */
  function row(e, depth) {
    const key = String(e.id);
    const li = el("li", `hx-item depth-${depth} by-${actor(e.proposed?.client ?? e.client)}`, { "data-id": key });
    if (e.state === "running") li.classList.add("running");
    if (e.error) li.classList.add(e.error === "cancelled" ? "cancelled" : "failed");
    if (e.proposed) li.classList.add("proposed");
    if (e.id > shownUpTo && shownUpTo > 0) li.classList.add("new");
    li.dataset.op = e.op;
    const button = el("button", "hx-row", { type: "button", tabindex: "-1", "data-key": key, "aria-expanded": offering === key ? "true" : null, "aria-controls": offering === key ? `hx-offer-${key}` : null });
    button.setAttribute("aria-label", `${spoken(e)}, at ${clockFull(e.at)}`);

    const body = el("span", "hx-body");
    const statement = el("span", "hx-statement");
    if (e.op === "graph.open" && e.summary === ".graph" && e.result) {
      statement.append(text("code", "", ".graph"), text("span", "hx-of", ` of ${e.result}`));
    } else {
      // (On one line with it, a comment above the statement would read as part of it.)
      statement.append(text("code", "", (e.summary ?? "").replace(/^(?:\s*--[^\n]*\n)+\s*(?=\S)/, "")));
    }
    if (e.truncated) statement.append(text("span", "hx-of", " (cut)"));
    if (e.via) statement.append(text("span", "hx-via", ` · ${VIA[e.via] ?? e.via}`));
    statement.title = e.summary ?? "";

    const meta = el("span", "hx-meta");
    if (e.proposed) {
      // "Claude proposed · you applied · 10:47"
      const by = author(e.proposed.client);
      by.textContent = `${who(e.proposed.client)} proposed`;
      const applied = author(e.client);
      applied.textContent = `${mine(e.client) ? "you" : who(e.client)} applied`;
      meta.append(by, sep(), applied, sep(), time(e.at));
    } else {
      meta.append(author(e.client), sep(), time(e.at));
    }
    if (e.state === "running") {
      const running = text("span", "hx-elapsed", `running ${elapsed(Date.now() - e.at)}`, { "data-at": String(e.at) });
      meta.append(sep(), running);
    } else {
      const result = text("span", "hx-outcome", outcome(e));
      if (e.result && e.op === "query") result.title = `Kept by the session as ${e.result}`;
      meta.append(sep(), result);
      if (e.ms >= 0) meta.append(sep(), text("span", "hx-ms", duration(e.ms)));
    }
    body.append(statement, meta);
    if (e.error && e.error !== "cancelled") body.append(text("span", "hx-error", e.error));
    button.append(body);
    li.append(button);
    // What a command printed (the log's canvas shows it there).
    if (!inLog() && printed.has(e.id)) li.append(text("pre", "hx-printed", printed.get(e.id), { tabindex: "0", "aria-label": `What ${shorten(e.summary ?? "", 40)} printed` }));
    if (e.state === "running" && cancellable(e)) {
      const cancel = text("button", "hx-link hx-cancel", "Cancel", { type: "button", tabindex: "-1", "aria-label": `Cancel ${shorten(e.summary ?? "", 40)}, run by ${who(e.client)}` });
      cancel.addEventListener("click", () => cancelEntry(e, cancel));
      const actions = el("div", "hx-actions hx-run-actions");
      actions.append(cancel);
      li.append(actions);
    }
    if (offering === key) li.append(offer(e));
    return li;
  }

  // ---------------------------------------------------------------- the log's entries

  /** What a person ran, for the list under the stage's editor: newest first, a result's drawing with its query. */
  function yours() {
    const items = new Map();
    for (const e of ordered()) {
      if (!mine(e.client) || ITEMS.has(e.op) || isRead(e) || e.proposed) continue;
      const query = e.op === "graph.open" && e.result ? items.get(`r${e.result}`) : null;
      if (query && !e.error) query.drawing = e;
      else items.set(e.op === "query" && e.result ? `r${e.result}` : e.id, { entry: e });
    }
    return [...items.values()].reverse();
  }
  /** One of them: its statement on a line, and what it gave. */
  function yoursItem({ entry: e, drawing }) {
    const li = row(e, 0);
    li.classList.add("hx-yours");
    const said = saidOver(e.summary ?? "");
    const code = uncommented(e.summary);
    const statement = li.querySelector(".hx-statement");
    if (said) statement.replaceChildren(text("span", "hx-said", said));
    else if (!(e.op === "graph.open" && e.summary === ".graph")) statement.replaceChildren(text("code", "", code));
    if (e.state !== "running") {
      const drawn = drawing && typeof drawing.nodes === "number" ? `drawn as ${count(drawing.nodes, "node")}` : null;
      li.querySelector(".hx-meta").replaceChildren(text("span", "hx-outcome", [outcome(e), drawn, duration(e.ms)].filter(Boolean).join(" · ")), sep(), time(e.at));
    }
    if (window.ursaConsole?.editor?.insert) {
      const edit = el("button", "hx-act hx-icon", { type: "button", tabindex: "-1", "aria-label": `Put in the editor: ${shorten(code, 60)}`, title: "Put it in the editor, to change or run again" });
      edit.innerHTML = ICON.edit;
      edit.addEventListener("click", () => window.ursaConsole.editor.insert(e.summary, { statement: true }));
      const actions = el("div", "hx-actions");
      actions.append(edit);
      li.append(actions);
    }
    return li;
  }

  // ---------------------------------------------------------------- the stage's conversation

  /** The most of an agent's lines in a row that show before the earlier ones fold into one. */
  const LINES = 6;
  /** What an agent ran in a row: who and when, and a line for each. */
  function didList(steps) {
    const first = steps[0];
    const key = `steps-${first.id}`;
    const words = readWords(steps.filter(isRead));
    const ran = steps.filter((e) => !isRead(e));
    if (!ran.length) return readLine(first, key, words);
    const li = el("li", `hx-item depth-0 hx-did-item by-${actor(first.client)}`, { "data-id": key, "data-op": "steps" });
    const head = el("span", "hx-meta");
    head.append(author(first.client), sep(), time(first.at));
    // (The note says what was selected: here there is room for the one.)
    if (words) head.append(sep(), text("span", "hx-read", words.replace(/(note|notes) and selection$/, "$1"), { title: words }));
    const of = el("ol", "hx-did-list", { "aria-label": `What ${who(first.client)} ran` });
    const folds = ran.length > LINES && !opened.has(key);
    if (folds) {
      const more = el("li", "hx-item");
      const button = el("button", "hx-row hx-did-line hx-did-earlier", { type: "button", tabindex: "-1", "data-key": key, "aria-expanded": "false" });
      button.innerHTML = ICON.chevron;
      button.append(text("span", "hx-did-words", `${count(ran.length - LINES + 1, "earlier step")}`));
      more.dataset.id = key;
      more.append(button);
      of.append(more);
    }
    of.append(...(folds ? ran.slice(1 - LINES) : ran).map(didLine));
    const body = el("div", "hx-did-body");
    body.append(head, of);
    li.append(text("span", "hx-disc", initials(first.client?.name), { "aria-hidden": "true" }), body);
    return li;
  }
  /** Something that ran, in a line of plain words that opens to its exact SQL. */
  function didLine(e) {
    const key = `did-${e.id}`;
    const isOpen = opened.has(key);
    const li = el("li", "hx-item hx-did", { "data-id": key, "data-op": e.op });
    if (e.state === "running") li.classList.add("running");
    if (e.error) li.classList.add(e.error === "cancelled" ? "cancelled" : "failed");
    const graph = e.graph ? paired.graph(e.graph) : null;
    const named = graph?.title && !graph.title.startsWith(".") && !/^select\b/i.test(graph.title);
    const words = didWords(e, graph?.title ?? null, !graph ? null : paired.isMe(graph.owner) ? "your graph" : named ? `“${graph.title}”` : null);
    const button = el("button", "hx-row hx-did-line", { type: "button", tabindex: "-1", "data-key": key, "aria-expanded": String(isOpen), "aria-controls": isOpen ? `hx-${key}` : null, title: isOpen ? "Hide its SQL" : "Show its SQL" });
    button.innerHTML = ICON.chevron;
    button.append(text("span", "hx-did-words", words));
    if (e.state === "running") button.append(text("span", "hx-did-totals hx-elapsed", `running ${elapsed(Date.now() - e.at)}`, { "data-at": String(e.at) }));
    else button.append(text("span", "hx-did-totals", [
      // (A search's nodes and edges are its whole drawing's.)
      e.op === "graph.find" && !e.error ? null : outcome(e), duration(e.ms)].filter(Boolean).join(" · ")));
    li.append(button);
    if (e.state === "running" && cancellable(e)) {
      const cancel = text("button", "hx-link hx-cancel", "Cancel", { type: "button", tabindex: "-1", "aria-label": `Cancel: ${words}` });
      cancel.addEventListener("click", () => cancelEntry(e, cancel));
      const actions = el("div", "hx-actions");
      actions.append(cancel);
      li.append(actions);
    }
    if (isOpen) li.append(theSql(e.summary ?? "", { id: `hx-${key}`, error: e.error && e.error !== "cancelled" ? e.error : null, show: e.error || e.state === "running" ? null : () => focusEntry(e) }));
    return li;
  }
  /** `sql` as it ran, with Copy, and `show` (its result on the canvas) where there is one. */
  function theSql(sql, { id, error = null, show = null }) {
    const box = el("div", "hx-sql", { id });
    box.append(text("pre", "hx-sql-code", sql.trim(), { tabindex: "0", "aria-label": "Its SQL" }));
    if (error) box.append(text("p", "hx-error", error));
    const actions = el("div", "hx-actions");
    actions.append(
      actionButton("Copy", "", async (b) => {
        const done = await toClipboard(sql.trim());
        b.textContent = done ? "Copied" : "Could not copy";
        say(done ? "Copied its SQL" : "Could not copy it");
        setTimeout(() => (b.textContent = "Copy"), 1600);
      }),
    );
    if (show) actions.append(actionButton("Show the result", "", show));
    box.append(actions);
    return box;
  }

  /** Something an agent ran, on its own account: what its collapsed line gathers. */
  const agentStep = (e) => !ITEMS.has(e.op) && e.client?.kind === "agent" && !mine(e.client);

  /**
   * The log's items, oldest first: {entry}, {entry, drawing} (a query of a
   * person's, with the drawing of its result), or {steps} (what an agent ran
   * with nothing between). A finding comes after the last step it rests on,
   * wherever its draft was posted, and a draft last: it is still being written.
   */
  function logItems() {
    const place = (e) => {
      if (e.proposed) return itemEntry("proposal", e.proposed.id)?.id ?? e.id;
      if (e.op !== "finding") return e.id;
      if (e.finding?.state === "drafting") return Infinity;
      return Math.max(e.id, ...(e.finding?.steps ?? []).filter((id) => entries.has(id)).map((id) => id + 0.5));
    };
    const all = ordered().filter((e) => !(e.op === "proposal" && e.proposal?.state === "applied" && appliedStep(e.proposal)));
    all.sort((a, b) => place(a) - place(b) || a.id - b.id);
    const items = [];
    const queries = new Map();
    // The stage's conversation: what a person ran is under the editor, and in the whole Record.
    if (inStage()) {
      const talk = all.filter((e) => ITEMS.has(e.op) || e.proposed || agentStep(e));
      all.splice(0, all.length, ...talk);
    }
    for (const e of all) {
      const last = items.at(-1);
      if (agentStep(e)) {
        if (last?.steps && last.steps[0].client.id === e.client.id) last.steps.push(e);
        else items.push({ steps: [e] });
        continue;
      }
      const query = e.op === "graph.open" && e.result ? queries.get(e.result) : null;
      if (query && !e.error) {
        // Drawing a result is part of what was asked, not a step of its own.
        query.drawing = e;
        continue;
      }
      const item = { entry: e };
      if (e.op === "query" && e.result) queries.set(e.result, item);
      items.push(item);
    }
    return items;
  }

  function logItem(item) {
    if (item.steps) return inStage() ? didList(item.steps) : stepsLine(item.steps);
    const e = item.entry;
    if (inStage() && e.proposed) {
      // An agent's step the person applied: the same line, credited to both.
      const li = didList([e]);
      const by = author(e.proposed.client);
      by.textContent = `${who(e.proposed.client)} proposed`;
      const applied = author(e.client);
      applied.textContent = `${mine(e.client) ? "you" : who(e.client)} applied`;
      li.querySelector(".hx-meta").replaceChildren(by, sep(), applied, sep(), time(e.at));
      return li;
    }
    const li = e.op === "note" ? noteCard(e) : e.op === "finding" ? findingCard(e) : e.op === "proposal" ? proposalCard(e) : e.op === "query" && (e.result || e.error || e.state === "running") ? queryCard(e, item.drawing) : row(e, 0);
    if (inStage() && e.op === "proposal") {
      // What it would run is tucked away, as what ran is.
      const p = e.proposal;
      const key = `sql-${e.id}`;
      li.querySelector("code.hx-command")?.remove();
      const line = li.querySelector(".hx-command-line");
      if (line && !line.childElementCount) line.remove();
      const actions = li.querySelector(":scope > .hx-actions");
      if (actions && p?.command) {
        const isOpen = opened.has(key);
        const toggle = actionButton("SQL", "hx-link hx-sql-toggle", () => {
          if (!opened.delete(key)) opened.add(key);
          render();
        }, { "aria-expanded": String(isOpen), "aria-controls": isOpen ? `hx-${key}` : null, title: "What it would run" });
        actions.append(toggle);
        if (isOpen) actions.before(theSql(p.command, { id: `hx-${key}` }));
      }
    } else if (e.op === "proposal" && li.querySelector(".hx-act")) {
      // What it runs, and its buttons, on one line.
      const command = li.querySelector(".hx-command-line") ?? li.querySelector(".hx-command");
      if (command) li.querySelector(":scope > .hx-actions").prepend(command);
    }
    if (li.classList.contains("hx-card") && !li.classList.contains("hx-line")) li.prepend(text("span", "hx-disc hx-card-disc", initials(e.client?.name), { "aria-hidden": "true" }));
    return li;
  }

  /** A query, as the log shows it: who and when, its code, and what it gave. */
  function queryCard(e, drawing) {
    const li = row(e, 0);
    li.classList.add("hx-query");
    const button = li.querySelector(".hx-row");
    const body = el("span", "hx-body");
    const head = el("span", "hx-meta");
    head.append(author(e.client), sep(), time(e.at), sep(), text("span", "", "query"));
    const code = text("code", "hx-code", (e.summary ?? "").trim());
    body.append(head, code);
    if (e.state === "running") body.append(text("span", "hx-counts hx-elapsed", `running ${elapsed(Date.now() - e.at)}`, { "data-at": String(e.at) }));
    else {
      const drawn = drawing && typeof drawing.nodes === "number" ? `drawn as ${count(drawing.nodes, "node")}` : null;
      body.append(text("span", "hx-counts", [outcome(e), drawn, duration(e.ms)].filter(Boolean).join(" · ")));
    }
    if (e.error && e.error !== "cancelled") body.append(text("span", "hx-error", e.error));
    button.replaceChildren(text("span", "hx-disc", initials(e.client?.name), { "aria-hidden": "true" }), body);
    return li;
  }

  /** What `steps` read of the humans', in words: "read your note and selection"; null for nothing. */
  function readWords(steps) {
    const notes = steps.flatMap((e) => e.read?.notes ?? []).map((id) => entries.get(id)).filter(Boolean);
    const selection = steps.some((e) => e.read?.selection || readsSelection(e));
    // "Your" is this page's human's; another's are "the".
    const whose = notes.length && !notes.every((n) => mine(n.client)) ? "the" : "your";
    const what = [notes.length === 1 ? "note" : notes.length ? `${notes.length} notes` : null, selection ? "selection" : null].filter(Boolean);
    return what.length ? `read ${whose} ${what.join(" and ")}` : null;
  }

  /** The agents that read note `e`, by name: the workspace says it on the note, the log beside their steps. */
  const readersOf = (e) => [...new Set(ordered().filter((r) => isRead(r) && r.read?.notes?.includes(e.id)).map((r) => who(r.client)))];

  /** An agent has read something and run nothing yet: the head its steps will come under. */
  function readLine(e, key, words) {
    const li = el("li", "hx-item depth-0 hx-read-item by-agent", { "data-id": key, "data-op": "read" });
    const head = el("span", "hx-meta");
    head.append(author(e.client), sep(), time(e.at), sep(), text("span", "hx-read", words ?? "read the Record"));
    li.append(text("span", "hx-disc", initials(e.client?.name), { "aria-hidden": "true" }), head);
    return li;
  }

  /** What an agent ran in a row, as one line that opens to its entries. */
  function stepsLine(steps) {
    const first = steps[0];
    const key = `steps-${first.id}`;
    const words = readWords(steps);
    steps = steps.filter((e) => !isRead(e));
    if (!steps.length) return readLine(first, key, words);
    const isOpen = opened.has(key);
    const running = steps.findLast((e) => e.state === "running");
    const failed = steps.filter((e) => e.error).length;
    const ms = steps.reduce((sum, e) => sum + (e.ms ?? 0), 0);
    const li = el("li", `hx-item depth-0 hx-steps-item by-${actor(first.client)}`, { "data-id": key, "data-op": "steps" });
    if (running) li.classList.add("running");
    if (steps.at(-1).id > shownUpTo && shownUpTo > 0) li.classList.add("new");
    // Reading the selection is where its answer starts: said beside its name.
    const told = steps.filter((e) => !readsSelection(e));
    // What it computed and drew; the tables it looked things up in are in the steps.
    const made = told.filter((e) => /^\s*\./.test(e.summary ?? "") || e.op !== "query" || callIn(e.summary ?? "") || /\bgraph_table\s*\(/i.test(e.summary ?? ""));
    const names = (made.length ? made : told.length ? told : steps).map(stepName).filter((name, i, all) => all.indexOf(name) === i);
    const head = el("span", "hx-meta");
    head.append(author(first.client), sep(), time(first.at));
    if (words) head.append(sep(), text("span", "hx-read", words));
    const button = el("button", "hx-row hx-steps-toggle", { type: "button", tabindex: "-1", "data-key": key, "aria-expanded": String(isOpen), "aria-controls": isOpen ? `hx-${key}` : null });
    const line = el("span", "hx-steps-line");
    line.innerHTML = ICON.chevron;
    const totals = el("span", "hx-steps-totals");
    totals.append(count(steps.length, "step"), " · ");
    if (running) totals.append(text("span", "hx-elapsed", `running ${elapsed(Date.now() - running.at)}`, { "data-at": String(running.at) }));
    else totals.append(duration(ms));
    if (failed) totals.append(" · ", text("span", "hx-steps-failed", `${failed} failed`));
    line.append(text("code", "hx-steps-names", names.join(" · ")), totals);
    button.setAttribute("aria-label", `${who(first.client)} ${words ? `${words}, and ` : ""}ran ${count(steps.length, "step")}: ${names.join(", ")}${running ? ", running" : `, in ${duration(ms)}`}${failed ? `, ${failed} failed` : ""}, at ${clockFull(first.at)}`);
    button.title = isOpen ? "Close the steps" : "Show each step";
    const body = el("span", "hx-body");
    body.append(head, line);
    button.append(text("span", "hx-disc", initials(first.client?.name), { "aria-hidden": "true" }), body);
    li.append(button);
    if (running && !isOpen && cancellable(running)) {
      const cancel = text("button", "hx-link hx-cancel", "Cancel", { type: "button", tabindex: "-1", "aria-label": `Cancel ${shorten(running.summary ?? "", 40)}, run by ${who(running.client)}` });
      cancel.addEventListener("click", () => cancelEntry(running, cancel));
      const actions = el("div", "hx-actions hx-run-actions");
      actions.append(cancel);
      li.append(actions);
    }
    if (isOpen) {
      const sub = el("ol", "hx-children hx-steps", { id: `hx-${key}`, "aria-label": `${who(first.client)}'s steps` });
      sub.append(...steps.map((e) => row(e, 1)));
      li.append(sub);
    }
    return li;
  }

  /** In the log, focus `e`: it is marked, and the canvas shows what it points at. The human's act only. */
  function focusEntry(e, view = null) {
    if (follow) return follow.focusEntry(e, view);
    focusedId = e?.id ?? null;
    keepShown(e);
    render();
    // The one that gathers tells those that follow it; they draw themselves alone.
    if (!follow) for (const draw of data.followers) draw();
    return e ? onFocus?.(e, view) : undefined;
  }
  /** Name `e` as what the canvas shows, which it does already (a preview, an applied step). */
  function markFocus(e, view = "graph") {
    if (!e) return;
    focusedId = e.id;
    keepShown(e);
    schedule();
    onFocus?.(e, view, { shown: true });
  }
  /** The latest entry of this page's own that `fits`. */
  const myLast = (fits) => ordered().findLast((e) => mine(e.client) && fits(e));

  /** Whether this page may stop a running entry: its own, or an agent's (§4.8: a human stops an agent's). */
  function cancellable(e) {
    if (mine(e.client)) return session.canCancel;
    return e.client?.kind === "agent" && paired.me?.kind !== "agent" && paired.capable("pause");
  }
  async function cancelEntry(e, button) {
    button.disabled = true;
    button.textContent = "Cancelling…";
    try {
      if (mine(e.client)) await session.cancel();
      else await paired.stop(e.client.id);
      say(`Cancelling ${who(e.client) === "You" ? "your" : `${who(e.client)}'s`} ${kind(e)}`);
    } catch (err) {
      say(`Could not cancel: ${err.message}`);
    }
  }

  /** A note: its author's disc, who and when, its text and what it is about. */
  function noteCard(e) {
    const key = String(e.id);
    const note = e.note ?? { text: e.summary };
    const li = el("li", `hx-item depth-0 hx-note by-${actor(e.client)}`, { "data-id": key, "data-op": "note" });
    if (e.id > shownUpTo && shownUpTo > 0) li.classList.add("new");
    const read = inLog() ? [] : readersOf(e);
    const button = el("button", "hx-row", { type: "button", tabindex: "-1", "data-key": key });
    button.setAttribute("aria-label", `${spoken(e)}${note.anchor ? `, ${anchorWords(note.anchor, e.client)}` : ""}${read.length ? `, read by ${read.join(", ")}` : ""}, at ${clockFull(e.at)}`);
    const disc = text("span", "hx-disc", initials(e.client?.name), { "aria-hidden": "true" });
    const body = el("span", "hx-body");
    const head = el("span", "hx-meta");
    head.append(author(e.client), sep(), time(e.at), sep(), text("span", "", "note"));
    if (read.length) head.append(sep(), text("span", "hx-read", `read by ${read.join(", ")}`));
    body.append(head, text("span", "hx-note-text", note.text ?? ""));
    if (note.anchor) {
      const chip = el("span", "hx-chip hx-on");
      chip.innerHTML = ICON.ring;
      chip.append(text("span", "", anchorWords(note.anchor, e.client)));
      body.append(chip);
    }
    button.append(disc, body);
    li.append(button);
    return li;
  }

  /** What a note is about, in words: Denver International Airport · on your map. */
  function anchorWords(anchor, client = paired.me) {
    if (anchor.selection) return `${selectedWords(anchor.selection)} · ${graphWords(anchor.selection.graph, client)}`;
    if (anchor.finding) {
      const f = itemEntry("finding", anchor.finding)?.finding;
      return `on the finding${f?.claim ? ` · ${shorten(f.claim, 48)}` : ""}`;
    }
    if (anchor.proposal) {
      const p = itemEntry("proposal", anchor.proposal)?.proposal;
      return `on the proposal${p?.summary ? ` · ${shorten(p.summary, 48)}` : ""}`;
    }
    if (anchor.result) return `on ${anchor.result}`;
    return "on something";
  }

  /** A selection ({graph, nodes, keys?}) in words: its node's name (else its key), or how many. */
  function selectedWords({ graph, nodes = [], keys }) {
    if (nodes.length === 1) {
      const name = results?.nodeName?.(graph, nodes[0]) ?? keys?.[0];
      // (A number alone would not say what it is.)
      return name === undefined ? count(1, "node") : /^\d+$/.test(name) ? `node ${name}` : name;
    }
    return count(nodes.length, "node");
  }
  /** Where a graph tab is, in words: "on your map", or in the tab by its title. */
  function graphWords(id, client) {
    const g = paired.graph(id);
    if (!g) return `on ${mine(client) ? "your" : `${who(client)}'s`} selection`;
    if (g.owner && mine(g.owner) && paired.graphs.filter((x) => mine(x.owner)).length === 1) return "on your map";
    return `in “${shorten(results?.titleOf?.(id) ?? g.title ?? id, 32)}”`;
  }

  /** A card's head: a small-caps label, and who and when on the right. */
  function cardHead(label, right) {
    const head = el("span", "hx-card-head");
    head.append(text("span", "hx-kicker", label));
    if (right) head.append(right);
    return head;
  }
  const whoWhen = (e) => {
    const span = el("span", "hx-who-when");
    span.append(author(e.client), sep(), time(e.at));
    if (inLog() && focusedId === e.id) span.append(sep(), text("span", "", "shown in canvas"));
    return span;
  };
  const actionButton = (label, className, fn, attrs = {}) => {
    const b = text("button", `hx-act ${className}`, label, { type: "button", tabindex: "-1", ...attrs });
    b.addEventListener("click", (ev) => {
      ev.stopPropagation();
      fn(b);
    });
    return b;
  };

  /** A finding's key number, as its card heads with it: [the number and what it is], or nothing. */
  function keyNumber(f) {
    if (!f.figure?.value) return [];
    const span = el("span", "hx-key");
    span.append(text("span", "hx-key-value", f.figure.value), " ", text("span", "hx-key-label", f.figure.label ?? ""));
    return [span];
  }

  /** A finding, as its state shows it (H3). */
  function findingCard(e) {
    const key = String(e.id);
    const f = e.finding ?? { state: "new", claim: e.summary, steps: [] };
    const steps = f.steps ?? [];
    const li = el("li", `hx-item depth-0 hx-card hx-finding by-${actor(e.client)} state-${f.state}`, { "data-id": key, "data-op": "finding", "data-finding": f.id ?? "" });
    if (e.id > shownUpTo && shownUpTo > 0) li.classList.add("new");
    const button = el("button", "hx-row", { type: "button", tabindex: "-1", "data-key": key });
    button.setAttribute("aria-label", `${spoken(e)}, at ${clockFull(e.at)}`);
    const actions = el("div", "hx-actions");
    const authorName = who(e.client);
    switch (f.state) {
      case "drafting": {
        const last = entries.get(steps.at(-1));
        const word = last?.summary?.trim().split(/\s+/)[0] ?? "";
        button.append(
          cardHead("Finding · drafting", whoWhen(e)),
          el("span", "hx-skeleton", { "aria-hidden": "true" }),
          el("span", "hx-skeleton short", { "aria-hidden": "true" }),
          text("span", "hx-foot", steps.length ? `step ${steps.length}${word ? ` · ${word}` : ""}` : "starting"),
        );
        li.append(button);
        return li;
      }
      case "dismissed": {
        button.append(text("span", "hx-struck", f.claim || e.summary || "A finding"));
        li.classList.add("hx-line");
        li.append(button, actions);
        actions.append(actionButton("Undo", "hx-link", () => act(() => paired.setFinding(f.id, { state: "new" }), "Undone: the finding is new again")));
        return li;
      }
      case "kept": {
        const keeper = f.kept_by;
        const by = text("span", `hx-kept-by ${actor(keeper)}`, `by ${mine(keeper) ? "you" : (keeper?.name ?? "someone")}`);
        button.append(cardHead("Finding", by), ...keyNumber(f), text("span", "hx-claim", f.claim), text("span", "hx-foot", `${authorName} found it · ${count(steps.length, "step")}`));
        li.append(button);
        return li;
      }
      case "opened": {
        button.append(cardHead("Finding", whoWhen(e)), ...keyNumber(f), text("span", "hx-claim", f.claim));
        li.append(button);
        const more = el("div", "hx-card-more");
        if (f.body) more.append(text("p", "hx-card-body", f.body));
        if (steps.length) {
          const evidence = el("ol", "hx-evidence", { "aria-label": "Its steps" });
          for (const id of steps) {
            const s = entries.get(id);
            const item = el("li", "");
            const parts = [text(inStage() ? "span" : "code", "", !s ? `entry ${id}` : inStage() ? didWords(s, paired.graph(s.graph)?.title) : inLog() ? evidenceOf(s) : s.summary), text("span", "hx-figure", !s ? "gone from the Record" : inLog() ? outcome(s) : [outcome(s), duration(s.ms)].filter(Boolean).join(" · "))];
            if (inLog() && s) {
              // In the log, each step it rests on opens in the canvas.
              const show = el("button", "hx-evidence-step", { type: "button", tabindex: "-1", title: `Show in the canvas (${[outcome(s), duration(s.ms)].filter(Boolean).join(", ")}):\n${s.summary ?? ""}`, "aria-current": focusedId === s.id ? "true" : null });
              show.append(...parts);
              show.addEventListener("click", () => focusEntry(s));
              item.append(show);
            } else item.append(...parts);
            evidence.append(item);
          }
          more.append(evidence);
        }
        li.append(more, actions);
        actions.append(
          actionButton("Keep", "solid", () => act(() => paired.setFinding(f.id, { state: "kept" }), `Kept: ${f.claim}`)),
          actionButton("Dismiss", "", () => act(() => paired.setFinding(f.id, { state: "dismissed" }), "Dismissed the finding")),
          actionButton("Replay", "", () => replay(f), { title: `Put its steps in the ${inLog() && !inStage() ? "composer" : "editor"}, to run them again` }),
          actionButton("Copy as SQL", "", () => copy(reproduces(f), f)),
          actionButton("Reply with a note", "hx-link", () => reply({ finding: f.id })),
        );
        return li;
      }
      default: {
        // new: unread, until a human opens it.
        const right = whoWhen(e);
        button.append(cardHead("Finding", right), ...keyNumber(f), text("span", "hx-claim", f.claim), text("span", "hx-foot", `${count(steps.length, "step")}${f.graph ? " · snapshot" : ""}`));
        li.append(el("span", "hx-unread", { "aria-hidden": "true" }), button, actions);
        actions.append(actionButton("Open →", "hx-link hx-open", () => openFinding(f)));
        return li;
      }
    }
  }

  /** A proposal, as its state shows it (H3). */
  function proposalCard(e) {
    const key = String(e.id);
    const p = e.proposal ?? { state: "pending", summary: e.summary };
    const li = el("li", `hx-item depth-0 hx-card hx-proposal by-${actor(e.client)} state-${p.state}`, { "data-id": key, "data-op": "proposal", "data-proposal": p.id ?? "" });
    if (e.id > shownUpTo && shownUpTo > 0) li.classList.add("new");
    const button = el("button", "hx-row", { type: "button", tabindex: "-1", "data-key": key });
    button.setAttribute("aria-label", `${spoken(e)}, at ${clockFull(e.at)}`);
    const actions = el("div", "hx-actions");
    const authorName = who(e.client);
    const head = (words) => {
      const h = el("span", "hx-card-head");
      const disc = text("span", "hx-disc small", initials(e.client?.name), { "aria-hidden": "true" });
      const line = el("span", "hx-meta");
      const by = author(e.client);
      by.textContent = `${authorName} proposes`;
      line.append(by, sep(), time(e.at));
      if (words) line.append(sep(), text("span", "", words));
      h.append(disc, line);
      return h;
    };
    switch (p.state) {
      case "declined": {
        li.classList.add("hx-line");
        button.append(text("span", "hx-struck", p.summary || e.summary));
        li.append(button, actions);
        actions.append(actionButton("Undo", "hx-link", () => act(() => paired.restore(p.id), "Undone: the proposal is back")));
        return li;
      }
      case "withdrawn": {
        // Its author took it back: one line, and nothing to press.
        li.classList.add("hx-line");
        const line = el("span", "hx-meta");
        const by = author(e.client);
        by.textContent = `${authorName} withdrew`;
        line.append(by);
        button.append(line, text("span", "hx-struck", p.summary || e.summary));
        li.append(button);
        return li;
      }
      case "applied": {
        // Its step's entry is not here (the Record dropped it): a line says what became of it.
        li.classList.add("hx-line");
        const line = el("span", "hx-meta");
        const by = author(e.client);
        by.textContent = `${authorName} proposed`;
        const decided = author(p.decided_by);
        decided.textContent = `${mine(p.decided_by) ? "you" : who(p.decided_by)} applied`;
        line.append(by, sep(), decided);
        button.append(text("span", "hx-statement", ""), line);
        button.firstChild.append(text("code", "", p.command ?? ""));
        li.append(button);
        return li;
      }
      case "stale": {
        button.append(text("span", "hx-warn", "Out of date · the graph changed"), text("span", "hx-summary muted", p.summary), text("code", "hx-command muted", p.command ?? ""));
        li.append(button, actions);
        actions.append(
          actionButton(`Ask ${authorName} to redo`, "", () => act(() => paired.note(REDO, { proposal: p.id }), `Asked ${authorName} to redo it`)),
          actionButton("Dismiss", "", () => act(() => paired.decline(p.id), "Dismissed the proposal")),
        );
        return li;
      }
      case "previewing": {
        const counts = previews.get(p.id);
        button.append(head("previewing in canvas"), text("span", "hx-summary", p.summary));
        const cmd = el("span", "hx-command-line");
        cmd.append(text("code", "hx-command", p.command ?? ""));
        if (counts) cmd.append(text("span", "hx-delta", `${signed(counts.nodes)} nodes · ${signed(counts.edges)} edges · ghosted`));
        button.append(cmd);
        li.append(button, actions);
        actions.append(
          actionButton("Apply", "solid agent", () => apply(p)),
          actionButton("Dismiss", "", () => decline(p)),
          // In the log, the canvas beside it has the banner's Exit preview.
          ...(inLog() ? [] : [actionButton("End preview", "hx-link", () => endPreview(p), { title: "End the preview (Esc)" })]),
        );
        return li;
      }
      default: {
        button.append(head(), text("span", "hx-summary", p.summary), text("code", "hx-command", p.command ?? ""));
        li.append(button, actions);
        actions.append(actionButton("Preview", "", () => preview(p)), actionButton("Apply", "solid agent", () => apply(p)), actionButton("Dismiss", "", () => decline(p)));
        return li;
      }
    }
  }

  // ---------------------------------------------------------------- acts

  /** Run an act of the human's, saying `done` when it has; a refusal is said. */
  async function act(fn, done) {
    try {
      await fn();
      if (done) say(done);
    } catch (e) {
      say(`Could not: ${e.message}`);
    }
  }

  /** Show graph tab `graph`, where the Results panel can. */
  function showGraph(graph) {
    if (!graph) return false;
    if (typeof results?.showGraph === "function") {
      try {
        results.showGraph(graph);
        return true;
      } catch (e) {
        console.warn(`showGraph ${graph}: ${e.message}`);
      }
    }
    return false;
  }

  function openFinding(f) {
    if (follow) return follow.acts.openFinding(f);
    act(() => paired.setFinding(f.id, { state: "opened" }), `Opened the finding: ${f.claim}`);
    if (inLog()) return void focusEntry(itemEntry("finding", f.id));
    showGraph(f.graph);
  }

  /** The entries a finding's steps are, oldest first. */
  const stepsOf = (f) => (f.steps ?? []).map((id) => entries.get(id)).filter(Boolean);

  /**
   * What reproduces a finding's steps: the steps, and for a graph step, its
   * drawing and the steps before it there, without which it cannot run.
   */
  function reproduces(f) {
    const need = new Set(stepsOf(f));
    for (const s of [...need])
      if (s.op === "graph.explore" && s.drawing) for (const e of entries.values()) if (e.drawing === s.drawing && e.id < s.id && (e.op === "graph.open" || e.op === "graph.explore")) need.add(e);
    // A bare `.graph` draws a result: its query comes with it.
    for (const e of [...need]) if (e.op === "graph.open" && queryOf(e)) need.add(queryOf(e));
    return [...need].sort((a, b) => a.id - b.id);
  }

  function replay(f) {
    if (follow) return follow.acts.replay(f);
    const { script } = scriptOf(reproduces(f));
    if (!script) return say("Nothing to replay: its steps have gone from the Record");
    if (inLog() && !inStage()) {
      compose(script.trimEnd());
      say("Its steps are in the composer");
    } else if (window.ursaConsole?.editor?.insert) {
      if (inStage()) window.ursaConsole.layout.showTab("sql");
      window.ursaConsole.editor.insert(script.trimEnd(), inStage() ? { statement: true } : {});
      say("Its steps are in the editor");
    } else {
      input.value = script.split("\n")[0];
      input.focus();
    }
  }

  async function preview(p) {
    if (follow) return follow.acts.preview(p);
    try {
      let counts;
      if (typeof results?.previewProposal === "function") counts = await results.previewProposal(p);
      else counts = await paired.preview(p.id);
      previewing = p.id;
      if (counts && typeof counts.nodes === "number") previews.set(p.id, { nodes: counts.nodes, edges: counts.edges });
      if (inLog()) markFocus(itemEntry("proposal", p.id));
      // (A `.graph` proposal's preview is in a tab of its own, shown already.)
      else if (p.graph && !/^\s*\.graph\b/i.test(p.command ?? "")) showGraph(p.graph);
      say(`Previewing: ${p.summary}${counts ? `, ${signed(counts.nodes)} nodes and ${signed(counts.edges)} edges` : ""}. Esc ends it`);
      schedule();
    } catch (e) {
      say(`Could not preview: ${e?.message ?? e}`);
    }
  }
  async function endPreview(p = null) {
    if (follow) return follow.acts.endPreview(p);
    const id = p?.id ?? previewing ?? [...paired.proposals.values()].find((x) => x.state === "previewing")?.id;
    previewing = null;
    if (typeof results?.exitPreview === "function") {
      try {
        await results.exitPreview();
      } catch (e) {
        console.warn(`exitPreview: ${e.message}`);
      }
    }
    // The session's state too, if the Results panel left it previewing.
    if (id && paired.proposals.get(id)?.state === "previewing") await paired.preview(id, false).catch(() => {});
    say("Ended the preview");
  }
  async function apply(p) {
    if (follow) return follow.acts.apply(p);
    try {
      if (typeof results?.applyProposal === "function") await results.applyProposal(p);
      else await paired.apply(p.id);
      previewing = null;
      if (inLog()) markFocus(appliedStep(p));
      say(`Applied: ${p.summary}`);
    } catch (e) {
      say(`Could not apply: ${e.message}`);
    }
  }
  async function decline(p) {
    if (follow) return follow.acts.decline(p);
    if (p.state === "previewing" || previewing === p.id) await endPreview(p);
    act(() => paired.decline(p.id), "Dismissed the proposal");
  }

  // Esc ends a preview this page started: in the Record, or anywhere that has not taken it.
  document.addEventListener("keydown", (ev) => {
    if (follow || ev.key !== "Escape" || ev.defaultPrevented || !previewing) return;
    const t = ev.target;
    if (t?.closest?.("input, textarea, [contenteditable], dialog, .cm-editor") && !mount.contains(t)) return;
    ev.preventDefault();
    endPreview();
  });

  // ---------------------------------------------------------------- the offer

  /** What choosing `e` offers when its result is not shown here: run again, edit. */
  function offer(e) {
    const key = String(e.id);
    const box = el("div", "hx-offer", { id: `hx-offer-${key}`, role: "group", "aria-label": "What to do with it" });
    const target = runnable(e);
    const why = el("p", "hx-offer-text");
    why.textContent = reason(e);
    box.append(why);
    const buttons = el("div", "hx-offer-buttons");
    if (target) {
      const again = el("button", "tool-button primary hx-again", { type: "button" });
      again.innerHTML = `${ICON.again}<span>Run again</span>`;
      again.addEventListener("click", () => runAgain(e));
      buttons.append(again);
      if (window.ursaConsole?.editor?.insert) {
        const edit = el("button", "tool-button hx-edit", { type: "button" });
        edit.innerHTML = `${ICON.edit}<span>Put in the editor</span>`;
        edit.addEventListener("click", () => {
          close();
          window.ursaConsole.editor.insert(target.text, { statement: true });
        });
        buttons.append(edit);
      }
    }
    const dismiss = text("button", "tool-button hx-dismiss", "Close", { type: "button" });
    dismiss.addEventListener("click", () => close(true));
    buttons.append(dismiss);
    box.append(buttons);
    box.addEventListener("keydown", (ev) => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        close(true);
      }
    });
    return box;
  }

  /** Why an entry offers to run again. */
  function reason(e) {
    const q = queryOf(e);
    if (e.error === "cancelled") return "It was cancelled.";
    if (e.error) return `It failed: ${e.error}`;
    if (e.op === "query" && e.result) return `${e.result} is not open in this page: it was closed, dropped from the session, or run elsewhere.`;
    if (e.op.startsWith("graph.")) return q ? `Its drawing has gone, and ${q.result} is not open in this page.` : "Its drawing has gone.";
    return "It ran in the session: run it again here to see what it gives.";
  }

  /** The query entry a drawing, or a step, drew from. */
  function queryOf(e) {
    let open = e;
    if (e.op !== "graph.open" && e.op.startsWith("graph.")) open = ordered().find((x) => x.op === "graph.open" && x.drawing && x.drawing === e.drawing) ?? null;
    if (!open?.result) return null;
    return ordered().find((x) => x.op === "query" && x.result === open.result) ?? null;
  }

  /** What running `e` again runs: {text}, or null. */
  function runnable(e) {
    if (e.op === "query" || e.op === "feed" || e.op === "sources.attach") return { text: e.summary };
    const q = queryOf(e);
    return q ? { text: q.summary } : null;
  }

  async function runAgain(e) {
    if (follow) return follow.acts.runAgain(e);
    const target = runnable(e);
    close();
    if (!target) return;
    if (inLog()) return void (await execute(target.text).catch((err) => say(`Could not: ${err.message}`)));
    const t = target.text.trim();
    if (t.startsWith(".")) {
      await session.run("feed", { line: t }, { label: shorten(t, 40) }).catch(() => {});
      return;
    }
    if (typeof window.ursaConsole?.run === "function") {
      const r = await window.ursaConsole.run(t);
      // A drawing's or a step's: show its graph again.
      if (e.op.startsWith("graph.") && r?.tab?.graph) r.tab.show("graph");
    } else {
      await session.run("query", { sql: t, rows: 0 }, { label: shorten(t, 40) }).catch(() => {});
    }
  }

  function close(refocus = false) {
    const was = offering;
    offering = null;
    render();
    if (refocus && was) list.querySelector(`.hx-row[data-key="${was}"]`)?.focus();
  }

  // ---------------------------------------------------------------- render

  /** Where the list's end is read from: its last item's top, in the stage, where that is taller than what is seen. */
  function endAt() {
    const end = scroller.scrollHeight - scroller.clientHeight;
    const last = inStage() && which !== "yours" ? list.lastElementChild : null;
    if (!last) return end;
    return Math.min(end, scroller.scrollTop + last.getBoundingClientRect().top - scroller.getBoundingClientRect().top - 4);
  }
  const atEnd = () => scroller.scrollTop > endAt() - 24;
  const toEnd = () => (scroller.scrollTop = endAt());

  function render() {
    if (follow) highest = Math.max(0, ...entries.keys());
    const focused = mount.contains(document.activeElement) && list.contains(document.activeElement) ? document.activeElement : null;
    const focusKey = focused?.closest(".hx-item")?.dataset.id ?? null;
    const focusWasRow = focused?.classList.contains("hx-row");
    const focusLabel = focused && !focusWasRow ? focused.textContent : null;
    const atBottom = which !== "yours" && atEnd();
    const top = inLog() || which === "yours" ? [] : tree();
    const build = (nodes, depth, into) => {
      for (const n of nodes) {
        const e = n.entry;
        const li = e.op === "note" ? noteCard(e) : e.op === "finding" ? findingCard(e) : e.op === "proposal" ? proposalCard(e) : row(e, depth);
        if (n.children.length) {
          const what = e.op === "graph.open" ? `Steps of drawing ${e.drawing ?? ""}` : `Drawings of ${e.result ?? "it"}`;
          const sub = el("ol", "hx-children", { "aria-label": what.trim() });
          build(n.children, depth + 1, sub);
          li.append(sub);
        }
        into.append(li);
      }
    };
    const fresh = document.createDocumentFragment();
    if (which === "yours") fresh.append(...yours().map(yoursItem));
    else if (inLog()) {
      // An applied proposal is its step from now on, in the canvas too.
      const was = entries.get(focusedId);
      const step = was?.proposal?.state === "applied" ? appliedStep(was.proposal) : null;
      if (step) markFocus(step);
      fresh.append(...logItems().map(logItem));
    } else build(top, 0, fresh);
    list.replaceChildren(fresh);
    const marked = follow ? follow.focusedId() : inLog() ? focusedId : null;
    if (marked !== null) list.querySelector(`.hx-row[data-key="${marked}"], .hx-row[data-key="did-${marked}"]`)?.setAttribute("aria-current", "true");
    const n = ordered().filter((e) => !isRead(e)).length;
    const shown = list.querySelectorAll(".hx-item").length;
    empty.hidden = shown > 0;
    list.hidden = shown === 0;
    if (inStage()) empty.innerHTML = askWords();
    else if (which === "yours") empty.innerHTML = "<p>What you run shows here. Choose one to see its result again.</p>";
    else empty.innerHTML = n
      ? `<p class="hx-empty-what">Nothing here</p><p>${filter === "findings" ? "No findings yet: when an agent finds something, it shows here." : "Nothing in the Record is theirs yet."}</p>`
      : `<div class="hx-empty-art" aria-hidden="true">${ICON.query}${ICON.graph}${ICON.step}</div>
         <p class="hx-empty-what">Nothing has run yet</p>
         <p>Queries, graph steps and notes in this session show here as they happen, with who made them: you, another tab, or an agent.</p>`;
    copyButton.disabled = n === 0;
    const from = n ? ordered()[0].at : Date.now();
    const day = new Date(from).toDateString() === new Date().toDateString() ? "today" : new Date(from).toLocaleDateString([], { day: "numeric", month: "short" });
    extent.textContent = n ? `${day} · ${count(n, "entry", "entries")}` : "";
    // The filters: the agent's by its name.
    const agentTab = filters.querySelector('[data-filter="agent"]');
    agentTab.textContent = agentName();
    for (const b of filters.querySelectorAll(".hx-filter")) b.setAttribute("aria-pressed", String(b.dataset.filter === filter));
    // One Tab stop: the focused entry's, else the newest.
    const rows = [...list.querySelectorAll(".hx-row")];
    const stopKey = focusKey ?? current?.dataset.key;
    const keep = rows.find((r) => r.dataset.key === stopKey) ?? rows.at(-1);
    setCurrent(keep ?? null);
    if (focusKey) {
      const item = list.querySelector(`.hx-item[data-id="${focusKey}"]`);
      const sameButton = focusLabel ? [...(item?.querySelectorAll(":scope > .hx-actions button, :scope > .hx-offer button, :scope > .hx-card-more button") ?? [])].find((b) => b.textContent === focusLabel) : null;
      const target = focusWasRow ? item?.querySelector(".hx-row") : (sameButton ?? item?.querySelector(".hx-offer button") ?? item?.querySelector(".hx-row"));
      target?.focus({ preventScroll: true });
    }
    if (atBottom) toEnd();
    faded();
    shownUpTo = Math.max(shownUpTo, highest);
    renderComposer();
    tick();
  }
  /** The conversation with nothing in it: who there is to ask. */
  function askWords() {
    const agents = paired.agents;
    return agents.length
      ? `<p class="hx-empty-what">Ask about this graph</p><p>What you post here, ${agents.length === 1 ? "the agent in this session" : "the agents in this session"} can read, with what you have selected.</p>`
      : `<p class="hx-empty-what">No agent is here yet</p><p>An agent that joins this session reads the notes you post, and what it runs and finds shows here. To work on your own, write SQL.</p>`;
  }
  /** The log fades at its top while there is more above. */
  const faded = () => scroller.classList.toggle("more-above", scroller.scrollTop > 4);
  scroller.addEventListener("scroll", faded, { passive: true });
  // The log stays at its end when its room changes (the composer grows, the window does).
  let ended = true;
  scroller.addEventListener("scroll", () => (ended = atEnd()), { passive: true });
  new ResizeObserver(() => {
    if (inLog() && ended) toEnd();
  }).observe(scroller);
  let current = null;
  /** The highest id drawn so far: newer entries flash once. */
  let shownUpTo = 0;

  // Running entries tick.
  let ticker = null;
  function tick() {
    const running = list.querySelectorAll(".hx-elapsed[data-at]");
    if (!running.length) {
      clearInterval(ticker);
      ticker = null;
      return;
    }
    const update = () => {
      for (const span of list.querySelectorAll(".hx-elapsed[data-at]")) span.textContent = `running ${elapsed(Date.now() - Number(span.dataset.at))}`;
    };
    update();
    ticker ??= setInterval(() => (list.querySelector(".hx-elapsed[data-at]") ? update() : tick()), 100);
  }

  // ---------------------------------------------------------------- filters

  function setFilter(key) {
    filter = key;
    try {
      localStorage.setItem(FILTER_KEY, key);
    } catch {}
    render();
    if (which === "yours") return;
    const label = key === "agent" ? agentName() : FILTERS.find(([k]) => k === key)[1];
    say(`Showing ${key === "all" ? "everything" : label === "You" ? "yours" : key === "findings" ? "the findings" : `${label}'s`}: ${count(list.querySelectorAll(".hx-item").length, "entry", "entries")}`);
  }

  // ---------------------------------------------------------------- choosing

  function choose(e) {
    if (follow) return follow.choose(e.id);
    const key = String(e.id);
    if (inLog()) {
      if (e.op === "finding" && e.finding?.state === "new") return openFinding(e.finding);
      if (e.op === "finding" && e.finding?.state === "drafting") return;
      if (e.op === "proposal" && e.proposal?.state === "previewing") return markFocus(e);
      if (e.state !== "running") focusEntry(e);
      return;
    }
    if (e.op === "finding") {
      const f = e.finding ?? {};
      if (f.state === "new") openFinding(f);
      else if (f.state === "opened" || f.state === "kept") showGraph(f.graph) && say(`Showing the graph of the finding`);
      return;
    }
    if (e.op === "proposal") {
      if (e.proposal?.graph) showGraph(e.proposal.graph);
      return;
    }
    if (e.op === "note") {
      const g = e.note?.anchor?.selection?.graph;
      if (g) showGraph(g);
      return;
    }
    if (e.state === "running") return;
    if (offering === key) return close(true);
    // A query's tab, or a drawing's and a step's: its query's tab, as a graph.
    const q = e.op === "query" ? e : e.op.startsWith("graph.") ? queryOf(e) : null;
    const tab = q && !e.error ? tabOf(q.result) : null;
    if (tab) {
      offering = null;
      if (e.op.startsWith("graph.") && tab.graph) {
        const drawn = results?.drawn();
        tab.show("graph");
        say(drawn?.id === tab.id ? `Showing the graph of ${tab.id}` : `Drawing ${tab.id} again`);
      } else {
        tab.select();
        say(`Showing ${tab.id}`);
      }
      render();
      return;
    }
    // Another tab's graph (paired mode): show it, where the Results panel can.
    if (e.graph && showGraph(e.graph)) return;
    offering = key;
    render();
    list.querySelector(`#hx-offer-${key} .hx-again, #hx-offer-${key} button`)?.focus();
  }

  list.addEventListener("click", (ev) => {
    const button = ev.target.closest(".hx-row");
    if (!button) return;
    if (button.matches(".hx-steps-toggle, .hx-did-line")) {
      const { key } = button.dataset;
      if (!opened.delete(key)) opened.add(key);
      setCurrent(button);
      // Opened where it stands, not scrolled to the log's end.
      const top = scroller.scrollTop;
      render();
      scroller.scrollTop = top;
      if (inStage()) list.querySelector(`.hx-row[data-key="${key}"]`)?.closest(".hx-item").scrollIntoView({ block: "nearest" });
      return;
    }
    const e = entries.get(Number(button.dataset.key));
    if (!e) return;
    setCurrent(button);
    choose(e);
  });

  // However a row gets the keyboard (a click, the arrows, a skip link, a
  // script), it is the Tab stop, and its card's buttons come after it.
  list.addEventListener("focusin", (ev) => {
    if (ev.target.classList?.contains("hx-row") && ev.target !== current) setCurrent(ev.target);
  });

  /** Make `button` the list's Tab stop; its card's buttons follow it in the Tab order. */
  function setCurrent(button) {
    for (const r of list.querySelectorAll(".hx-row")) r.tabIndex = r === button ? 0 : -1;
    const item = button?.closest(".hx-item");
    for (const b of list.querySelectorAll(".hx-actions button, .hx-evidence-step")) b.tabIndex = b.closest(".hx-item") === item ? 0 : -1;
    current = button;
  }

  list.addEventListener("keydown", (ev) => {
    const button = ev.target.closest?.(".hx-row");
    if (ev.key === "Escape" && previewing) {
      ev.preventDefault();
      endPreview();
      return;
    }
    if (!button) return;
    const rows = [...list.querySelectorAll(".hx-row")];
    const at = rows.indexOf(button);
    let next = null;
    if (ev.key === "ArrowDown") next = rows[Math.min(at + 1, rows.length - 1)];
    else if (ev.key === "ArrowUp") next = rows[Math.max(at - 1, 0)];
    else if (ev.key === "Home") next = rows[0];
    else if (ev.key === "End") next = rows.at(-1);
    else if (ev.key === "Escape" && offering) {
      ev.preventDefault();
      close(true);
      return;
    } else return;
    ev.preventDefault();
    setCurrent(next);
    next.focus();
  });

  // ---------------------------------------------------------------- the composer

  /** This page's selection on the graph it shows: {graph, nodes}, or null. */
  function mySelection() {
    if (!paired.me) return null;
    const shown = paired.client(paired.me.id)?.graph;
    // Presence may not have said yet which graph this page shows: then the
    // one graph it has a selection on.
    const graph = shown ?? [...paired.selections].find(([, by]) => by.get(paired.me.id)?.length)?.[0];
    if (!graph) return null;
    const nodes = paired.selections.get(graph)?.get(paired.me.id) ?? [];
    return nodes.length ? { graph, nodes: [...nodes] } : null;
  }

  /** The composer is as tall as its text, up to a limit (the CSS's). */
  function grow() {
    input.style.height = "auto";
    if (input.value) input.style.height = `${input.scrollHeight}px`;
    else input.style.removeProperty("height");
  }

  /** Put `nodes` in `at`, unless they say what it says already: a button drawn again under the pointer loses its click. */
  function fill(at, ...nodes) {
    const next = el("span");
    next.append(...nodes);
    if (at.innerHTML !== next.innerHTML) at.replaceChildren(...next.childNodes);
  }
  const icon = (name) => {
    const t = document.createElement("template");
    t.innerHTML = ICON[name];
    return t.content;
  };

  function renderComposer() {
    grow();
    const can = paired.capable("record");
    const typed = Boolean(input.value.trim());
    if (!typed) forced = null;
    const what = intent(input.value, forced);
    const note = typed && what.kind === "note";
    composer.dataset.kind = typed ? what.kind : "empty";
    // In the stage an empty composer is for a note: the editor is a tab away.
    const post = note || (inStage() && !typed);
    fill(send, text("span", "", post ? "Post" : "Run"), text("kbd", "", post ? "↵" : "⌘↵"));
    send.setAttribute("aria-label", post ? "Post the note" : "Run it");
    send.disabled = !typed || (note && !can);
    input.placeholder = !can ? "SQL or a .command" : !inStage() ? "SQL, a .command, or # a note" : paired.agents.length ? "Ask a question" : "Write a note";
    // Which it is taken for, where it could be either.
    kindSwitch.hidden = !(typed && can && what.ambiguous);
    if (!kindSwitch.hidden) {
      fill(kindSwitch, text("span", "", note ? "a note" : "SQL"), text("span", "hx-kind-other", note ? "run as SQL" : "post as a note"));
      kindSwitch.title = note ? "It reads as a note. Click to run it as SQL (or end it with ;)" : "It reads as SQL. Click to post it as a note (or start it with #)";
      kindSwitch.setAttribute("aria-label", note ? "Taken for a note: run it as SQL instead" : "Taken for SQL: post it as a note instead");
    }
    // What the note replies to.
    anchorChip.hidden = !replyTo;
    if (replyTo) {
      anchorChip.replaceChildren();
      anchorChip.innerHTML = ICON.ring;
      anchorChip.append(text("span", "", anchorWords(replyTo)));
      const drop = el("button", "hx-chip-x", { type: "button", "aria-label": "Not a reply" });
      drop.innerHTML = ICON.close;
      drop.addEventListener("click", () => {
        replyTo = null;
        renderComposer();
        input.focus();
      });
      anchorChip.append(drop);
    }
    // Attach the selection: shown while this page has one on the graph it shows.
    const sel = can && !replyTo ? mySelection() : null;
    attachChip.hidden = !sel;
    if (!sel) attach = false;
    // On a query or a command, the selection has nothing to be attached to.
    attachChip.disabled = typed && !note;
    if (sel) {
      fill(attachChip, icon(attach ? "dot" : "ring"), text("span", "", `attach selection · ${selectedWords(sel)}`));
      attachChip.setAttribute("aria-pressed", String(attach));
      attachChip.title = attach ? "The note will carry your selection: click to leave it off" : "Attach your selection to the note";
    }
    chips.hidden = anchorChip.hidden && attachChip.hidden && kindSwitch.hidden;
  }
  attachChip.addEventListener("click", () => {
    attach = !attach;
    renderComposer();
  });
  kindSwitch.addEventListener("click", () => {
    forced = intent(input.value, forced).kind === "note" ? "sql" : "note";
    renderComposer();
    input.focus();
  });
  input.addEventListener("input", () => {
    problem.hidden = true;
    renderComposer();
  });
  input.addEventListener("keydown", (ev) => {
    // Shift+Enter is a new line; Enter, with ⌘ or Ctrl or alone, runs or posts it.
    if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing) {
      ev.preventDefault();
      submit();
    } else if (ev.key === "Escape" && replyTo) {
      ev.preventDefault();
      ev.stopPropagation();
      replyTo = null;
      renderComposer();
    }
  });
  composer.addEventListener("submit", (ev) => {
    ev.preventDefault();
    submit();
  });

  /** Reply to a finding or proposal: the composer, anchored to it. */
  function reply(anchor) {
    if (follow) return follow.acts.reply(anchor);
    replyTo = anchor;
    if (inStage()) window.ursaConsole.layout.showTab("ask");
    renderComposer();
    input.focus();
  }

  /** Copy `words`; whether it could. */
  async function toClipboard(words) {
    return navigator.clipboard?.writeText(words).then(
      () => true,
      () => false,
    ) ?? false;
  }

  /** Put `text` in the composer, to run or edit; with `run`, run it; with `withSelection`, a note carries the selection. */
  async function compose(value, { run = false, withSelection = false } = {}) {
    input.value = value;
    attach = withSelection;
    renderComposer();
    // (On a phone the keyboard would come up over the answer.)
    if (!(run && inStage())) input.focus();
    if (run) await submit();
  }

  /**
   * Run `value`'s statements, one after another, until one fails: SQL into a
   * result (as the editor runs it), a graph command in the graph pane, another
   * dot-command through `feed`. In the log, the canvas shows the last of them,
   * as running it was the human's act; in the workspace, what a command
   * printed is under its entry. Rejects with the first error.
   */
  async function execute(value) {
    let show = null;
    const all = statements(value);
    for (const s of all) {
      const before = highest;
      /** What it printed, for its entry (which may come after its reply), and the canvas. */
      const keep = (out, fits, id = null) => {
        const e = out ? (entries.get(id) ?? myLast((x) => x.id > before && fits(x))) : null;
        if (!e) return;
        printed.set(e.id, out);
        schedule();
      };
      if (s.params) {
        // With `-- @param` lines (params.js). (The entry of its choices came first.)
        const r = await results.runParams(s.text, inLog() ? { errorShownBy: "log", view: "graph" } : {});
        if (r?.error) throw new Error(r.error.message);
        const e = r?.tab && myLast((x) => x.id > before && (r.tab.id ? x.result === r.tab.id && x.op === "query" : x.op === "graph.open" && x.graph === r.tab.graphTab));
        if (e) show = () => focusEntry(e);
      } else if (!s.command) {
        // The log's canvas opens on the graph, where the result is one.
        const r = await window.ursaConsole.run(s.text, inLog() ? { errorShownBy: "log", view: s === all.at(-1) ? "graph" : "table" } : {});
        if (r?.error) throw Object.assign(new Error(r.error.message), { shown: true });
        const id = r?.tab?.id;
        const e = id && myLast((x) => x.result === id && x.op === "query");
        if (e) show = () => focusEntry(e);
      } else if (results?.isGraphCommand?.(s.text)) {
        const { out } = await results.command(s.text);
        keep(out, (x) => x.op.startsWith("graph."));
        const e = myLast((x) => x.id > before && x.op.startsWith("graph."));
        if (e) show = () => markFocus(e);
        else if (out) show = () => onFocus?.({ op: "feed", summary: s.text, client: paired.me, output: out }, "sql");
      } else {
        const r = await session.run("feed", { line: s.text }, { label: shorten(s.text, 40) });
        const plain = (words) => String(words ?? "").replace(/\x1b\[[0-9;]*m/g, "").replace(/\r/g, "").trimEnd();
        if (plain(r.err)) throw new Error(plain(r.err).replace(/^Error:\s*/, ""));
        // What it printed has no other place to show.
        const out = plain(r.out);
        keep(out, (x) => x.op === "feed", r.entry);
        show = () => {
          focusedId = null;
          schedule();
          return onFocus?.({ op: "feed", summary: s.text, client: paired.me, output: out }, "sql");
        };
      }
    }
    if (inLog()) await show?.();
  }

  async function submit() {
    const what = intent(input.value, forced);
    if (!what.text) return;
    const before = input.value;
    const was = forced;
    input.value = "";
    problem.hidden = true;
    renderComposer();
    // What you post or run is read at the log's end.
    if (inLog()) toEnd();
    try {
      if (what.kind === "note") {
        const selection = attach && !replyTo ? mySelection() : null;
        const anchor = replyTo ?? (selection ? { selection } : undefined);
        // The session has the selection before the note: whoever reads the note may ask for it.
        paired.settleSelection();
        await paired.note(what.text, anchor);
        replyTo = null;
        attach = false;
        say("Posted the note");
      } else {
        await execute(what.text);
      }
    } catch (e) {
      if (!input.value) {
        input.value = before;
        forced = was;
      }
      say(`Could not: ${e.message}`);
      // A query that failed says so in its entry; a command that never ran has none.
      if (!e.shown && inLog()) onFocus?.({ op: "feed", summary: before.trim(), client: paired.me, output: e.message, error: e.message }, "sql");
      else if (!e.shown) {
        problem.textContent = e.message;
        problem.hidden = false;
      }
    }
    renderComposer();
  }

  // ---------------------------------------------------------------- the log's question

  // The session's title (`title`): every page shows it, an agent is told it,
  // and either side may write it. An older server keeps none: then it is this
  // browser's, for the session it was asked of.
  const shared = () => paired.capable("title");
  function showQuestion() {
    // Not under the hands of who is writing it.
    if (document.activeElement === question) return;
    if (shared()) {
      question.value = paired.title;
      question.title = paired.titledBy && !mine(paired.titledBy) ? `Written by ${paired.titledBy.name}` : "";
      return sizeQuestion();
    }
    let kept = null;
    try {
      kept = JSON.parse(localStorage.getItem(QUESTION_KEY) ?? "null");
    } catch {}
    question.value = kept && kept.session === sessionId ? kept.text : "";
    sizeQuestion();
  }
  /** The field is as wide as its text, so that what is in the log follows it. */
  const sizeQuestion = () => {
    // Where the browser fits a field to its text (field-sizing), CSS does.
    if (!CSS.supports("field-sizing", "content")) question.style.width = `${(question.value || question.placeholder).length + 1}ch`;
  };
  let asking = null;
  /** Say the question to the session, now. */
  function ask() {
    clearTimeout(asking);
    asking = null;
    const words = question.value.replace(/\s+/g, " ").trim();
    if (shared() && words !== paired.title) return paired.setTitle(words);
  }
  question.addEventListener("input", () => {
    sizeQuestion();
    if (shared()) {
      clearTimeout(asking);
      asking = setTimeout(ask, 400);
      return;
    }
    try {
      localStorage.setItem(QUESTION_KEY, JSON.stringify({ session: sessionId, text: question.value.trim() }));
    } catch {}
  });
  question.addEventListener("keydown", (ev) => {
    if (ev.key !== "Enter" && ev.key !== "Escape") return;
    ev.preventDefault();
    input.focus();
  });
  question.addEventListener("blur", async () => {
    // What another page wrote meanwhile gives way only to words of this one's.
    if (asking) await ask();
    showQuestion();
  });
  paired.on("title", showQuestion);
  paired.on("connect", showQuestion);

  // ---------------------------------------------------------------- copy as SQL

  /** Copy `from`'s script (the whole Record's by default); `finding` heads it with its claim. */
  async function copy(from = null, finding = null) {
    const source = Array.isArray(from) ? from : ordered();
    let { script, commands } = scriptOf(source);
    if (finding && script) {
      const claim = (finding.claim ?? "").replace(/\s+/g, " ").trim();
      script = `-- finding: ${claim}\n${script}`;
      commands = [`-- finding: ${claim}`, ...commands];
    }
    if (!script) {
      say("Nothing to copy: no statement or graph step has succeeded yet");
      return { script, commands };
    }
    let copied = false;
    try {
      await navigator.clipboard.writeText(script);
      copied = true;
    } catch {
      // Without the clipboard API (a page not focused, an old browser).
      const area = el("textarea", "", { "aria-hidden": "true" });
      area.value = script;
      area.style.cssText = "position:fixed;opacity:0;pointer-events:none";
      document.body.append(area);
      area.select();
      try {
        copied = document.execCommand("copy");
      } catch {}
      area.remove();
    }
    if (!finding) {
      const label = copyButton.querySelector("span");
      label.textContent = copied ? "Copied" : "Could not copy";
      copyButton.classList.toggle("done", copied);
      clearTimeout(copy.timer);
      copy.timer = setTimeout(() => {
        label.textContent = "Copy as SQL";
        copyButton.classList.remove("done");
      }, 1600);
    }
    say(copied ? `Copied a script of ${count(commands.length, "command")}` : "Could not copy the script");
    return { script, commands, copied };
  }
  copyButton.addEventListener("click", () => copy());

  // ---------------------------------------------------------------- the graph pane's commands

  /**
   * The Results panel's commands sink (setCommandsSink): run the pane's
   * command in the pane; the session's `activity` lists it, marked with what
   * asked for it. A view's command for a drawing that has gone is not run.
   */
  async function sink(command, { via, current: stillShown, exec }) {
    if (!stillShown()) {
      say(`Not run: ${command}: its drawing has gone`);
      return false;
    }
    const pending = { command: command.trim().replace(/;\s*$/, ""), via };
    pendingVia.push(pending);
    let r;
    try {
      r = await exec(command);
    } finally {
      // Its entry came before the reply, or none will (the pane ran nothing).
      const at = pendingVia.indexOf(pending);
      if (at >= 0) pendingVia.splice(at, 1);
    }
    return Boolean(r?.ok);
  }

  /** Say `words` politely, once. */
  function say(words) {
    live.textContent = "";
    requestAnimationFrame(() => (live.textContent = words));
  }

  /** Draw the Record for `next`: "workspace" (the panel), "log" (the log beside the canvas) or "stage" (its conversation). */
  function setLayout(next) {
    if (next === layout) return;
    layout = next;
    // (log.css draws a log by this.)
    mount.dataset.drawn = inLog() ? "log" : "panel";
    offering = null;
    list.setAttribute("aria-label", inStage() ? "Conversation: notes, what agents ran, findings and proposals, oldest first" : inLog() ? "Log: queries, agents' steps, notes, findings and proposals, oldest first" : "Record: queries, graph steps, notes, findings and proposals, oldest first");
    showQuestion();
    render();
    // It opens at its end, as it is read.
    toEnd();
  }

  // The Results panel's preview, where it has one: a preview it ends, ends here.
  try {
    if (!follow) results?.on?.("preview", (proposal) => {
      previewing = proposal?.id ?? null;
      schedule();
    });
  } catch {
    // A Results panel without previews.
  }

  mount.dataset.drawn = "panel";
  if (follow) data.followers.add(schedule);
  render();
  if (which === "yours") {
    list.setAttribute("aria-label", "What you ran, newest first");
    scroller.scrollTop = 0;
  }

  return {
    sink,
    // For the Records that follow this one (`follow`).
    data,
    focusEntry,
    focusedId: () => focusedId,
    acts: { openFinding, replay, preview, endPreview, apply, decline, runAgain, reply },
    /** Draw it now: a Record that follows another is not drawn while it is out of sight. */
    refresh: render,
    /** The entries, oldest first. */
    entries: ordered,
    /** The script Copy as SQL copies: {script, commands}. */
    script: () => scriptOf(ordered()),
    copy: () => copy(),
    /** An entry's own script, or a finding's: {script, commands}. */
    scriptOf: (e) => scriptOf(e.op === "finding" ? reproduces(e.finding ?? {}) : [e]),
    get: (id) => entries.get(id) ?? null,
    /** The query a drawing or step drew from, or null. */
    queryOf,
    runAgain,
    setLayout,
    /** Focus an entry the canvas shows already, as `view`. */
    focusShown: markFocus,
    /** Put text in the composer (and run it): the log's editor.insert. */
    compose,
    /** The entry the log's canvas shows, or null. */
    focused: () => entries.get(focusedId) ?? null,
    /** Choose the entry `id`, as a click does. */
    choose: (id) => {
      const e = entries.get(id);
      if (e) choose(e);
    },
    /** Show only `key`'s entries: all, you, agent or findings. */
    filter: (key) => (key === undefined ? filter : setFilter(key)),
    /** The proposal this page previews, or null. */
    previewing: () => previewing,
    element: mount,
  };
}

/** The History panel's name before it was the Record (console.js and the tests use it). */
export const mountHistory = mountRecord;
