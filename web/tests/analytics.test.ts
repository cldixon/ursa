// The Worker's page-load count (src/analytics.ts): what it counts, what it
// writes, and that nothing a visitor typed can reach it.
import { expect, test } from "bun:test";
import { pageView } from "../src/analytics";

const load = (url: string, headers: Record<string, string> = {}, method = "GET") =>
	new Request(url, { method, headers: { "sec-fetch-dest": "document", ...headers } });

test("a page load on the production host is counted, with coarse fields", () => {
	const view = pageView(
		load("https://shell.ursagraph.dev/", {
			referer: "https://ursagraph.dev/docs/quickstart/?x=1",
			"user-agent": "Mozilla/5.0 (iPhone) Mobile Safari",
		}),
		"DE",
	);
	expect(view).toEqual({
		indexes: ["shell"],
		blobs: ["shell", "DE", "ursagraph.dev", "phone"],
		doubles: [1],
	});
});

test("the entry: the tour, a dataset, or other for a name that is not a word", () => {
	expect(pageView(load("https://shell.ursagraph.dev/?dataset=tour"), "US")?.blobs[0]).toBe("tour");
	expect(pageView(load("https://shell.ursagraph.dev/?dataset=karate"), "US")?.blobs[0]).toBe("dataset:karate");
	expect(pageView(load("https://shell.ursagraph.dev/?dataset=SELECT%20*%20FROM%20x"), "US")?.blobs[0]).toBe(
		"dataset:other",
	);
});

test("no referrer, a bad one or a non-web one is direct; no country is XX; a desktop", () => {
	const blobs = (headers: Record<string, string>, country?: string) =>
		pageView(load("https://shell.ursagraph.dev/index.html", headers), country)?.blobs;
	expect(blobs({})).toEqual(["shell", "XX", "direct", "desktop"]);
	expect(blobs({ referer: "not a url" }, "T1")?.[1]).toBe("XX");
	expect(blobs({ referer: "not a url" })?.[2]).toBe("direct");
	expect(blobs({ referer: "android-app://com.example/" })?.[2]).toBe("direct");
});

test("only page loads on the production host are counted", () => {
	expect(pageView(load("https://pr-596-ursa-shell.cl-dixon.workers.dev/"), "US")).toBeNull();
	expect(pageView(load("http://localhost:8788/"), "US")).toBeNull();
	expect(pageView(load("https://shell.ursagraph.dev/data/karate_edges.parquet"), "US")).toBeNull();
	expect(pageView(load("https://shell.ursagraph.dev/assets/index.js"), "US")).toBeNull();
	expect(pageView(load("https://shell.ursagraph.dev/", {}, "HEAD"), "US")).toBeNull();
	expect(pageView(load("https://shell.ursagraph.dev/", { "sec-fetch-dest": "empty" }), "US")).toBeNull();
	expect(pageView(new Request("https://shell.ursagraph.dev/"), "US")).toBeNull();
});
