// Every end-to-end suite of the Ursa Console, in turn, over `ursa serve`
// (URSA-18): what CI runs (.github/workflows/shell-e2e.yml, the console leg).
//
//   bun tests/console-all.ts [port] [ursa binary] [out dir] [--only a,b] [--skip a,b]
//   bun run test:console-all -- 9100 target/debug/ursa e2e-out
//
// The suites, by name:
//
// - `core`: tests/console-core.ts (the page at /console/: its examples, its one
//   selection, your data; the other suites are the full Console's);
// - `console`: tests/console.ts (the layout, the keyboard, the connection,
//   Cancel, the shell at /) and tests/console-results.ts (the result tabs);
// - `editor`: tests/console-editor.ts (the SQL editor);
// - `panels`: tests/console-panels.ts (Catalog and Sources);
// - `history`: tests/console-history.ts (the Record, as History: what ran);
// - `record`: tests/console-record.ts (the Record in paired mode: an agent,
//   its running steps, notes, findings and proposals);
// - `inspector`: tests/console-inspector.ts (the Inspector panel);
// - `metrics`: tests/console-metrics.ts (the view's metrics, in the Inspector);
// - `paired`: tests/console-paired.ts (paired mode: a human and the scripted
//   agent, scripts/agent.ts, on one session);
// - `workspace`: tests/console-workspace.ts (the paired workspace in the
//   page: graph tabs with owners, the presence chip and Pause, halos, and
//   proposals previewed and applied, with scripts/agent.ts as the agent);
// - `log`: tests/console-log.ts (the log layout: the log, its composer and
//   the canvas, with scripts/agent.ts's demo);
// - `stage`: tests/console-stage.ts (the stage layout: the canvas's share, Ask
//   and SQL, an agent's SQL behind its line, the drawers and the phone's sheet,
//   at a desktop's size and a phone's);
// - `graph-actions`: tests/console-graph-actions.ts (dragging, the menu and the
//   keys of a Graph view, as the Record and the session have them);
// - `demo-airlines`: tests/console-demo-airlines.ts (the demo of
//   usecases/airlines/console-demo, start to finish, in the log layout and in
//   the workspace, on the in-repo sample;
//   it needs python3);
// - `demo-airlines-params`: tests/console-demo-airlines-params.ts (that demo's
//   month slider and passengers / freight toggle: query parameters);
// - `demo-ownership`: tests/console-demo-ownership.ts (the demo of
//   usecases/ownership/console-demo, start to finish, in both layouts, on the
//   in-repo cut of GLEIF; it needs python3).
//
// Each starts `ursa serve` itself (nine of them on a root of their own), so
// each runs as a process of its own, on a port of its own: the first on PORT,
// the next on PORT + 1, and so on. The binary is a build with `--features
// serve` (by default $CARGO_TARGET_DIR/release/ursa; URSA_BIN= also names
// it); build the pages first (`bun run build`). A suite that stops early
// (an error thrown, say) can leave its server running: each runs in a process
// group of its own, killed once it exits.
//
// With an out dir, each suite saves its screenshots (the console in light
// and dark) in OUT/<suite>/ and its output in OUT/<suite>/output.log. `--only` runs
// just the suites named, `--skip` all but those. It runs every suite even
// when one fails, then prints a summary: each suite's checks passed and
// failed, and every failed check. It exits 1 if any check failed or any suite
// did not finish.
import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { WEB } from "../scripts/common";

const SUITES: Record<string, string> = {
  core: "console-core.ts",
  console: "console.ts",
  editor: "console-editor.ts",
  panels: "console-panels.ts",
  history: "console-history.ts",
  record: "console-record.ts",
  inspector: "console-inspector.ts",
  metrics: "console-metrics.ts",
  paired: "console-paired.ts",
  workspace: "console-workspace.ts",
  log: "console-log.ts",
  stage: "console-stage.ts",
  "graph-actions": "console-graph-actions.ts",
  "demo-airlines": "console-demo-airlines.ts",
  "demo-airlines-params": "console-demo-airlines-params.ts",
  "demo-ownership": "console-demo-ownership.ts",
};
/** A suite that has not finished in this long has hung. */
const TIMEOUT_MS = 15 * 60_000;

const positional: string[] = [];
let only: string[] | undefined;
let skip: string[] = [];
const argv = Bun.argv.slice(2);
for (let i = 0; i < argv.length; i++) {
  const a = argv[i];
  const list = (v: string | undefined) => (v ?? "").split(",").map((s) => s.trim()).filter(Boolean);
  if (a === "--only") only = list(argv[++i]);
  else if (a.startsWith("--only=")) only = list(a.slice(7));
  else if (a === "--skip") skip = list(argv[++i]);
  else if (a.startsWith("--skip=")) skip = list(a.slice(7));
  else positional.push(a);
}
for (const name of [...(only ?? []), ...skip])
  if (!(name in SUITES)) {
    console.error(`no suite ${name}: the suites are ${Object.keys(SUITES).join(", ")}`);
    process.exit(2);
  }
const port = Number(positional[0] ?? 9100);
const bin = positional[1] || process.env.URSA_BIN || "";
const out = positional[2] ? resolve(positional[2]) : undefined;
const names = Object.keys(SUITES).filter((n) => (only ? only.includes(n) : true) && !skip.includes(n));
if (!names.length) {
  console.error("no suite to run");
  process.exit(2);
}

type Outcome = { name: string; ok: number; failed: string[]; code: number | string; finished: boolean; seconds: number; tail: string[] };
const outcomes: Outcome[] = [];

/**
 * Run one suite in a process group of its own, echoing its output, and
 * resolve to its exit code and what it printed. Once it exits, whatever it
 * left behind (an `ursa serve` it started, when it threw before stopping it)
 * is killed with its group: left running, it would hold the output open and
 * the port taken.
 */
function runSuite(args: string[]): Promise<{ code: number | string; printed: string; errors: string }> {
  return new Promise((done) => {
    const child = spawn(args[0], args.slice(1), { cwd: WEB, detached: true, stdio: ["ignore", "pipe", "pipe"] });
    let printed = "";
    let errors = "";
    child.stdout.on("data", (b: Buffer) => {
      process.stdout.write(b);
      printed += b.toString();
    });
    child.stderr.on("data", (b: Buffer) => {
      process.stderr.write(b);
      errors += b.toString();
    });
    let hung = false;
    const timer = setTimeout(() => {
      hung = true;
      killGroup(child.pid!, "SIGKILL");
    }, TIMEOUT_MS);
    child.on("exit", (code, signal) => {
      clearTimeout(timer);
      killGroup(child.pid!, "SIGKILL");
      const outcome = hung ? `timed out after ${TIMEOUT_MS / 60_000} min` : (code ?? String(signal));
      // The pipes close once the group is gone.
      child.on("close", () => done({ code: outcome, printed, errors }));
    });
  });
}
function killGroup(pid: number, signal: NodeJS.Signals) {
  try {
    process.kill(-pid, signal);
  } catch {
    // Already gone.
  }
}

for (const [i, name] of names.entries()) {
  const shots = out && join(out, name);
  if (shots) mkdirSync(shots, { recursive: true });
  const args = [process.execPath, join(WEB, "tests", SUITES[name]), String(port + i), bin, ...(shots ? [shots] : [])];
  console.log(`\n=== ${name}: ${args.slice(1).filter(Boolean).join(" ")}\n`);
  const t0 = Date.now();
  const { code, printed, errors } = await runSuite(args);
  const seconds = (Date.now() - t0) / 1000;
  const lines = printed.split("\n");
  const ok = lines.filter((l) => l.startsWith("ok  ")).length;
  const failed = lines.filter((l) => l.startsWith("FAIL ")).map((l) => l.slice(5));
  // Each suite ends with "all passed" (History's: "all History checks
  // passed") or "N failed"; without it, it stopped early (a thrown error, a
  // server that would not start, a timeout).
  const finished = /\n(all (\w+ checks )?passed|\d+ failed)/.test(printed);
  const tail = errors.trim().split("\n").filter(Boolean).slice(-8);
  if (shots) writeFileSync(join(shots, "output.log"), printed + (errors ? `\n--- stderr\n${errors}` : ""));
  outcomes.push({ name, ok, failed, code, finished, seconds, tail });
}

// A suite passed if it finished, exited 0 and no check failed.
const passed = (o: Outcome) => o.code === 0 && o.finished && o.failed.length === 0;
console.log("\n=== summary\n");
for (const o of outcomes) {
  const how = passed(o) ? "passed" : [o.failed.length && `${o.failed.length} failed`, !o.finished && `did not finish (exit ${o.code})`].filter(Boolean).join(", ");
  console.log(`${passed(o) ? "ok  " : "FAIL"} ${o.name.padEnd(13)} ${String(o.ok).padStart(4)} ok, ${how} (${o.seconds.toFixed(0)} s)`);
}
const bad = outcomes.filter((o) => !passed(o));
for (const o of bad) {
  for (const f of o.failed) console.log(`  ${o.name}: ${f}`);
  // A suite that stopped early: the end of what it printed to stderr.
  if (!o.finished) for (const l of o.tail) console.log(`  ${o.name}: ${l}`);
}
console.log(bad.length ? `\n${bad.length} of ${outcomes.length} suites failed` : `\nall ${outcomes.length} suites passed`);
if (out) console.log(`screenshots and logs in ${out}`);
process.exit(bad.length ? 1 : 0);
