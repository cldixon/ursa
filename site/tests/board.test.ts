import { expect, test } from "bun:test";
import { duration, type Grid, renderGrid, summarize, testsOf } from "../src/board";

const ok = (loaded: number, files?: number) => ({ status: "ok", loaded, files });
const grid: Grid = {
	tools: [
		{ id: "gap", name: "GAP" },
		{ id: "nx", name: "NetworkX" },
		{ id: "ursa", name: "Ursa" },
	],
	tasks: [
		{ id: "pr", name: "PageRank" },
		{ id: "bc", name: "Betweenness" },
	],
	graphs: [
		{
			id: "g",
			kind: "Web",
			what: "",
			nodes: 1,
			edges: 5e6,
			rows: {
				pr: { gap: ok(1), nx: ok(16, 20), ursa: ok(4, 10) },
				bc: { gap: { status: "unsupported" }, nx: ok(2, 3), ursa: ok(2, 6) },
			},
		},
	],
};

test("the yardstick is each test's fastest tool, and the mean is geometric", () => {
	const tests = testsOf(grid, "loaded");
	expect(summarize(tests, "ursa")).toEqual({ typical: 2, first: 1, ran: 2 });
	expect(summarize(tests, "nx")).toEqual({ typical: 4, first: 1, ran: 2 });
	expect(summarize(tests, "gap")).toEqual({ typical: 1, first: 1, ran: 1 });
});

test("a clock a tool has no time on leaves it out", () => {
	expect(summarize(testsOf(grid, "files"), "gap")).toBeUndefined();
	expect(renderGrid(grid, { clock: "files", rows: "tasks", pick: "all", tools: ["gap"] })).toContain("no figure");
});

test("hiding a tool changes no number", () => {
	const view = { clock: "loaded", rows: "tasks", pick: "g" } as const;
	const html = renderGrid(grid, { ...view, tools: ["ursa"] });
	expect(html).toContain("4.0 s<small>4.0×</small>");
	expect(html).not.toContain("GAP");
	expect(renderGrid(grid, { ...view, tools: ["gap"] })).toContain("not offered");
});

test("times read well at any size", () => {
	expect([0.0002, 0.0425, 1.234, 516.3].map(duration)).toEqual(["<1 ms", "43 ms", "1.2 s", "516 s"]);
});
