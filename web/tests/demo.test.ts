// The hosted Console's stories (demo/stories.ts) and page (scripts/demo.ts),
// held to what they copy, and the Worker's answers for its host.
import { expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { MAP, MONTHS, setupAt, STORIES, storyOf } from "../demo/stories";
import { REPO, WEB } from "../scripts/common";
import { hostedPage } from "../scripts/demo";
import { pageView } from "../src/analytics";
import worker from "../src/index";

const DEMO = join(REPO, "usecases", "airlines", "console-demo");
const readme = readFileSync(join(DEMO, "README.md"), "utf8");
const block = (name: string) => readme.match(new RegExp(`<!-- ${name} -->\\s*\`\`\`sql\\n([\\s\\S]*?)\`\`\``))![1];
const flat = (sql: string) => sql.replace(/^ +/gm, "").trim();

test("the stories' SQL is the README's", () => {
  expect(flat(MAP)).toBe(flat(block("the map")));
  expect(flat(MONTHS)).toBe(flat(block("the months")));
});

test("the setup reads every file the page is served with, and no other", () => {
  const sql = setupAt(readFileSync(join(DEMO, "setup.sql"), "utf8"), "https://x.test/d");
  const read = [...sql.matchAll(/'https:\/\/x\.test\/d\/(\w+\.parquet)'/g)].map((m) => m[1]).sort();
  expect(read).toEqual(readdirSync(join(DEMO, "year")).filter((f) => f.endsWith(".parquet")).sort());
  expect(sql).not.toMatch(/'\w+\.parquet'/);
});

test("the address names a story; the first for one it does not know", () => {
  expect(STORIES.map((s) => storyOf(`?story=${s.id}`).id)).toEqual(["airport", "seasons", "freight"]);
  expect(storyOf("?story=nope").id).toBe("airport");
  expect(storyOf("").id).toBe("airport");
});

test("the hosted page loads the demo before the Console", () => {
  const html = hostedPage(readFileSync(join(WEB, "console", "console.html"), "utf8"));
  expect(html.indexOf("/console/demo.js")).toBeGreaterThan(0);
  expect(html.indexOf("/console/demo.js")).toBeLessThan(html.indexOf("/console/console.js"));
  expect(html).not.toContain("on this machine");
  // Not linked from the site yet, so not for search engines either.
  expect(html).toContain('<meta name="robots" content="noindex">');
});

const ask = async (url: string) => {
  const asked: string[] = [];
  const env = { ASSETS: { fetch: async (r: Request) => (asked.push(new URL(r.url).pathname), new Response("page")) }, ANALYTICS: { writeDataPoint() {} } };
  const response = await (worker as any).fetch(new Request(url), env);
  return { asked, status: response.status, to: response.headers.get("location"), csp: response.headers.has("content-security-policy") };
};

test("console.ursagraph.dev is the Console, and the shell's host sends /console/ there", async () => {
  expect(await ask("https://console.ursagraph.dev/?story=freight")).toEqual({ asked: ["/console/"], status: 200, to: null, csp: true });
  expect(await ask("https://shell.ursagraph.dev/")).toMatchObject({ asked: ["/"], status: 200 });
  expect(await ask("https://shell.ursagraph.dev/console/?story=freight")).toMatchObject({ asked: [], status: 302, to: "https://console.ursagraph.dev/?story=freight" });
  expect(await ask("https://pr-1-ursa-shell.cl-dixon.workers.dev/console/")).toMatchObject({ asked: ["/console/"], status: 200 });
});

test("its page loads are counted by story, and nothing typed is", () => {
  const entry = (path: string) => pageView(new Request(`https://console.ursagraph.dev${path}`, { headers: { "sec-fetch-dest": "document" } }), "US")?.blobs[0];
  expect(["/", "/console/", "/?story=seasons", "/?story=SELECT%201", "/?example=x%20y"].map(entry)).toEqual(["console:airport", "console:airport", "console:seasons", "console:other", "console:example"]);
  expect(entry("/console/demo.js")).toBeUndefined();
});
