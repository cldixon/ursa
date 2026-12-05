// The engine: the session protocol, through engine-client.js (a shared
// module in public/, which the Console imports too). In the demo it runs in a
// Web Worker (ursa-wasm); under `ursa serve`, whose index carries
// `<meta name="ursa-transport" content="socket">`, defaultTransport() talks to
// the native session over a WebSocket. If the engine crashes (a WebAssembly
// trap, such as running out of memory), the page connects again and starts a
// fresh session: see the shell's `failed`.
import { connect, defaultTransport } from "/engine-client.js";

let client: any;
let started: Promise<unknown>;

/** Connect to a new session (on load, and after a crash). */
export function startEngine(): void {
  client?.close();
  client = connect(defaultTransport(), { name: "shell", kind: "human" }, { session: "new" });
  started = client.ready;
  started.catch(() => {});
}

/** Resolves once the engine answered `hello` (the latest connection's). */
export const engineStarted = () => started;

// The calls whose failure means the engine itself broke: the shell reports
// SQL and command errors in what it prints, so `feed` only rejects when the
// engine trapped. `export` and `addFile` reject for ordinary mistakes.
const CRASHES = new Set(["start", "feed", "cancelInput", "width", "highlightAnsi"]);

/** Run the session's operation `op` (engine-client.js), and resolve to its result. */
export function engine(op: string, args: object = {}, parts: object[] = []): Promise<any> {
  return client.call(op, args, parts).catch((e: any) => {
    throw Object.assign(e, { crash: e.crash || CRASHES.has(op) });
  });
}
