// The hosted Console's hub (demo/hub.ts): several clients on one engine. The
// engine here is a stand-in that says what it was asked, and by whom, in order.
import { expect, test } from "bun:test";
import { Hub, type Transport } from "../demo/hub";
import { connect } from "../public/engine-client.js";

/** An engine as ursa-wasm's is: one request at a time, from the client that last said hello. */
function engine() {
  const ran: string[] = [];
  let handlers: any;
  let clients = 0;
  let speaking: any = null;
  let queue = Promise.resolve();
  const transport: Transport = {
    open: async (h) => void (handlers = h),
    close() {},
    send(m) {
      queue = queue.then(async () => {
        await Bun.sleep(1);
        if (m.op === "hello") {
          speaking = m.args.client.id ? m.args.client : { ...m.args.client, id: `c${++clients}` };
          handlers.event({ event: "presence", clients });
          return handlers.reply({ id: m.id, ok: true, result: { client: speaking }, parts: [] });
        }
        ran.push(`${speaking.name}: ${m.op}${m.args.n ?? ""}`);
        if (m.op === "trap") return handlers.reply({ id: m.id, ok: false, error: { kind: "crash", message: "out of memory" } });
        if (m.op === "agent.pause" && m.args.fails) return handlers.reply({ id: m.id, ok: false, error: { kind: "engine", message: "no" } });
        if (m.op === "query") handlers.event({ event: "activity", n: m.args.n });
        handlers.reply({ id: m.id, ok: true, result: { by: speaking.name, n: m.args.n }, parts: [] });
      });
    },
  };
  return { transport, ran };
}

async function pair() {
  const { transport, ran } = engine();
  let started = 0;
  const hub = new Hub(() => (started++, transport));
  const you = connect(hub.port(), { name: "You", kind: "human" });
  const agent = connect(hub.port(), { name: "Agent", kind: "agent" });
  const hellos: any[] = await Promise.all([you.ready, agent.ready]);
  return { hub, you, agent, ran, hellos, started: () => started };
}

test("two clients share one engine, each with its own id", async () => {
  const { hellos, started } = await pair();
  expect(started()).toBe(1);
  expect(hellos.map((h) => h.client.id)).toEqual(["c1", "c2"]);
});

test("each request is its sender's, and each reply goes back to who asked", async () => {
  const { you, agent, ran } = await pair();
  const replies: any[] = await Promise.all([you.call("query", { n: 1 }), agent.call("query", { n: 2 }), you.call("query", { n: 3 }), you.call("query", { n: 4 })]);
  expect(replies.map((r) => `${r.by} ${r.n}`)).toEqual(["You 1", "Agent 2", "You 3", "You 4"]);
  expect(ran).toEqual(["You: query1", "Agent: query2", "You: query3", "You: query4"]);
});

test("every client hears every event, and a hello said again is no news", async () => {
  const { you, agent } = await pair();
  const heard: string[] = [];
  you.on("activity", (e: any) => heard.push(`you ${e.n}`));
  agent.on("activity", (e: any) => heard.push(`agent ${e.n}`));
  let presences = 0;
  you.on("presence", () => presences++);
  await you.call("query", { n: 1 });
  await agent.call("query", { n: 2 });
  expect(heard).toEqual(["you 1", "agent 1", "you 2", "agent 2"]);
  expect(presences).toBe(0);
});

test("while paused, the agent's requests wait, in order; the person's run", async () => {
  const { you, agent, ran } = await pair();
  const pausing = you.call("agent.pause", {});
  const held = [agent.call("query", { n: 1 }), agent.call("query", { n: 2 })];
  const title = agent.call("title", {});
  await pausing;
  await you.call("query", { n: 3 });
  await title;
  expect(ran).toEqual(["You: agent.pause", "Agent: title", "You: query3"]);
  await you.call("agent.resume", {});
  await Promise.all(held);
  expect(ran.slice(3)).toEqual(["You: agent.resume", "Agent: query1", "Agent: query2"]);
});

test("a pause that fails holds nothing", async () => {
  const { you, agent, ran } = await pair();
  const pausing = you.call("agent.pause", { fails: true }).catch((e: any) => e.kind);
  const held = agent.call("query", { n: 1 });
  expect(await pausing).toBe("engine");
  await held;
  expect(ran).toEqual(["You: agent.pause", "Agent: query1"]);
});

test("an engine that traps stops for everyone, and says so once", async () => {
  const { hub, you, agent } = await pair();
  const said: string[] = [];
  hub.onStop = (why) => said.push(why);
  const trap = you.call("trap", {}).catch((e: any) => e.message);
  const waiting = agent.call("query", { n: 1 }).catch((e: any) => e.message);
  expect(await Promise.all([trap, waiting])).toEqual(["out of memory", "out of memory"]);
  // The page starts over by loading again: no new engine under an old log.
  await expect(connect(hub.port(), { name: "You", kind: "human" }).ready).rejects.toThrow("out of memory");
  expect(said).toEqual(["out of memory"]);
});
