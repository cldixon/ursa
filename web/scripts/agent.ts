// A scripted agent: a client of `ursa serve`'s shared session that says
// hello as {name: "Claude", kind: "agent"} and runs a script of protocol
// steps, as an agent pairing with the console would (design/console.md
// §4.8, URSA-90).
//
//   bun scripts/agent.ts <link-or-port> [script.json] [--step-ms N] [--token T] [--name NAME] [--rounds N]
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
// The script's language, and what runs it, are agent-script.ts, which the
// hosted Console's page uses too (demo/).

import { connect } from "../public/engine-client.js";
import { framesOf, reader } from "../public/socket-transport.js";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { run, type Agent, type Script } from "./agent-script";

export * from "./agent-script";

export type Client = { name: string; kind: "human" | "agent" };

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
export async function joinSession(target: string, client: Client, token?: string): Promise<Agent> {
  const { socket, origin } = address(target, token);
  const session = connect(new BunSocketTransport(socket, origin), client, { session: "shared" });
  const hello = await session.ready;
  return { session, hello, me: hello.client as { id: string; name: string; kind: string } };
}

export function readScript(path: string): Script {
  const parsed = JSON.parse(readFileSync(path, "utf8"));
  return Array.isArray(parsed) ? { steps: parsed } : parsed;
}

if (import.meta.main) {
  const positional: string[] = [];
  let stepMs = 800;
  let token: string | undefined;
  let name = "Claude";
  let rounds = Infinity;
  const argv = Bun.argv.slice(2);
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--step-ms") stepMs = Number(argv[++i]);
    else if (a.startsWith("--step-ms=")) stepMs = Number(a.slice(10));
    else if (a === "--token") token = argv[++i];
    else if (a === "--name") name = argv[++i];
    else if (a === "--rounds") rounds = Number(argv[++i]);
    else positional.push(a);
  }
  if (!positional[0]) {
    console.error("usage: bun scripts/agent.ts <link-or-port> [script.json] [--step-ms N] [--token T] [--name NAME] [--rounds N]");
    process.exit(2);
  }
  const script = readScript(positional[1] ?? join(import.meta.dir, "agent-demo.json"));
  const agent = await joinSession(positional[0], { name, kind: "agent" }, token);
  console.log(`joined as ${agent.me.name} (${agent.me.id}); ursa ${agent.hello.version}, capabilities: ${agent.hello.capabilities.join(", ")}`);
  if (script.name) console.log(`script: ${script.name}${script.about ? ` — ${script.about}` : ""}`);
  const { failed } = await run(agent, script, { stepMs, rounds });
  agent.session.close();
  console.log(failed.length ? `\nstopped: ${failed.join("; ")}` : `\ndone: ${script.steps.length} steps`);
  process.exit(failed.length ? 1 : 0);
}
