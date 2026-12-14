// Paired mode's state on the page (design/console.md §4.8, C4): who is in
// the session, the graph tabs, each client's selection, and the Record's
// findings and proposals, kept from the session's events.
//
//   import { paired } from "/console/paired.js";
//   paired.me                       // this page's client: {id, name, kind}
//   paired.clients                  // presence: [{id, name, kind, state, doing?, since?, graph?, waiting?}]
//   paired.graphs                   // [{id, owner, title, result?, nodes, edges, version}]
//   paired.on("presence", fn)       // also "graphs", "graph", "selection", "finding", "proposal", "connect"
//   await paired.pause(); await paired.resume(); await paired.stop("c2");
//   await paired.preview(id)        // {nodes, edges, delta: Uint8Array}
//
// A session without the capabilities (the wasm engine's, an older server)
// has one client and no agents: `paired.capable("clients")` is false, the
// lists stay empty, and nothing here sends a request.
import { session } from "./session.js";

/** Events from the session that this keeps, by name. */
const EVENTS = ["presence", "graphs", "graph", "selection", "finding", "proposal"];

class Paired {
  constructor(session) {
    this.session = session;
    /** This page's client, as hello named it. */
    this.me = null;
    this.capabilities = new Set();
    this.clients = [];
    this.graphs = [];
    /** graph id → Map(client id → node slots). */
    this.selections = new Map();
    /** id → finding; id → proposal (their entries' latest). */
    this.findings = new Map();
    this.proposals = new Map();
    this.listeners = new Map();
    session.on("connect", (hello) => this.connected(hello));
    for (const name of EVENTS) session.onEvent(name, (event) => this.heard(name, event));
    // Findings and proposals also arrive as activity entries (their first
    // post, and History's replay of the session's).
    session.onEvent("activity", (entry) => this.entry(entry));
  }

  /** Listen for one of EVENTS, or "connect"; returns an unsubscribe. */
  on(name, fn) {
    if (!this.listeners.has(name)) this.listeners.set(name, new Set());
    this.listeners.get(name).add(fn);
    return () => this.listeners.get(name).delete(fn);
  }

  emit(name, value) {
    for (const fn of this.listeners.get(name) ?? []) {
      try {
        fn(value);
      } catch (e) {
        console.error(e);
      }
    }
  }

  /** Whether the session offers `capability` (§4.8: clients, graphs, selection, record, proposals, pause). */
  capable(capability) {
    return this.capabilities.has(capability);
  }

  /** Whether `client` (an id or {id}) is this page. */
  isMe(client) {
    const id = typeof client === "string" ? client : client?.id;
    return Boolean(id && id === this.me?.id);
  }

  /** The agents in the session now. */
  get agents() {
    return this.clients.filter((c) => c.kind === "agent");
  }

  /** A client's presence by id, or null. */
  client(id) {
    return this.clients.find((c) => c.id === id) ?? null;
  }

  /** A graph tab by id, or null. */
  graph(id) {
    return this.graphs.find((g) => g.id === id) ?? null;
  }

  async connected(hello) {
    this.me = hello.client ?? null;
    this.capabilities = new Set(hello.capabilities ?? []);
    // What the session has now: it may have run on while this page was away.
    const asks = [];
    if (this.capable("clients")) asks.push(this.ask("clients").then((r) => r && this.heard("presence", r)));
    if (this.capable("graphs")) asks.push(this.ask("graphs").then((r) => r && this.heard("graphs", r)));
    if (this.capable("selection")) asks.push(this.ask("selections").then((r) => r && this.heard("selection", r)));
    await Promise.all(asks);
    this.emit("connect", hello);
  }

  /** A request that is the page's bookkeeping, not the user's: not shown in the status bar. */
  async ask(op, args = {}) {
    try {
      return await this.session.client?.call(op, args);
    } catch (e) {
      console.warn(`${op}: ${e.message}`);
      return null;
    }
  }

  heard(name, event) {
    switch (name) {
      case "presence":
        this.clients = event.clients ?? [];
        break;
      case "graphs":
        this.graphs = event.graphs ?? [];
        break;
      case "graph": {
        const g = this.graph(event.graph);
        if (g) Object.assign(g, { version: event.version, nodes: event.nodes, edges: event.edges });
        break;
      }
      case "selection":
        // A `selection` event is one client's; the `selections` reply is a graph's every one.
        if (event.selections) {
          const map = new Map();
          for (const s of event.selections) map.set(s.client?.id ?? s.client, s.nodes ?? []);
          this.selections.set(event.graph, map);
        } else {
          if (!this.selections.has(event.graph)) this.selections.set(event.graph, new Map());
          this.selections.get(event.graph).set(event.client?.id ?? event.client, event.nodes ?? []);
        }
        break;
      case "finding":
        this.findings.set(event.finding.id, event.finding);
        break;
      case "proposal":
        this.proposals.set(event.proposal.id, event.proposal);
        break;
    }
    this.emit(name, event);
  }

  entry(entry) {
    if (entry.finding) this.heard("finding", { finding: entry.finding });
    if (entry.proposal) this.heard("proposal", { proposal: entry.proposal });
  }

  /** Another client's selection in `graph`, as node slots: the agents', merged. */
  othersSelection(graph) {
    const nodes = new Set();
    for (const [client, slots] of this.selections.get(graph) ?? []) if (!this.isMe(client)) for (const n of slots) nodes.add(n);
    return [...nodes];
  }

  // ------------------------------------------------------------ the human's acts

  /** Hold the agents' requests (agent.pause), or run them again. */
  pause() {
    return this.session.run("agent.pause", {}, { label: "pause the agents" });
  }
  resume() {
    return this.session.run("agent.resume", {}, { label: "resume the agents" });
  }
  /** Stop what `client` runs now (cancel {client}): {stopped}. */
  stop(client) {
    return this.session.client?.call("cancel", { client });
  }
  /** Say which tab this page shows. */
  focus(graph) {
    if (this.capable("graphs") && graph) return this.ask("graph.focus", { graph });
  }
  /** This page's selection in `graph`. */
  select(graph, nodes) {
    if (this.capable("selection") && graph) return this.ask("selection.set", { graph, nodes: [...nodes] });
  }
  note(text, anchor) {
    return this.session.run("note.post", anchor ? { text, anchor } : { text }, { label: "note" });
  }
  setFinding(id, change) {
    return this.session.run("finding.set", { id, ...change }, { label: "finding" });
  }
  /** Preview a proposal on a copy: {nodes, edges, delta}; `on: false` ends it. */
  preview(id, on = true) {
    return this.session.run("proposal.preview", { id, on }, { label: on ? "preview" : "end the preview" });
  }
  apply(id) {
    return this.session.run("proposal.apply", { id }, { label: "apply the proposal" });
  }
  decline(id, note) {
    return this.session.run("proposal.decline", note ? { id, note } : { id }, { label: "decline the proposal" });
  }
  restore(id) {
    return this.session.run("proposal.restore", { id }, { label: "undo" });
  }
}

export const paired = new Paired(session);
