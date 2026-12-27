// One engine, several clients: what `ursa serve` does for its shared session
// (ursa-server/src/session.rs), done in the page, so that the hosted Console's
// scripted agent works in the same session as the person at it.
//
//   const hub = new Hub(() => new WorkerTransport());
//   connect(hub.port(), { name: "You", kind: "human" });
//   connect(hub.port(), { name: "Scripted agent", kind: "agent" });
//
// A port is a transport (public/engine-client.js says what one is). The hub
// gives each request an id of its own and each reply back to the port that
// asked, and sends every event to all of them. The engine runs one request at
// a time and takes the client that last said `hello` for the one that asks:
// so when another port's turn comes, the hub says hello again for it first,
// with the id the session gave it.
//
// While the agents are paused (`agent.pause`), an agent's requests wait here,
// as they do in the server: all but `hello`, `title` and `read`.
//
// There is no `cancel` (the engine is one thread) and nobody leaves: closing
// any port stops the engine, for all of them. A page that wants a fresh
// session loads again.

type Client = { id?: string; name: string; kind: "human" | "agent" };
type Message = { v: number; id: number; op: string; args: any; parts: { bytes: ArrayBuffer }[] };
type Handlers = { reply: (m: any) => void; event: (m: any) => void; fail: (text: string) => void };
export type Transport = { open(h: Handlers): Promise<unknown>; send(m: Message): void; close(): void };

/** What an agent may ask for while it is paused. */
const NEVER_HELD = new Set(["hello", "title", "read"]);

class Port implements Transport {
  handlers?: Handlers;
  client?: Client;
  constructor(readonly hub: Hub) {}
  open(handlers: Handlers) {
    this.handlers = handlers;
    return this.hub.open();
  }
  send(message: Message) {
    this.hub.take(this, message);
  }
  close() {
    this.hub.close();
  }
}

export class Hub {
  /** Called once with why, if the engine stops: a trap (out of memory), or its worker failing. */
  onStop?: (why: string) => void;
  private engine?: Transport;
  private opening?: Promise<unknown>;
  private ports = new Set<Port>();
  private next = 0;
  /** The hub's request ids, to the port that asked (none: the hub's own hello) and the id it gave. */
  private asked = new Map<number, { port?: Port; id: number; op: string }>();
  /** The port the engine takes requests to be from. */
  private speaking?: Port;
  private paused = false;
  /** Why the engine stopped, once it has. */
  private stopped?: string;
  private held: { port: Port; message: Message }[] = [];
  /** The last `presence` sent on: a hello said again changes nothing in it. */
  private presence = "";

  constructor(private readonly start: () => Transport) {}

  port(): Transport {
    const port = new Port(this);
    this.ports.add(port);
    return port;
  }

  open(): Promise<unknown> {
    if (this.stopped) return Promise.reject(new Error(this.stopped));
    if (!this.opening) {
      this.engine = this.start();
      this.opening = this.engine.open({
        reply: (m) => this.reply(m),
        event: (m) => this.event(m),
        fail: (text) => this.stop(text),
      });
    }
    return this.opening;
  }

  close() {
    this.engine?.close();
    this.engine = this.opening = this.speaking = undefined;
    this.asked.clear();
    this.held = [];
    this.paused = false;
    this.presence = "";
  }

  take(port: Port, message: Message) {
    // Paused from when it is asked for: what an agent sends after it waits.
    if (message.op === "agent.pause" && port.client?.kind === "human") this.paused = true;
    if (this.paused && port.client?.kind === "agent" && !NEVER_HELD.has(message.op)) {
      this.held.push({ port, message });
      return;
    }
    this.send(port, message);
  }

  private send(port: Port, message: Message) {
    if (message.op !== "hello" && this.speaking !== port && port.client) {
      const id = this.next++;
      this.asked.set(id, { id, op: "hello" });
      this.engine!.send({ v: message.v, id, op: "hello", args: { protocol: message.v, client: port.client, session: "shared" }, parts: [] });
    }
    this.speaking = port;
    const id = this.next++;
    this.asked.set(id, { port, id: message.id, op: message.op });
    this.engine!.send({ ...message, id });
  }

  private reply(message: any) {
    const asked = this.asked.get(message.id);
    this.asked.delete(message.id);
    if (!asked) return;
    const { port, id, op } = asked;
    if (port) {
      if (op === "hello" && message.ok) port.client = message.result.client;
      port.handlers?.reply({ ...message, id });
      if ((op === "agent.resume" && message.ok) || (op === "agent.pause" && !message.ok)) this.release();
    }
    if (!message.ok && message.error?.kind === "crash") this.stop(message.error.message);
  }

  /** Run what the agents asked for while they were paused, in the order it came. */
  private release() {
    this.paused = false;
    for (const { port, message } of this.held.splice(0)) this.send(port, message);
  }

  private event(message: any) {
    if (message.event === "presence") {
      const said = JSON.stringify(message.clients);
      if (said === this.presence) return;
      this.presence = said;
    }
    for (const port of this.ports) port.handlers?.event(message);
  }

  private stop(why: string) {
    if (this.stopped) return;
    this.stopped = why;
    for (const port of this.ports) port.handlers?.fail(why);
    this.onStop?.(why);
  }
}
