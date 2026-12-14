// Browser parity test (#278): run ../getting_started.sql in the wasm engine in
// headless Chromium and in the native `ursa` binary, and require byte-identical
// output. Also reports load and query timings. The shell itself (WebShell, the
// one the browser shell's terminal drives) is fed the script a line at a time
// and must print the same, once its colour is taken out.
//
//   bun ursa-wasm/tests/browser/parity.ts <wasm-bindgen --target web dir> <ursa binary>
import { chromium } from "playwright";
import { spawnSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { startServer } from "./server";

const [pkgArg, ursaArg] = Bun.argv.slice(2);
if (!pkgArg || !ursaArg) {
  console.error("usage: bun parity.ts <pkg dir> <ursa binary>");
  process.exit(2);
}
const here = import.meta.dir;
const data = resolve(here, "../../../datasets");
const script = await Bun.file(join(here, "../getting_started.sql")).text();

// Native.
const native = spawnSync(resolve(ursaArg), ["--file", join(here, "../getting_started.sql")], {
  cwd: data,
  encoding: "utf8",
});
if (native.status !== 0) {
  console.error("native ursa failed:\n" + native.stderr);
  process.exit(1);
}

// A query for the structured API: `run` then `export` as CSV, against `--format csv`.
const EXPORT_SQL =
  "CREATE VIEW t AS SELECT * FROM 'karate_edges.csv'; " +
  "CREATE PROPERTY GRAPH k EDGE TABLES (t SOURCE KEY (src) DESTINATION KEY (dst)); " +
  "SELECT * FROM pagerank(k, direction => 'both') ORDER BY id";
const nativeCsv = spawnSync(resolve(ursaArg), ["--format", "csv", "-c", EXPORT_SQL], { cwd: data, encoding: "utf8" });
if (nativeCsv.status !== 0) {
  console.error("native ursa --format csv failed:\n" + nativeCsv.stderr);
  process.exit(1);
}

// Browser.
const server = startServer({ pkg: resolve(pkgArg), data });
const browser = await chromium.launch();
const page = await browser.newPage();
page.on("console", (m) => {
  if (m.type() === "error") console.error("[browser]", m.text());
});
// A Rust panic surfaces as an uncaught "unreachable" and the query never settles:
// fail at once rather than wait for the timeout.
page.on("pageerror", (e) => {
  console.error("FAIL: the page threw: " + e.message);
  process.exit(1);
});
setTimeout(() => {
  console.error("FAIL: no result within 5 minutes");
  process.exit(1);
}, 5 * 60_000).unref();
await page.goto(server.url.href);
const result = await page.evaluate(async ([sql, exportSql]) => {
  const t0 = performance.now();
  const mod = await import("/pkg/ursa_wasm.js");
  await mod.default();
  const t1 = performance.now();
  const session = new mod.Session();
  session.setBaseUrl(new URL("/data/", location.href).href);
  try {
    const out = await session.sql(sql);
    const t2 = performance.now();
    // A second run of a graph query, with the index already built.
    await session.sql("SELECT count(*) FROM pagerank(karate)");
    const t3 = performance.now();
    await session.sql("SELECT count(*) FROM pagerank(karate)");
    const t4 = performance.now();
    // The structured API: run keeps the results; export writes one.
    const other = new mod.Session();
    const described = JSON.parse(await other.run(exportSql, 5));
    const last = described.length - 1;
    const csv = new TextDecoder().decode(other.export(last, "csv"));
    const shape = { statements: described.length, columns: described[last].columns.map((c) => c.name), shown: described[last].rows.length, total: described[last].totalRows };
    // The shell, a line at a time, with no width limit (as a pipe has none).
    // Every operation goes through WebShell.handle, the session protocol's
    // dispatch (design/console.md §4): the reply is {message, parts}.
    const shell = new mod.WebShell();
    const call = async (op, args) => {
      const reply = JSON.parse((await shell.handle(op, JSON.stringify(args), [])).message);
      if (!reply.ok) throw new Error(`${op}: ${reply.error.message}`);
      return reply.result;
    };
    // hello first: the session refuses anything else before it, and
    // another version.
    const early = JSON.parse((await shell.handle("width", JSON.stringify({ columns: 0 }), [])).message);
    if (early.ok || early.error.kind !== "protocol") throw new Error("a request before hello was answered");
    const v2 = JSON.parse((await shell.handle("hello", JSON.stringify({ protocol: 2 }), [])).message);
    if (v2.ok || v2.error.kind !== "protocol") throw new Error("hello took protocol 2");
    const hello = await call("hello", { protocol: 1, client: { name: "parity", kind: "agent" }, session: "new" });
    if (hello.transport !== "wasm" || hello.protocol !== 1) throw new Error(`hello: ${JSON.stringify(hello)}`);
    const memory = await call("memory", {});
    if (memory.kind !== "wasm" || !(memory.bytes > 0)) throw new Error(`memory: ${JSON.stringify(memory)}`);
    await call("width", { columns: 0 });
    // Kept results: query gives an id, fetch pages it, close drops it.
    const kept = await call("query", { sql: "SELECT i FROM range(0, 5) AS t(i)", rows: 2 });
    if (kept.result !== "r1" || kept.rows !== 5 || !kept.more) throw new Error(`query: ${JSON.stringify(kept)}`);
    const page = await call("fetch", { result: kept.result, offset: 2, rows: 3 });
    if (page.rows !== 3 || page.more) throw new Error(`fetch: ${JSON.stringify(page)}`);
    await call("close", { result: kept.result });
    const gone = JSON.parse((await shell.handle("fetch", JSON.stringify({ result: kept.result }), [])).message);
    if (gone.ok || gone.error.kind !== "not_found") throw new Error("a closed result was fetched");
    // Events: a request that changes the catalog answers with {"event": "catalog"}.
    // Every request that runs something answers with {"event": "activity"}
    // too, naming hello's client (URSA-17): a step is sent as `running` when
    // it starts and as `done`, with its result, when it ends (URSA-89).
    const named = (events: string, name: string) => JSON.parse(events).filter((e: any) => e.event === name);
    const defined = await shell.handle("query", JSON.stringify({ sql: "CREATE VIEW parity_v AS SELECT 1 AS x" }), []);
    if (JSON.stringify(named(defined.events, "catalog")) !== '[{"event":"catalog"}]') throw new Error(`events: ${defined.events}`);
    const quiet = await shell.handle("query", JSON.stringify({ sql: "SELECT * FROM parity_v" }), []);
    if (named(quiet.events, "catalog").length) throw new Error(`events of a query: ${quiet.events}`);
    const steps = named(quiet.events, "activity");
    if (steps.map((e: any) => e.state).join() !== "running,done" || steps[0].id !== steps[1].id) throw new Error(`activity: ${quiet.events}`);
    const ran = steps[1];
    if (ran?.op !== "query" || ran.summary !== "SELECT * FROM parity_v" || ran.rows !== 1 || ran.client?.name !== "parity" || !(ran.at > 0)) throw new Error(`activity: ${quiet.events}`);
    const listed = await call("history", {});
    if (listed.entries.length !== 3 || listed.entries[2].id !== ran.id) throw new Error(`history: ${JSON.stringify(listed)}`);
    const catalog = await call("catalog", {});
    if (!JSON.stringify(catalog).includes('"parity_v"')) throw new Error(`catalog: ${JSON.stringify(catalog)}`);
    if (hello.capabilities.includes("sources")) throw new Error("the browser has sources");
    const spans = await call("highlight", { sql: "SELECT 1" });
    if (spans.spans.length !== 2) throw new Error(`highlight: ${JSON.stringify(spans)}`);
    await call("feed", { line: "DROP VIEW parity_v;" });
    let shellOut = "";
    let shellErr = "";
    for (const line of sql.split("\n")) {
      const r = await call("feed", { line });
      shellOut += r.out;
      shellErr += r.err;
    }
    return { out, csv, shape, shellOut, shellErr, load: t1 - t0, script: t2 - t1, pagerankFirst: t3 - t2, pagerankWarm: t4 - t3, version: mod.version() };
  } catch (e) {
    return { error: String(e) };
  }
}, [script, EXPORT_SQL]);
await browser.close();
server.stop(true);

if ("error" in result) {
  console.error("browser failed: " + result.error);
  process.exit(1);
}
const ms = (x: number) => `${x.toFixed(0)} ms`;
console.log(
  `ursa-wasm ${result.version}: load+compile ${ms(result.load)}, whole script ${ms(result.script)}, ` +
    `pagerank(karate) ${ms(result.pagerankFirst)} then ${ms(result.pagerankWarm)}`,
);
const shapeOk =
  JSON.stringify(result.shape) === JSON.stringify({ statements: 3, columns: ["id", "pagerank"], shown: 5, total: 34 });
if (result.csv !== nativeCsv.stdout || !shapeOk) {
  console.error(`FAIL: run/export: shape ${JSON.stringify(result.shape)}; CSV ${result.csv === nativeCsv.stdout ? "matches" : "differs from"} native --format csv`);
  process.exit(1);
}
console.log("PASS: run() describes the results, and export() CSV is byte-identical to native --format csv");
const plain = (s: string) => s.replace(/\x1b\[[0-9;]*m/g, "");
if (result.shellErr || plain(result.shellOut) !== native.stdout) {
  const dir = mkdtempSync(join(tmpdir(), "ursa-parity-"));
  writeFileSync(join(dir, "native.txt"), native.stdout);
  writeFileSync(join(dir, "shell.txt"), plain(result.shellOut) + result.shellErr);
  console.error(`FAIL: the shell's output differs; see diff ${dir}/native.txt ${dir}/shell.txt`);
  process.exit(1);
}
console.log("PASS: the shell, fed a line at a time, prints what native prints (without its colour)");
if (result.out === native.stdout) {
  console.log(`PASS: browser output is byte-identical to native (${native.stdout.length} bytes)`);
  process.exit(0);
}
const dir = mkdtempSync(join(tmpdir(), "ursa-parity-"));
writeFileSync(join(dir, "native.txt"), native.stdout);
writeFileSync(join(dir, "browser.txt"), result.out);
console.error(`FAIL: outputs differ; see diff ${dir}/native.txt ${dir}/browser.txt`);
process.exit(1);
