// The hosted Console's datasets (demo/datasets.ts), agent (demo/agent.ts) and
// page (scripts/demo.ts), held to what they copy, and the Worker's answers for
// its host.
import { expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { basename, join } from "node:path";
import { agentFor } from "../demo/agent";
import { DATASETS, datasetOf, setupAt } from "../demo/datasets";
import { WEB } from "../scripts/common";
import { hostedPage } from "../scripts/demo";
import { FILES } from "../scripts/examples";
import { pageView } from "../src/analytics";
import worker from "../src/index";

test("each dataset's setup reads the files it is served with, and no other", () => {
  expect(Object.keys(FILES)).toEqual(DATASETS.map((d) => d.id));
  for (const d of DATASETS) {
    const sql = setupAt(d, "https://x.test/d");
    const read = [...sql.matchAll(/'https:\/\/x\.test\/d\/([\w.]+)'/g)].map((m) => m[1]).sort();
    const served = FILES[d.id].filter((f) => !f.endsWith(".md"));
    expect(read).toEqual(served.map((f) => basename(f)).sort());
    expect(sql).not.toMatch(/'\w+\.(parquet|csv)'|\{data\}/);
    // And each goes with its source and licence.
    expect(FILES[d.id].filter((f) => f.endsWith(".md"))).toHaveLength(1);
    expect(FILES[d.id].every(existsSync)).toBe(true);
  }
});

test("every dataset offers the same things", () => {
  for (const d of DATASETS) {
    expect(d.open).toMatch(/^-- .+\n\.graph /);
    expect(d.examples.length).toBeGreaterThanOrEqual(2);
    expect(d.setup).toContain(`CREATE PROPERTY GRAPH ${d.graph}\n`);
    // One agent: its steps differ only in the names they are given.
    expect(JSON.stringify(agentFor(d).steps.map((s) => s.op))).toBe('["note.post","repeat"]');
  }
});

test("the Console's core knows nothing of the datasets, but for the layer around it", () => {
  for (const file of ["core.js", "core-layout.js", "core-history.js", "encoding.js", "core.css"]) {
    const source = readFileSync(join(WEB, "console", file), "utf8");
    expect(source).not.toMatch(/examples\.js";/);
    for (const d of DATASETS) expect(source).not.toMatch(new RegExp(`${d.id}|${d.title}`, "i"));
  }
});

test("the address names a dataset; the first for one it does not know", () => {
  for (const d of DATASETS) expect(datasetOf(`?dataset=${d.id}`)).toBe(d);
  expect(datasetOf("?dataset=nope").id).toBe("karate");
  expect(datasetOf("").id).toBe("karate");
});

test("the hosted page loads the demo before the Console", () => {
  const html = hostedPage(readFileSync(join(WEB, "console", "console.html"), "utf8"), true);
  expect(html.indexOf("/console/demo.js")).toBeGreaterThan(0);
  expect(html.indexOf("/console/demo.js")).toBeLessThan(html.indexOf("/console/console.js"));
  expect(html).not.toContain("on this machine");
  // Not linked from the site yet, so not for search engines either.
  expect(html).toContain('<meta name="robots" content="noindex">');
});

test("the hosted core has the examples only, and no agent", () => {
  const html = hostedPage(readFileSync(join(WEB, "console", "core.html"), "utf8"));
  expect(html).toContain('<meta name="ursa-examples" content="only">');
  expect(html).toContain("/console/core.js");
  expect(html).not.toContain("/console/demo.js");
  expect(html).toContain('<meta name="robots" content="noindex">');
});

const ask = async (url: string) => {
  const asked: string[] = [];
  const env = { ASSETS: { fetch: async (r: Request) => (asked.push(new URL(r.url).pathname), new Response("page")) }, ANALYTICS: { writeDataPoint() {} } };
  const response = await (worker as any).fetch(new Request(url), env);
  return { asked, status: response.status, to: response.headers.get("location"), csp: response.headers.has("content-security-policy") };
};

test("console.ursagraph.dev is the Console, and the shell's host sends /console/ there", async () => {
  expect(await ask("https://console.ursagraph.dev/?dataset=crates")).toEqual({ asked: ["/console/"], status: 200, to: null, csp: true });
  expect(await ask("https://shell.ursagraph.dev/")).toMatchObject({ asked: ["/release/"], status: 200 });
  expect(await ask("https://shell.ursagraph.dev/console/?dataset=crates")).toMatchObject({ asked: [], status: 302, to: "https://console.ursagraph.dev/?dataset=crates" });
  expect(await ask("https://pr-1-ursa-shell.cl-dixon.workers.dev/console/")).toMatchObject({ asked: ["/console/"], status: 200 });
});

test("shell.ursagraph.dev has the latest release's assets, and every other host main's", async () => {
  const asked = async (url: string) => (await ask(url)).asked;
  for (const path of ["/", "/engine/engine.json", "/assets/index-1.js", "/usecases/airlines/routes.parquet", "/nothing", "/release/"]) {
    expect(await asked(`https://shell.ursagraph.dev${path}`)).toEqual([`/release${path}`]);
    for (const host of ["console.ursagraph.dev", "ursa-shell.cl-dixon.workers.dev"])
      if (path !== "/") expect(await asked(`https://${host}${path}`)).toEqual([path]);
  }
  expect(await asked("https://ursa-shell.cl-dixon.workers.dev/")).toEqual(["/"]);

  // The engines are one set, by content: a release's is asked of the bucket, not the assets.
  const keys: string[] = [];
  const env = { DATA: { get: async (key: string) => (keys.push(key), null) }, ANALYTICS: { writeDataPoint() {} } };
  await (worker as any).fetch(new Request("https://shell.ursagraph.dev/engine/0123456789abcdef.wasm"), env);
  expect(keys).toEqual(["engine/0123456789abcdef.wasm.br"]);
});

test("a redirect on shell.ursagraph.dev does not name the release's directory", async () => {
  const env = { ASSETS: { fetch: async () => new Response(null, { status: 307, headers: { location: "/release/?example=tour" } }) }, ANALYTICS: { writeDataPoint() {} } };
  const response = await (worker as any).fetch(new Request("https://shell.ursagraph.dev/index.html?example=tour"), env);
  expect([response.status, response.headers.get("location")]).toEqual([307, "/?example=tour"]);
});

test("its page loads are counted by dataset, and nothing typed is", () => {
  const entry = (path: string) => pageView(new Request(`https://console.ursagraph.dev${path}`, { headers: { "sec-fetch-dest": "document" } }), "US")?.blobs[0];
  expect(["/", "/console/", "/?dataset=SELECT%201"].map(entry)).toEqual(["console:karate", "console:karate", "console:other"]);
  expect(DATASETS.map((d) => entry(`/?dataset=${d.id}`))).toEqual(DATASETS.map((d) => `console:${d.id}`));
  expect(entry("/console/demo.js")).toBeUndefined();
});
