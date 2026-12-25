// The language of a scripted agent's script, and what runs it (URSA-90): over
// any engine-client (public/engine-client.js), so that the same script plays
// against `ursa serve` (agent.ts, in Bun) and inside the hosted Console's page
// (demo/, in a browser). Nothing here is Bun's or Node's.
//
// A script is JSON: {name?, about?, steps: [step]}, or just the steps. A
// step is one request:
//
//   {"op": "graph.open", "args": {...}, "say": "why", "pause": 1500,
//    "save": "mine", "expect": "forbidden"}
//
// - `op`, `args`: the request (docs/reference/protocol.md).
// - `pause`: ms to wait after it (default --step-ms, 800; 0 in tests).
// - `save`: keep its result under a name, with `entry` added: the id of the
//   History entry the step made (from its own `activity` event), which is
//   what `finding.post`'s `steps` and a note's anchor name.
// - `expect`: an error kind the step should fail with; it is a failure if it
//   succeeds. Without it, an error stops the script (in a `repeat`, only the
//   round: the next one still runs).
// - `when`: run the step only if this has a value: with "$closed.row.fresh" it
//   is skipped when that is missing, empty, 0 or false, and with
//   "!$closed.row.fresh", when it is not. An array of them must all hold.
//
// Two steps are the script's own, not requests, for an agent that answers:
//
//   {"op": "wait.note", "save": "asked", "args": {"pending": true}}
//   {"op": "repeat", "steps": [step]}
//
// - `wait.note` waits for a human's next note in the Record and saves its
//   entry (`$asked.note.text`, `$asked.note.anchor`, `$asked.client.id`).
//   Notes posted while the agent was busy are kept, in order. With `pending`,
//   a note that was already waiting when the agent joined counts too: the
//   last one, if no agent has written anything since. The note is marked read
//   in the Record (`read`).
// - `repeat` runs its steps over and over, until the session closes (or
//   `rounds` times: `run`'s option, --rounds). A script's `vars` are values
//   saved before its first step, so that a first round can name what the
//   round before saves.
//
// A saved `query` result also has its rows, as objects: `table` (the ones the
// reply sent, at most 1,000) and `row`, the first.
//
// A `query`'s `sql` may be an array of lines, for the script's reader.
//
// In `args`, a string that is all of `$name.path` is replaced by the value
// it names, and `${name.path}` inside a longer string by its text. `me` is
// the agent ({id, name, kind}); `hello` is hello's result. A path is fields
// and `[n]` indices, and `[field=value]` picks the first element whose field
// (a dotted path itself) is that value:
//
//   "$who.clients[kind=human].graph"    the tab the human shows
//   "$found.selected"                   graph.find's node slots, as an array
//   "$towns.table[*].code"              that field of every element
//
// `${format:path}` writes the value for where it goes: `sql` as SQL literals
// (`'DEN'`, or `'DEN', 'ORD'` for an array, NULL for an empty one or none),
// `n` as a number with separators, `and` as a list in words. A noun after `|`
// is counted: `${n:towns.table.length|town}` is "15 towns", or "1 town"; one whose
// plural is not its singular and an s gives both: `|company/companies`.

import type { connect } from "../public/engine-client.js";
import { tableFromIPC } from "apache-arrow";

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

export type Step = { op: string; args?: Record<string, unknown>; say?: string; pause?: number; save?: string; expect?: string; when?: string | string[]; steps?: Step[] };
export type Script = { name?: string; about?: string; needs?: string; vars?: Record<string, unknown>; steps: Step[] };
type Session = ReturnType<typeof connect>;
/** A client in the session: its engine-client, hello's result, and who the session says it is. */
export type Agent = { session: Session; hello: any; me: { id: string; name: string; kind: string } };

/** Every event the session sends (docs/reference/protocol.md, Events). */
export const EVENTS = ["catalog", "activity", "presence", "graphs", "graph", "selection", "finding", "proposal", "title", "notice", "progress"];

/** The value `path` names in `vars`: `who.clients[kind=human].graph`. */
export function lookup(vars: Record<string, unknown>, path: string): unknown {
  let value: any = vars;
  for (const [, field, index] of path.matchAll(/([^.[\]]+)|\[([^\]]+)\]/g)) {
    if (value == null) return undefined;
    if (field !== undefined) value = value[field];
    else if (index === "*") {
      const rest = path.slice(path.indexOf("[*]") + 3);
      return Array.from(value, (item) => lookup({ item }, `item${rest}`));
    } else if (/^\d+$/.test(index)) value = value[Number(index)];
    else {
      const [k, v] = index.split("=");
      value = [...value].find((item: unknown) => String(lookup({ item }, `item.${k}`)) === v);
    }
    if (ArrayBuffer.isView(value) && !(value instanceof DataView)) value = Array.from(value as any);
  }
  return value;
}

const FORMATS: Record<string, (value: any) => string> = {
  sql(value) {
    const one = (v: any): string => (v == null ? "NULL" : typeof v === "number" || typeof v === "boolean" ? String(v) : `'${String(v).replaceAll("'", "''")}'`);
    return Array.isArray(value) ? value.map(one).join(", ") || "NULL" : one(value);
  },
  n: (value) => Number(value ?? 0).toLocaleString("en-US"),
  and: (value) => new Intl.ListFormat("en-US").format([value ?? []].flat().map(String)),
};

/** `${…}`'s text: `path`, `format:path`, `format:path|noun` or `format:path|noun/nouns`. */
function written(what: string, vars: Record<string, unknown>): string {
  const [, format, path, noun] = what.match(/^(?:(sql|n|and):)?([^|]+)(?:\|(.+))?$/)!;
  const value = lookup(vars, path);
  const text = format ? FORMATS[format](value) : String(value);
  if (!noun) return text;
  const [one, many = `${one}s`] = noun.split("/");
  return `${text} ${Number(value) === 1 ? one : many}`;
}

/** `args` with each `$name.path` and `${name.path}` replaced. */
export function fill(args: unknown, vars: Record<string, unknown>): unknown {
  if (typeof args === "string") {
    const whole = args.match(/^\$([A-Za-z_][\w.[\]=*-]*)$/);
    if (whole) {
      const value = lookup(vars, whole[1]);
      if (value == null) throw new Error(`${args} names nothing${whole[1].includes("kind=human") ? " (is a human showing a tab?)" : ""}`);
      return value;
    }
    return args.replace(/\$\{([^}]+)\}/g, (_, what) => written(what, vars));
  }
  if (Array.isArray(args)) return args.map((a) => fill(a, vars));
  if (args && typeof args === "object") return Object.fromEntries(Object.entries(args).map(([k, v]) => [k, fill(v, vars)]));
  return args;
}

/** A query reply's rows as plain objects (64-bit integers as numbers). */
export function rowsOf(arrow: Uint8Array): Record<string, unknown>[] {
  const table = tableFromIPC(arrow);
  const names = table.schema.fields.map((f) => f.name);
  return Array.from(table, (row: any) => Object.fromEntries(names.map((n) => [n, typeof row[n] === "bigint" ? Number(row[n]) : row[n]])));
}

/** Whether a step's `when` holds: the value it names is there, and not empty, 0 or false (with `!`, is not); an array's must all. */
function holds(when: string | string[], vars: Record<string, unknown>): boolean {
  if (Array.isArray(when)) return when.every((w) => holds(w, vars));
  const value = lookup(vars, when.replace(/^!?\$/, ""));
  return (Array.isArray(value) ? value.length > 0 : Boolean(value)) !== when.startsWith("!");
}

/** A short line for a value: a reply's result or an event. */
export function brief(value: any, room = 140): string {
  const text = JSON.stringify(value, (_, v) => (ArrayBuffer.isView(v) ? `<${(v as any).length ?? (v as any).byteLength} ${v.constructor.name}>` : v));
  return text.length > room ? `${text.slice(0, room - 1)}…` : text;
}

/** An event, as one line. */
export function describe(e: any): string {
  const who = (c: any) => (c ? `${c.name ?? "?"}(${c.id ?? "?"})` : "?");
  switch (e.event) {
    case "presence":
      return `presence: ${e.clients.map((c: any) => `${who(c)} ${c.state}${c.doing ? ` "${c.doing.slice(0, 48)}"` : ""}${c.graph ? ` on ${c.graph}` : ""}${c.waiting ? `, ${c.waiting} waiting` : ""}`).join("; ")}`;
    case "activity":
      return `activity ${e.id}: ${who(e.client)} ${e.op} ${e.state}${e.summary ? ` "${e.summary.slice(0, 60)}"` : ""}${e.error ? ` (${e.error})` : ""}`;
    case "graphs":
      return `graphs: ${e.graphs.map((g: any) => `${g.id} ${who(g.owner)} v${g.version} ${g.nodes}n/${g.edges}e`).join(", ")}`;
    case "graph":
      return `graph ${e.graph}: v${e.version} by ${who(e.by)}, ${e.nodes}n/${e.edges}e`;
    case "selection":
      return `selection: ${who(e.client)} in ${e.graph}: [${e.nodes.slice(0, 12).join(", ")}${e.nodes.length > 12 ? ", …" : ""}]`;
    case "finding":
      return `finding ${e.finding.id}: ${e.finding.state} "${e.finding.claim}"`;
    case "title":
      return `title: "${e.title}" by ${who(e.by)}`;
    case "proposal":
      return `proposal ${e.proposal.id}: ${e.proposal.state} "${e.proposal.command}" on ${e.proposal.graph}`;
    default:
      return `${e.event}: ${brief(e, 100)}`;
  }
}

export type Ran = { vars: Record<string, unknown>; failed: string[]; replies: { step: Step; ok: boolean; result?: any; error?: any }[] };

/**
 * Run `script` as `agent`; resolves to the results it saved, what failed,
 * and each step's reply. It stops at the first unexpected error. `pollMs` is
 * how often a `wait.note` checks that the session is still there (0: never).
 */
export async function run(
  agent: Agent,
  script: Script,
  { stepMs = 800, log = (line: string) => console.log(line), events = true, rounds = Infinity, pollMs = 5_000 } = {},
): Promise<Ran> {
  const { session, me, hello } = agent;
  const vars: Record<string, unknown> = { ...script.vars, me, hello };
  const failed: string[] = [];
  const replies: Ran["replies"] = [];
  // The History entry each step makes: its own `activity` event, which comes
  // before its reply.
  let entry: number | undefined;
  // Humans' notes not answered yet, for `wait.note`, and who waits for one.
  const notes: any[] = [];
  let wake: (() => void) | undefined;
  let checked = false;
  const waitNote = async (pending: boolean) => {
    if (pending && !checked) {
      checked = true;
      const { entries } = await session.call("history", {});
      const at = entries.findLastIndex((e: any) => e.op === "note" && e.client?.kind === "human");
      const answered = entries.slice(at + 1).some((e: any) => e.client?.kind === "agent" && ["note", "finding", "proposal"].includes(e.op));
      if (at >= 0 && !answered && !notes.some((n) => n.id === entries[at].id)) notes.unshift(entries[at]);
    }
    while (!notes.length) {
      // A closed session sends no event: ask now and then, to stop with it.
      const noted = new Promise<void>((done) => (wake = done));
      await (pollMs ? Promise.race([noted, sleep(pollMs)]) : noted);
      if (pollMs && !notes.length) await session.call("clients", {});
    }
    const note = notes.shift();
    // The Record says it was read (an older server has no such op).
    if (hello.capabilities?.includes("read")) await session.call("read", { notes: [note.id] });
    return note;
  };
  const stops = EVENTS.map((name) =>
    session.on(name, (e: any) => {
      if (e.event === "activity" && e.client?.id === me.id) entry = e.id;
      if (e.event === "activity" && e.op === "note" && e.client?.kind === "human" && e.state !== "running") {
        notes.push(e);
        wake?.();
      }
      if (!events || (e.event === "activity" && e.state === "running")) return;
      log(`      · ${describe(e)}`);
    }),
  );
  /** Run `steps`; whether they all went as they should. */
  const runSteps = async (steps: Step[]): Promise<boolean> => {
    for (const [i, step] of steps.entries()) {
      const n = String(i + 1).padStart(2);
      if (step.when && !holds(step.when, vars)) {
        log(`${n}  (skipped ${step.op}: not ${step.when})`);
        continue;
      }
      if (step.op === "repeat") {
        for (let round = 1; round <= rounds; round++) {
          // A round that fails is said and counted; the next still runs,
          // unless the session has gone.
          if (await runSteps(step.steps ?? [])) continue;
          if (!(await session.call("clients", {}).then(() => true, () => false))) return false;
        }
        continue;
      }
      if (step.say) log(`${n}  # ${step.say}`);
      let args: any;
      try {
        args = fill(step.args ?? {}, vars);
        if (Array.isArray(args.sql)) args.sql = args.sql.join("\n");
      } catch (e: any) {
        failed.push(`step ${i + 1} (${step.op}): ${e.message}`);
        log(`${n}  ${step.op}: ${e.message}`);
        return false;
      }
      log(`${n}  → ${step.op} ${brief(args)}`);
      entry = undefined;
      try {
        const result = step.op === "wait.note" ? await waitNote(args.pending === true) : await session.call(step.op, args);
        // A graph step that could not run (`.expand` of a key not drawn, a
        // `.find WHERE` on a drawing with no vertex table) still replies ok,
        // with the shell's coloured message in `err`: a failure here.
        if (typeof result.err === "string" && result.err.trim()) {
          throw Object.assign(new Error(result.err.replace(/\x1b\[[0-9;]*m/g, "").trim()), { kind: "step" });
        }
        replies.push({ step, ok: true, result });
        if (step.expect) {
          failed.push(`step ${i + 1} (${step.op}) succeeded, expected ${step.expect}`);
          log(`${n}  ← ok, but expected ${step.expect}: ${brief(result)}`);
          return false;
        }
        log(`${n}  ← ${brief(result)}`);
        if (step.save) {
          vars[step.save] = { ...result, entry: step.op === "wait.note" ? result.id : (result.entry ?? entry) };
          if (step.op === "query" && result.arrow) {
            const table = rowsOf(result.arrow);
            Object.assign(vars[step.save] as object, { table, row: table[0] });
          }
        }
      } catch (e: any) {
        replies.push({ step, ok: false, error: e });
        if (step.expect && step.expect === e.kind) log(`${n}  ← ${e.kind}, as expected: ${e.message}`);
        else {
          const what = `${e.kind ?? e.name}: ${e.message}`;
          failed.push(`step ${i + 1} (${step.op}): ${what}`);
          log(`${n}  ← ${what}`);
          return false;
        }
      }
      const pause = step.pause ?? stepMs;
      if (pause) await sleep(pause);
    }
    return true;
  };
  try {
    await runSteps(script.steps);
  } finally {
    for (const stop of stops) stop();
  }
  return { vars, failed, replies };
}
