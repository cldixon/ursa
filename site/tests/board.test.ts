import { expect, test } from "bun:test";
import { type Cells, duration, inWords, timesTable, versus } from "../src/board";

const ok = (loaded: number, files?: number) => ({ status: "ok", loaded, files });
const pr: Cells = { gap: ok(1), nx: ok(16, 20), ursa: ok(4, 10) };
const bc: Cells = { gap: { status: "unsupported" }, nx: ok(1, 3), ursa: ok(4, 6) };

test("Ursa against a tool is the geometric mean, wins and losses alike", () => {
	expect(versus([pr, bc], "nx", "loaded")).toEqual({ ratio: 1, ran: 2, wins: 1 });
	expect(versus([pr, bc], "gap", "loaded")).toEqual({ ratio: 0.25, ran: 1, wins: 0 });
	expect(versus([pr, bc], "gap", "files")).toBeUndefined();
});

test("a ratio reads as faster or slower", () => {
	expect([6.93, 2.23, 2, 1.05, 0.95, 0.44, 0.2].map(inWords)).toEqual([
		"7× faster",
		"2.2× faster",
		"2× faster",
		"about the same",
		"about the same",
		"2.3× slower",
		"5× slower",
	]);
});

test("the table marks the fastest, whoever it is, and says why a time is missing", () => {
	const tools = [
		{ id: "ursa", name: "Ursa" },
		{ id: "gap", name: "GAP" },
	];
	const graph = { id: "g", name: "G", edges: 1, rows: { pr, bc } };
	const tasks = [
		{ id: "pr", name: "PageRank" },
		{ id: "bc", name: "Betweenness" },
	];
	const html = timesTable(tasks, tools, graph, "loaded");
	expect(html).toContain("<strong>1.0 s</strong>");
	expect(html).toContain("not offered");
	expect(timesTable(tasks, tools, graph, "files")).toContain(">–</td>");
});

test("times read well at any size", () => {
	expect([0.0002, 0.0425, 0.43, 1.234, 435.6].map(duration)).toEqual(["<1 ms", "43 ms", "0.4 s", "1.2 s", "436 s"]);
});
