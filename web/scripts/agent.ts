// A scripted agent: a client of `ursa serve`'s shared session that says
// hello as {name: "Claude", kind: "agent"} and runs a script of protocol
// steps, as an agent pairing with the console would (design/console.md
// §4.8, URSA-90).
//
//   bun scripts/agent.ts <link-or-port> [script.json] [--step-ms N] [--token T] [--name NAME]
//   bun scripts/agent.ts "http://127.0.0.1:4280/console/?token=…" scripts/agent-demo.json
//
// The link is the one `ursa serve` prints. A bare port (or a link without
// its token) needs the token from --token or URSA_TOKEN. The script is
// scripts/agent-demo.json by default.
//
// How it gets in. `/session` is for the server's own page: the upgrade must
// carry `Origin: http://127.0.0.1:PORT` (or localhost's), and the token,
// either in the cookie the page was given (`ursa_token_PORT`) or as
// `?token=` in the socket's address, which is what a client that is not a
// browser uses. So the agent opens
//
//   ws://127.0.0.1:PORT/session?token=TOKEN   with   Origin: http://127.0.0.1:PORT
//
// (ursa-server/src/security.rs; ursa-server/tests/security.rs checks it).
//
// The framing is the page's own: engine-client.js's `connect`, over a
// transport that holds a WebSocket here instead of in a worker, with
// socket-transport.js's `reader` and `framesOf`.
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
//   succeeds. Without it, an error stops the script.
//
// In `args`, a string that is all of `$name.path` is replaced by the value
// it names, and `${name.path}` inside a longer string by its text. `me` is
// the agent ({id, name, kind}); `hello` is hello's result. A path is fields
// and `[n]` indices, and `[field=value]` picks the first element whose field
// (a dotted path itself) is that value:
//
//   "$who.clients[kind=human].graph"    the tab the human shows
//   "$found.selected"                   graph.find's node slots, as an array

import { connect } from "../public/engine-client.js";
import { framesOf, reader } from "../public/socket-transport.js";
import { readFileSync } from "node:fs";
import { join } from "node:path";

export type Client = { name: string; kind: "human" | "agent" };
export type Step = { op: string; args?: Record<string, unknown>; say?: string; pause?: number; save?: string; expect?: string };
export type Script = { name?: string; about?: string; needs?: string; steps: Step[] };
type Session = ReturnType<typeof connect>;

/** Every event the session sends (docs/reference/protocol.md, Events). */
export const EVENTS = ["catalog", "activity", "presence", "graphs", "graph", "selection", "finding", "proposal", "notice", "progress"];

/** Where to connect: the socket's address, the Origin to send, and the page's base. */
export function address(target: string, token = process.env.URSA_TOKEN) {
  const link = new URL(/^\d+$/.test(target) ? `http://127.0.0.1:${target}/console/` : target);
  token = link.searchParams.get("token") ?? token;
  if (!token) throw new Error("no token: give the link ursa serve printed, or --token, or URSA_TOKEN");
  const base = `${link.protocol}//${link.host}`;
  const socket = new URL("/session", base);
  socket.protocol = link.protocol === "https:" ? "wss:" : "ws:";
  socket.searchParams.set("token", token);
  return { socket: socket.href, origin: base };
}

/**
 * The session protocol over a WebSocket held here, for Bun: a transport as
 * engine-client.js's header defines one. Bun's WebSocket takes headers,
 * which is how it sends the page's Origin.
 */
export class BunSocketTransport {
  ws?: WebSocket;
  constructor(
    readonly url: string,
    readonly origin: string,
  ) {}

  open({ reply, event, fail }: { reply: (m: any) => void; event: (m: any) => void; fail: (t: string) => void }) {
    const read = reader({ reply, event, fail });
    // @ts-expect-error: Bun's WebSocket takes {headers}.
    const ws = (this.ws = new WebSocket(this.url, { headers: { Origin: this.origin } }));
    ws.binaryType = "arraybuffer";
    return new Promise((resolve, reject) => {
      let opened = false;
      ws.onopen = () => {
        opened = true;
        resolve({ transport: "socket" });
      };
      ws.onmessage = (e) => read(e.data);
      ws.onclose = (e) => {
        const why = `the socket closed (${e.code}${e.reason ? `: ${e.reason}` : ""})`;
        if (opened) fail(why);
        else reject(new Error(`${why}: is the token right, and the server running?`));
      };
      ws.onerror = () => {
        if (!opened) reject(new Error(`cannot connect to ${this.url.replace(/token=[^&]+/, "token=…")}`));
      };
    });
  }

  send(message: any) {
    for (const frame of framesOf(message)) this.ws!.send(frame);
  }

  close() {
    this.ws?.close();
  }
}

/**
 * A client of the shared session at `target` (a link or a port): its
 * engine-client, hello's result, and who the session says it is.
 */
export async function joinSession(target: string, client: Client, token?: string) {
  const { socket, origin } = address(target, token);
  const session = connect(new BunSocketTransport(socket, origin), client, { session: "shared" });
  const hello = await session.ready;
  return { session, hello, me: hello.client as { id: string; name: string; kind: string } };
}

/** The value `path` names in `vars`: `who.clients[kind=human].graph`. */
export function lookup(vars: Record<string, unknown>, path: string): unknown {
  let value: any = vars;
  for (const [, field, index] of path.matchAll(/([^.[\]]+)|\[([^\]]+)\]/g)) {
    if (value == null) return undefined;
    if (field !== undefined) value = value[field];
    else if (/^\d+$/.test(index)) value = value[Number(index)];
    else {
      const [k, v] = index.split("=");
      value = [...value].find((item: unknown) => String(lookup({ item }, `item.${k}`)) === v);
    }
    if (ArrayBuffer.isView(value) && !(value instanceof DataView)) value = Array.from(value as any);
  }
  return value;
}

/** `args` with each `$name.path` and `${name.path}` replaced. */
export function fill(args: unknown, vars: Record<string, unknown>): unknown {
  if (typeof args === "string") {
    const whole = args.match(/^\$([A-Za-z_][\w.[\]=-]*)$/);
    if (whole) {
      const value = lookup(vars, whole[1]);
      if (value == null) throw new Error(`${args} names nothing${whole[1].includes("kind=human") ? " (is a human showing a tab?)" : ""}`);
      return value;
    }
    return args.replace(/\$\{([^}]+)\}/g, (_, path) => String(lookup(vars, path)));
  }
  if (Array.isArray(args)) return args.map((a) => fill(a, vars));
  if (args && typeof args === "object") return Object.fromEntries(Object.entries(args).map(([k, v]) => [k, fill(v, vars)]));
  return args;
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
    case "proposal":
      return `proposal ${e.proposal.id}: ${e.proposal.state} "${e.proposal.command}" on ${e.proposal.graph}`;
    default:
      return `${e.event}: ${brief(e, 100)}`;
  }
}

export function readScript(path: string): Script {
  const parsed = JSON.parse(readFileSync(path, "utf8"));
  return Array.isArray(parsed) ? { steps: parsed } : parsed;
}

export type Ran = { vars: Record<string, unknown>; failed: string[]; replies: { step: Step; ok: boolean; result?: any; error?: any }[] };

/**
 * Run `script` as `agent`; resolves to the results it saved, what failed,
 * and each step's reply. It stops at the first unexpected error.
 */
export async function run(
  agent: Awaited<ReturnType<typeof joinSession>>,
  script: Script,
  { stepMs = 800, log = (line: string) => console.log(line), events = true } = {},
): Promise<Ran> {
  const { session, me, hello } = agent;
  const vars: Record<string, unknown> = { me, hello };
  const failed: string[] = [];
  const replies: Ran["replies"] = [];
  // The History entry each step makes: its own `activity` event, which comes
  // before its reply.
  let entry: number | undefined;
  const stops = EVENTS.map((name) =>
    session.on(name, (e: any) => {
      if (e.event === "activity" && e.client?.id === me.id) entry = e.id;
      if (!events || (e.event === "activity" && e.state === "running")) return;
      log(`      · ${describe(e)}`);
    }),
  );
  try {
    for (const [i, step] of script.steps.entries()) {
      const n = String(i + 1).padStart(2);
      if (step.say) log(`${n}  # ${step.say}`);
      let args: any;
      try {
        args = fill(step.args ?? {}, vars);
      } catch (e: any) {
        failed.push(`step ${i + 1} (${step.op}): ${e.message}`);
        log(`${n}  ${step.op}: ${e.message}`);
        break;
      }
      log(`${n}  → ${step.op} ${brief(args)}`);
      entry = undefined;
      try {
        const result = await session.call(step.op, args);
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
          break;
        }
        log(`${n}  ← ${brief(result)}`);
        if (step.save) vars[step.save] = { ...result, entry: result.entry ?? entry };
      } catch (e: any) {
        replies.push({ step, ok: false, error: e });
        if (step.expect === e.kind) log(`${n}  ← ${e.kind}, as expected: ${e.message}`);
        else {
          failed.push(`step ${i + 1} (${step.op}): ${e.kind}: ${e.message}`);
          log(`${n}  ← ${e.kind}: ${e.message}`);
          break;
        }
      }
      const pause = step.pause ?? stepMs;
      if (pause) await Bun.sleep(pause);
    }
  } finally {
    for (const stop of stops) stop();
  }
  return { vars, failed, replies };
}

if (import.meta.main) {
  const positional: string[] = [];
  let stepMs = 800;
  let token: string | undefined;
  let name = "Claude";
  const argv = Bun.argv.slice(2);
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--step-ms") stepMs = Number(argv[++i]);
    else if (a.startsWith("--step-ms=")) stepMs = Number(a.slice(10));
    else if (a === "--token") token = argv[++i];
    else if (a === "--name") name = argv[++i];
    else positional.push(a);
  }
  if (!positional[0]) {
    console.error("usage: bun scripts/agent.ts <link-or-port> [script.json] [--step-ms N] [--token T] [--name NAME]");
    process.exit(2);
  }
  const script = readScript(positional[1] ?? join(import.meta.dir, "agent-demo.json"));
  const agent = await joinSession(positional[0], { name, kind: "agent" }, token);
  console.log(`joined as ${agent.me.name} (${agent.me.id}); ursa ${agent.hello.version}, capabilities: ${agent.hello.capabilities.join(", ")}`);
  if (script.name) console.log(`script: ${script.name}${script.about ? ` — ${script.about}` : ""}`);
  const { failed } = await run(agent, script, { stepMs });
  agent.session.close();
  console.log(failed.length ? `\nstopped: ${failed.join("; ")}` : `\ndone: ${script.steps.length} steps`);
  process.exit(failed.length ? 1 : 0);
}
