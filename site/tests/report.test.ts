import { describe, expect, test } from "bun:test";
import { parsePostPath } from "../src/posts";
import { cellNumber, parseBlock, parseTables, pickTable, renderReport } from "../src/report";
import { linkParts, runCommands, type UseCase } from "../src/usecase";

const REPORT = `## A comparison

- Host: a machine | not a table

| Question | ursa | networkx | check |
|---|---:|---:|---|
| degree | 0.021 | 0.117 (0.000) | pass (exact) |
| a \\| b | 1,200.5 | **unsupported** | \`x\` < 1 |

\`\`\`
| not | this |
|---|---|
\`\`\`

| Step | Seconds |
|:--|--:|
| one | 2 |
`;

describe("report tables", () => {
	test("reads each table, its alignment and its escaped pipes", () => {
		const [first, second, ...rest] = parseTables(REPORT);
		expect(rest).toEqual([]);
		expect(first.columns).toEqual(["Question", "ursa", "networkx", "check"]);
		expect(first.right).toEqual([false, true, true, false]);
		expect(first.rows[1]).toEqual(["a | b", "1,200.5", "**unsupported**", "`x` < 1"]);
		expect(second.rows).toEqual([["one", "2"]]);
	});

	test("picks the table with the columns, and says what is missing", () => {
		const tables = parseTables(REPORT);
		const file = "reports/r.md";
		expect(pickTable(tables, { file, columns: ["Seconds"] })).toBe(tables[1]);
		expect(() => pickTable(tables, { file, columns: ["igraph"] })).toThrow("igraph");
		expect(() => pickTable([], { file })).toThrow("no table");
		expect(() => pickTable(tables, { file, table: 3 })).toThrow("no table 3");
		// Two tables would do: the post must say which.
		expect(() => pickTable([tables[0], tables[0]], { file, columns: ["ursa"] })).toThrow("table: 1");
	});

	test("reads the number a cell starts with", () => {
		expect(cellNumber("22.292 (22.194)")).toBe(22.292);
		expect(cellNumber("1,200.5")).toBe(1200.5);
		expect(cellNumber("**unsupported**")).toBeUndefined();
	});

	test("checks the block's settings", () => {
		expect(parseBlock("file: reports/r.md\ncolumns: [a, b]").columns).toEqual(["a", "b"]);
		expect(() => parseBlock("file: ../other/reports/r.md")).toThrow("reports/");
		expect(() => parseBlock("file: reports/r.md\ncolums: [a]")).toThrow("colums");
		expect(() => parseBlock("file: reports/r.md\ncolumns: a")).toThrow("list");
	});

	test("renders the columns asked for, escaped, and names the report", () => {
		const block = { file: "reports/r.md", columns: ["Question", "check"], caption: "Checks." };
		const html = renderReport(block, REPORT, "https://example.org/r.md");
		expect(html).toContain('<th scope="row">a | b</th><td><code>x</code> &lt; 1</td>');
		expect(html).toContain('Checks. From <a href="https://example.org/r.md">reports/r.md</a>.');
		expect(html).not.toContain("networkx");
		expect(html).not.toContain("report-chart");
		// Markdown ends an HTML block at a blank line.
		expect(html).not.toContain("\n");
	});

	test("charts numbers on one scale, and leaves a cell with none as text", () => {
		const html = renderReport({ file: "reports/r.md", chart: ["ursa", "networkx"] }, REPORT, "#");
		expect(html).toContain('style="width:100.00%"></span><span class="value">1,200.5</span>');
		expect(html).toContain('<span class="track"><span class="value"><strong>unsupported</strong></span>');
		expect(() => renderReport({ file: "reports/r.md", chart: ["check"] }, REPORT, "#")).toThrow("no numbers");
	});
});

test("a post's path gives its use case and id", () => {
	expect(parsePostPath("airlines/post.md")).toEqual({ usecase: "airlines", id: "airlines" });
	expect(parsePostPath("airlines/post-t100.md")).toEqual({ usecase: "airlines", id: "airlines-t100" });
	expect(parsePostPath("_template/post.md")).toBeUndefined();
	expect(parsePostPath("airlines/README.md")).toBeUndefined();
});

describe("Run it yourself", () => {
	const size = { what: "", data: "x", machine: "" };
	const spec: UseCase = { slug: "s", name: "S", story: "", sources: [], sizes: { sample: size } };

	test("runs mid when the use case has one, else the sample", () => {
		expect(runCommands(spec).commands).toEqual(["python3 usecases/s/run.py --size sample"]);
		expect(runCommands({ ...spec, sizes: { sample: size, mid: { ...size, data: "" } } }).full).toBe(false);
		expect(runCommands({ ...spec, sizes: { sample: size, mid: size } }).commands).toEqual([
			"python3 usecases/s/fetch.py",
			"python3 usecases/s/prep.py --size mid",
			"python3 usecases/s/run.py --size mid",
		]);
	});

	test("links a licence to its text", () => {
		expect(linkParts("ODbL 1.0; https://x.org/L")).toEqual([{ text: "ODbL 1.0", href: "https://x.org/L" }]);
		expect(linkParts("Policy; https://x.org/p. Only counts")).toEqual([
			{ text: "Policy", href: "https://x.org/p" },
			{ text: ". Only counts" },
		]);
		expect(linkParts("None stated (https://x.org/y)")).toEqual([
			{ text: "None stated (" },
			{ text: "https://x.org/y", href: "https://x.org/y" },
			{ text: ")" },
		]);
		expect(linkParts("Public domain")).toEqual([{ text: "Public domain" }]);
	});
});
