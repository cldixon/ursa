// End-to-end test of paired mode (design/console.md §4.8, URSA-90) over
// `ursa serve`: a human and the scripted agent (scripts/agent.ts) in one
// shared session.
//
//   bun tests/console-paired.ts [port] [ursa binary] [out dir]
//   bun run test:console-paired -- 9141
//
// It starts `ursa serve` on a root of its own (data/ with the karate club's
// Parquet files from web/.data) with this checkout's pages (`bun run build`
// first; the binary as tests/console.ts finds it: URSA_BIN, or
// $CARGO_TARGET_DIR/release/ursa). The first part speaks the protocol
// itself, no browser: a human client opens a tab of Mr. Hi's circle, the
// agent runs scripts/agent-demo.json, and it checks:
//
// - each client has its own id, and presence says who is here, of which
//   kind, and what each does; the agent leaving is heard;
// - the agent cannot `graph.explore` the human's tab (`forbidden`, naming
//   proposal.post), nor pause the agents or stop the human;
// - the demo runs every step, in a tab of the agent's own, with its
//   selection, a note, a finding from drafting to new, and a proposal on the
//   human's tab, all in the Record;
// - nothing the agent does changes the human's tab: its version, and no
//   `graph` event for it;
// - a preview of the proposal replies with a delta and the counts it adds,
//   and changes nothing; applying it bumps the version, as the human's step,
//   crediting the agent;
// - `cancel {client}` stops the agent's running query; `agent.pause` holds
//   its next request while the human's run, and `agent.resume` lets it go.
//
// The second part, the console page showing the agent's tab and presence,
// is to come (the TODO below). With an out dir, it saves the agent's
// transcript there (agent.log).
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cargoTargetDir, DATA_DIR, WEB } from "../scripts/common";
import { describe, EVENTS, joinSession, readScript, run } from "../scripts/agent";

const port = Number(Bun.argv[2] ?? 9141);
const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
const out = Bun.argv[4];
const failures: string[] = [];
const check = (ok: boolean, label: string, detail = "") => {
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
  if (!ok) failures.push(`${label}${detail ? `: ${detail}` : ""}`);
};
/** A long statement: a sum over 10^11 rows, which runs until it is cancelled. */
const FOREVER = "SELECT sum(value) AS s FROM range(0, 100000000000)";

// ---------------------------------------------------------------- the server

const root = realpathSync(mkdtempSync(join(tmpdir(), "ursa-paired-")));
mkdirSync(join(root, "data"), { recursive: true });
for (const f of ["karate_nodes.parquet", "karate_edges.parquet"]) copyFileSync(join(DATA_DIR, f), join(root, "data", f));
const server = Bun.spawn([bin, "serve", root, "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
process.on("exit", () => {
  server.kill();
  rmSync(root, { recursive: true, force: true });
});
let printed = "";
let link: string | undefined;
{
  const reader = server.stdout.getReader();
  while (!link || !/once the link has opened\.\n/.test(printed)) {
    const { value, done } = await reader.read();
    if (done) throw new Error(`ursa serve stopped:\n${printed}`);
    printed += new TextDecoder().decode(value);
    link = printed.match(/http:\/\/127\.0\.0\.1:\d+\/\S*\?token=[A-Za-z0-9_-]+/)?.[0];
  }
  reader.releaseLock();
}
console.log(printed.trim());

// ---------------------------------------------------------------- clients

/** Every event a client hears, and a way to wait for one. */
function listen(session: Awaited<ReturnType<typeof joinSession>>["session"]) {
  const heard: any[] = [];
  const waiting: { name: string; keep: (e: any) => boolean; done: (e: any) => void }[] = [];
  for (const name of EVENTS)
    session.on(name, (e: any) => {
      heard.push(e);
      for (const w of [...waiting])
        if (w.name === e.event && w.keep(e)) {
          waiting.splice(waiting.indexOf(w), 1);
          w.done(e);
        }
    });
  return {
    heard,
    /** The next event `name` that `keep` accepts, from now on; null after `ms`. */
    next(name: string, keep: (e: any) => boolean = () => true, ms = 20_000): Promise<any> {
      return new Promise((done) => {
        const w = { name, keep, done };
        waiting.push(w);
        setTimeout(() => {
          const i = waiting.indexOf(w);
          if (i >= 0) waiting.splice(i, 1), done(null);
        }, ms);
      });
    },
  };
}

/** A call's error kind and message, or "ok". */
async function outcome(p: Promise<unknown>): Promise<{ kind: string; message: string }> {
  try {
    await p;
    return { kind: "ok", message: "" };
  } catch (e: any) {
    return { kind: e.kind, message: e.message };
  }
}

const human = await joinSession(link!, { name: "You", kind: "human" });
const you = human.session;
const youHeard = listen(you);
const CAPABILITIES = ["clients", "graphs", "selection", "record", "proposals", "pause", "title", "read"];
const caps: string[] = human.hello.capabilities;
check(CAPABILITIES.every((c) => caps.includes(c)), "hello names paired mode's capabilities", caps.join(" "));
check(human.me.kind === "human" && /^c\d+$/.test(human.me.id), "the human has an id from the server", JSON.stringify(human.me));

// The human's setup, as the console's editor would run it, and a tab of
// Mr. Hi's circle.
for (const sql of [
  "CREATE VIEW members AS SELECT * FROM 'data/karate_nodes.parquet'",
  "CREATE VIEW ties AS SELECT * FROM 'data/karate_edges.parquet'",
  "CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id))",
])
  await you.call("query", { sql });
const circle = await you.call("query", { sql: "SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both')" });
const opened = await you.call("graph.open", { result: circle.result, new: true, title: "Mr. Hi" });
const tab: string = opened.graph;
check(opened.owner?.id === human.me.id && opened.version === 1, "the human's tab is theirs, at version 1", JSON.stringify({ graph: tab, owner: opened.owner, version: opened.version }));

/** The human's tab as `graphs` lists it. */
const theirTab = async () => (await you.call("graphs", {})).graphs.find((g: any) => g.id === tab);
const before = await theirTab();

// ---------------------------------------------------------------- the agent joins

const joined = youHeard.next("presence", (p) => p.clients.length === 2);
const agent = await joinSession(link!, { name: "Claude", kind: "agent" });
const claude = agent.session;
const presence = await joined;
check(agent.me.kind === "agent" && agent.me.id !== human.me.id, "the agent has an id of its own", `${human.me.id}, ${agent.me.id}`);
check(
  presence?.clients.map((c: any) => `${c.id}:${c.kind}`).join(" ") === `${human.me.id}:human ${agent.me.id}:agent`,
  "the human hears the agent join",
  JSON.stringify(presence?.clients),
);
const listed = (await claude.call("clients", {})).clients;
check(listed.find((c: any) => c.id === human.me.id)?.graph === tab, "clients says which tab the human shows", JSON.stringify(listed));

const refused = await outcome(claude.call("graph.explore", { graph: tab, command: ".hide 1" }));
check(refused.kind === "forbidden" && refused.message.includes("proposal.post"), "the agent may not explore the human's tab", `${refused.kind}: ${refused.message}`);
check((await outcome(claude.call("agent.pause", {}))).kind === "forbidden", "the agent may not pause the agents");
check((await outcome(claude.call("cancel", { client: human.me.id }))).kind === "forbidden", "the agent may not stop the human");

// ---------------------------------------------------------------- the demo

const transcript: string[] = [];
const from = youHeard.heard.length;
const ran = await run(agent, readScript(join(WEB, "scripts", "agent-demo.json")), { stepMs: 0, log: (l) => transcript.push(l) });
if (out) {
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "agent.log"), transcript.join("\n") + "\n");
}
const steps = readScript(join(WEB, "scripts", "agent-demo.json")).steps;
check(ran.failed.length === 0 && ran.replies.length === steps.length, `the demo runs all ${steps.length} steps`, ran.failed.join("; "));
const v = ran.vars as any;
const ops = new Set(steps.map((s) => s.op));
const AGENT_OPS = ["clients", "graphs", "graph.open", "graph.explore", "graph.find", "graph.focus", "selection.set", "note.post", "finding.post", "finding.set", "proposal.post"];
check(
  AGENT_OPS.every((op) => ops.has(op)),
  "the demo uses every agent-side op of §4.8",
  AGENT_OPS.filter((op) => !ops.has(op)).join(" "),
);
check(v.mine?.graph && v.mine.graph !== tab && v.mine.owner?.id === agent.me.id, "the agent draws in a tab of its own", JSON.stringify(v.mine && { graph: v.mine.graph, owner: v.mine.owner }));

const heard = youHeard.heard.slice(from);
const selection = heard.filter((e) => e.event === "selection" && e.client?.id === agent.me.id);
check(selection.length > 0 && selection.every((e) => e.graph === v.mine?.graph), "the human hears the agent's selection, in the agent's tab", selection.map(describe).join(" | "));
const selections = await you.call("selections", { graph: v.mine?.graph });
check(selections.selections.some((s: any) => s.client.id === agent.me.id && s.nodes.length === v.found?.selected?.length), "selections gives the agent's", JSON.stringify(selections));
const findings = heard.filter((e) => e.event === "finding");
check(findings.at(-1)?.finding?.state === "new" && findings.at(-1)?.finding?.by?.id === agent.me.id, "the finding went from drafting to new", findings.map(describe).join(" | "));

const record = (await you.call("history", {})).entries;
const mineIn = (op: string) => record.filter((e: any) => e.op === op && e.client?.id === agent.me.id);
const finding = mineIn("finding")[0]?.finding;
check(finding?.state === "new" && finding.claim && finding.steps.length === 3 && finding.graph === v.mine?.graph, "the Record holds the finding, with its steps and tab", JSON.stringify(finding));
const notes = mineIn("note");
check(
  notes.length === 2 && notes[0].note?.anchor?.selection?.graph === v.mine?.graph && notes[1].note?.anchor?.proposal === v.proposal?.id,
  "the Record holds the agent's notes, anchored to its selection and its proposal",
  JSON.stringify(notes.map((n: any) => n.note)),
);
const proposal = mineIn("proposal")[0]?.proposal;
check(proposal?.state === "pending" && proposal.graph === tab && proposal.version === before.version, "the proposal waits on the human's tab, at its version", JSON.stringify(proposal));
const now = (await you.call("clients", {})).clients.find((c: any) => c.id === agent.me.id);
check(now?.state === "waiting" && now.waiting === 1 && now.graph === v.mine?.graph, "presence says the agent is waiting, on its own tab", JSON.stringify(now));

// Nothing the agent did changed the human's tab.
let after = await theirTab();
check(after.version === before.version && after.nodes === before.nodes, "the human's tab is as it was", `v${before.version} → v${after.version}`);
check(!heard.some((e) => e.event === "graph" && e.graph === tab), "no graph event for the human's tab");

// ---------------------------------------------------------------- preview and apply

const previewed = await you.call("proposal.preview", { id: v.proposal.id });
check(previewed.delta instanceof Uint8Array && previewed.delta.length > 0 && previewed.nodes > 0, "a preview replies with a delta and what it adds", `${previewed.delta?.length} bytes, +${previewed.nodes} nodes, +${previewed.edges} edges`);
check(previewed.proposal?.state === "previewing", "the proposal is previewing", previewed.proposal?.state);
after = await theirTab();
check(after.version === before.version && after.nodes === before.nodes, "a preview changes nothing", `v${after.version}, ${after.nodes} nodes`);

const heardApply = youHeard.next("graph", (e) => e.graph === tab);
const applied = await you.call("proposal.apply", { id: v.proposal.id });
check(applied.version === before.version + 1 && applied.proposal?.state === "applied", "applying it bumps the version", `v${applied.version}, ${applied.proposal?.state}`);
after = await theirTab();
check(after.nodes === before.nodes + previewed.nodes, "the tab shows what the preview said", `${before.nodes} + ${previewed.nodes} → ${after.nodes}`);
const graphEvent = await heardApply;
check(graphEvent?.by?.id === human.me.id && graphEvent?.version === applied.version, "the graph event names the human", graphEvent && describe(graphEvent));
const step = (await you.call("history", {})).entries.findLast((e: any) => e.op === "graph.explore" && e.graph === tab);
check(step?.client?.id === human.me.id && step?.proposed?.client?.id === agent.me.id, "the step is the human's, crediting the agent's proposal", JSON.stringify({ client: step?.client, proposed: step?.proposed }));

// ---------------------------------------------------------------- cancel and pause

const running = youHeard.next("activity", (e) => e.state === "running" && e.client?.id === agent.me.id);
const forever = outcome(claude.call("query", { sql: FOREVER }));
check(!!(await running), "the human hears the agent's long query start");
const t0 = Date.now();
const stopped = await you.call("cancel", { client: agent.me.id });
const ended = await forever;
check(stopped.stopped === true && ended.kind === "cancelled", "cancel {client} stops the agent's query", `${JSON.stringify(stopped)}, ${ended.kind} in ${Date.now() - t0} ms`);

const paused = youHeard.next("presence", (p) => p.clients.some((c: any) => c.id === agent.me.id && c.state === "paused"));
await you.call("agent.pause", {});
check(!!(await paused), "presence says the agent is paused");
let answered = false;
const held = claude.call("query", { sql: "SELECT 1 AS one" }).then((r: any) => ((answered = true), r));
await Bun.sleep(500);
check(!answered, "a paused agent's request is held");
const mine = await you.call("query", { sql: "SELECT 2 AS two" });
check(mine.rows === 1 && !answered, "the human's requests still run");
await you.call("agent.resume", {});
const released = await Promise.race([held, Bun.sleep(10_000).then(() => null)]);
check(released?.rows === 1, "agent.resume lets it run");

// ---------------------------------------------------------------- the agent leaves

const left = youHeard.next("presence", (p) => p.clients.length === 1);
claude.close();
const gone = await left;
check(gone?.clients[0]?.id === human.me.id, "the human hears the agent leave", JSON.stringify(gone?.clients));

// ---------------------------------------------------------------- the console page
//
// TODO(URSA-90): a browser-driven part, once the console's paired UI lands
// (being built alongside): open `link` in Chromium (as tests/console.ts
// does), run the demo with scripts/agent.ts against the same server, and
// check that the page shows the agent in its presence (running, then
// waiting), the agent's "Bridges" tab beside the human's with its
// selection, the note and the finding in the Record, and the proposal's
// preview and apply in the human's tab; with screenshots in the out dir.
// Start it here, after the protocol checks, on this server.

you.close();
server.kill("SIGINT");
const stoppedServer = await Promise.race([server.exited, Bun.sleep(10_000).then(() => "timeout" as const)]);
check(stoppedServer === 0, "ursa serve stops gracefully", String(stoppedServer));
if (failures.length) {
  console.log(`\n${failures.length} failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("\nall passed");
process.exit(0);
