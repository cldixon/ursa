import { expect, test } from "bun:test";
import { bars, type Cells, chart, duration, ranking, times } from "../src/board";

const ok = (loaded: number, files?: number) => ({ status: "ok", loaded, files });
const tools = ["ursa", "nx", "gap"].map((id) => ({ id, name: id.toUpperCase() }));
const pr: Cells = { gap: ok(1), nx: ok(16, 20), ursa: ok(4, 10) };
const bc: Cells = { gap: { status: "unsupported" }, nx: ok(1, 3), ursa: ok(4, 6) };

test("the ranking is time over the fastest, whoever that is", () => {
	const { bars, counted } = ranking([pr, bc], tools.slice(0, 2), "loaded", 600);
	expect(counted).toBe(2);
	expect(bars.map((b) => b.value)).toEqual([2, 2]);
});

test("the ranking counts only tests that every tool was given", () => {
	const { counted } = ranking([pr, { ...bc, nx: { status: "unsupported" } }], tools, "loaded", 600);
	expect(counted).toBe(1);
});

test("a test that a tool couldn't finish counts as the time limit", () => {
	const { bars, counted } = ranking([pr, { ...bc, nx: { status: "timeout" } }], tools, "files", 600);
	expect(counted).toBe(2);
	expect(bars.map((b) => Math.round((b.value as number) ** 2))).toEqual([1, 200]);
});

test("the reference is never ranked, and is drawn last with its label", () => {
	expect(ranking([pr, bc], tools, "loaded", 600).bars.map((b) => b.id)).toEqual(["ursa", "nx"]);
	const html = chart(bars(pr, tools, "loaded"), duration);
	expect([...html.matchAll(/<dt>(\w+)/g)].map((m) => m[1])).toEqual(["URSA", "NX", "GAP"]);
	expect(html.match(/speed reference/g)).toHaveLength(1);
});

test("a test's bars say why a time is missing, and leave out a tool that wasn't asked", () => {
	expect(bars({ nx: { status: "timeout" } }, tools, "loaded")[0].value).toBe("timed out");
	expect(bars(bc, tools, "loaded").map((b) => b.id)).toEqual(["ursa", "nx"]);
	expect(bars(pr, tools, "files").map((b) => b.id)).toEqual(["ursa", "nx"]);
	expect(bars({ ...pr, nx: { status: "not run" } }, tools, "loaded").map((b) => b.id)).toEqual(["ursa", "gap"]);
});

test("a chart puts the shortest bar first, Ursa or not", () => {
	const html = chart([{ id: "x", name: "X", value: "not tested" }, ...bars(bc, tools, "loaded")], duration);
	expect([...html.matchAll(/<dt>(\w+)/g)].map((m) => m[1])).toEqual(["NX", "URSA", "X"]);
	expect(html).toContain("--size:1.0000");
	expect(html).toContain("--size:0.2500");
});

test("numbers read well at any size", () => {
	expect([0.0002, 0.0425, 0.43, 1.234, 12.9, 435.6].map(duration)).toEqual(["<1 ms", "43 ms", "0.4 s", "1.2 s", "12.9 s", "436 s"]);
	expect([1, 7.57, 14.2].map(times)).toEqual(["×1.0", "×7.6", "×14"]);
});
