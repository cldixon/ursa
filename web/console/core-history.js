// The core's query history: what ran in the session, newest first. One
// pressed goes back in the query box, and runs only when Run is pressed: what
// ran before may have changed the data.
//
// The list is the session's own (`history`, and the `activity` event after
// each request; docs/reference/protocol.md), not the page's: each entry has
// who ran it, when, how long it took and what came back. So another tab's
// queries are in it, and an agent's will be, in the same list.
import { session } from "./session.js";

/** Entries of earlier connections of this page (an example's session is a new one at each), then this one's, by id. */
let before = [];
let entries = new Map();
/** The last entry of what the page itself ran to load its data: that and what came before it is not listed. */
let floor = 0;

const listed = (e) => (e.op === "query" || e.op === "feed") && e.id > floor && e.summary && !/^\s*\./.test(e.summary);
/** A statement as compared: without its end. */
export const bare = (sql) => sql.trim().replace(/;+$/, "").trimEnd();

/** A connection has opened: an example's is a new session, whose entries count from 1 again. Nothing is listed until readHistory(). */
export function newHistory() {
  if (session.own) before = [...before, ...[...entries.values()].filter(listed)];
  entries = new Map();
  floor = Infinity;
}

/** Read the session's list; `loaded`: what ran until now was the page's, loading data. */
export async function readHistory({ loaded = false } = {}) {
  const all = (await session.run("history")).entries;
  for (const e of all) entries.set(e.id, e);
  floor = loaded ? (all.at(-1)?.id ?? 0) : 0;
}

/** What ran, newest first; a statement run again at once is there once, as it last went. */
export function ran() {
  const all = [...before, ...[...entries.values()].filter(listed)];
  return all.filter((e, i) => !all[i + 1] || bare(all[i + 1].summary) !== bare(e.summary)).reverse();
}

/** Call `changed` after each entry that starts or ends. */
export function onHistory(changed) {
  session.onEvent("activity", (e) => {
    entries.set(e.id, e);
    if (listed(e)) changed();
  });
}

/** When an entry ran: the time, with the day where it was not today. */
export function when({ at }) {
  const d = new Date(at);
  const today = d.toDateString() === new Date().toDateString();
  return d.toLocaleString([], { ...(today ? {} : { month: "short", day: "numeric" }), hour: "2-digit", minute: "2-digit" });
}
