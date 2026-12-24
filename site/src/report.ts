// The ```report block in a post: a table, and a bar chart if asked, read from a
// report committed under usecases/<slug>/reports/, so a post's numbers are
// always a report's. The block is YAML (usecases/_template/post.md shows it).
// This file is the parsing and the HTML; src/post-markdown.ts finds the blocks
// and reads the files. Styles: src/styles/blog.css.
import { parse } from "yaml";

export interface Table {
	columns: string[];
	/** Per column, true when the report right-aligns it (`---:`), as it does numbers. */
	right: boolean[];
	rows: string[][];
}

export interface ReportBlock {
	file: string;
	columns?: string[];
	chart?: string[];
	caption?: string;
	/** Which table, from 1, when several in the report have the columns. */
	table?: number;
}

const KEYS = ["file", "columns", "chart", "caption", "table"];

/** The block's settings, checked. */
export function parseBlock(source: string): ReportBlock {
	const block = parse(source);
	if (!block || typeof block !== "object" || Array.isArray(block)) {
		throw new Error("the block is not `key: value` lines");
	}
	const unknown = Object.keys(block).find((key) => !KEYS.includes(key));
	if (unknown) throw new Error(`unknown key \`${unknown}\` (the keys are ${KEYS.join(", ")})`);
	const { file, columns, chart, caption, table } = block;
	// Only a report: its folder is also what the site's workflows watch.
	if (typeof file !== "string" || !/^reports\/[^/]+\.md$/.test(file)) {
		throw new Error("`file` must name a report, as reports/<name>.md");
	}
	for (const [key, value] of Object.entries({ columns, chart })) {
		if (value === undefined) continue;
		if (!Array.isArray(value) || !value.length || value.some((v) => typeof v !== "string")) {
			throw new Error(`\`${key}\` must be a list of column names`);
		}
	}
	if (caption !== undefined && typeof caption !== "string") throw new Error("`caption` must be text");
	if (table !== undefined && !(Number.isInteger(table) && table > 0)) {
		throw new Error("`table` must be a number, from 1");
	}
	return { file, columns, chart, caption, table };
}

/** One row's cells. A `\|` is a pipe in a cell, not the end of one. */
const cells = (line: string) =>
	line
		.trim()
		.replace(/^\|/, "")
		.replace(/(?<!\\)\|$/, "")
		.split(/(?<!\\)\|/)
		.map((cell) => cell.trim().replaceAll("\\|", "|"));

const isRule = (line: string | undefined) =>
	line !== undefined && line.includes("|") && cells(line).every((cell) => /^:?-+:?$/.test(cell));

/** Every pipe table in a Markdown report, in order. */
export function parseTables(markdown: string): Table[] {
	const lines = markdown.split(/\r?\n/);
	const tables: Table[] = [];
	let fenced = false;
	for (let i = 0; i < lines.length; i++) {
		if (/^\s*(```|~~~)/.test(lines[i])) fenced = !fenced;
		if (fenced || !lines[i].includes("|") || !isRule(lines[i + 1])) continue;
		const columns = cells(lines[i]);
		const right = cells(lines[i + 1]).map((cell) => /^-+:$/.test(cell));
		const rows: string[][] = [];
		for (i += 2; i < lines.length && lines[i].includes("|"); i++) {
			const row = cells(lines[i]);
			rows.push(columns.map((_, c) => row[c] ?? ""));
		}
		i--;
		tables.push({ columns, right, rows });
	}
	return tables;
}

/** The table the block means: the only one with every column it names, or the one `table` says. */
export function pickTable(tables: Table[], { file, columns = [], chart = [], table }: ReportBlock): Table {
	if (!tables.length) throw new Error(`${file} has no table`);
	const wanted = [...columns, ...chart];
	const missing = (t: Table) => wanted.filter((column) => !t.columns.includes(column));
	const describe = (t: Table) => t.columns.join(", ");
	if (table !== undefined) {
		const chosen = tables[table - 1];
		if (!chosen) throw new Error(`${file} has no table ${table} (it has ${tables.length})`);
		const [first] = missing(chosen);
		if (first) throw new Error(`table ${table} of ${file} has no column "${first}" (it has ${describe(chosen)})`);
		return chosen;
	}
	const found = tables.filter((t) => !missing(t).length);
	if (!found.length) {
		const has = tables.map(describe).join("; ");
		throw new Error(`no table in ${file} has the columns ${wanted.join(", ")} (it has ${has})`);
	}
	if (found.length > 1) {
		const numbers = found.map((t) => tables.indexOf(t) + 1).join(", ");
		throw new Error(`tables ${numbers} of ${file} all have those columns: say which with \`table: ${numbers[0]}\``);
	}
	return found[0];
}

/** The number a cell starts with: 22.292 for "22.292 (22.194)", undefined for "**unsupported**". */
export function cellNumber(cell: string): number | undefined {
	const found = cell.replaceAll("*", "").match(/^-?\d[\d,]*(\.\d+)?(e[+-]?\d+)?/i)?.[0];
	return found === undefined ? undefined : Number(found.replaceAll(",", ""));
}

const escape = (text: string) =>
	text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");

/** A cell as HTML: text, with the bold and code the reports use. */
const inline = (cell: string) =>
	escape(cell)
		.replace(/`([^`]+)`/g, "<code>$1</code>")
		.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");

/** The block as HTML: the chart if asked, the table, and a caption that names the report. */
export function renderReport(block: ReportBlock, report: string, reportUrl: string): string {
	const table = pickTable(parseTables(report), block);
	const columns = block.columns ?? table.columns;
	const at = columns.map((column) => table.columns.indexOf(column));
	const side = (c: number) => (table.right[c] ? ' class="right"' : "");
	const label = escape(block.caption ?? `Table from ${block.file}`);

	const head = at.map((c) => `<th scope="col"${side(c)}>${inline(table.columns[c])}</th>`).join("");
	const body = table.rows
		.map((row) => {
			const [first, ...rest] = at;
			const others = rest.map((c) => `<td${side(c)}>${inline(row[c])}</td>`).join("");
			return `<tr><th scope="row">${inline(row[first])}</th>${others}</tr>`;
		})
		.join("");

	return [
		'<figure class="report not-content">',
		block.chart ? renderChart(table, at[0], block) : "",
		// It scrolls sideways on a phone, so the keyboard must reach it.
		`<div class="report-table" role="region" aria-label="${label}" tabindex="0">`,
		`<table><thead><tr>${head}</tr></thead><tbody>${body}</tbody></table>`,
		"</div>",
		`<figcaption>${block.caption ? `${inline(block.caption)} ` : ""}`,
		`From <a href="${escape(reportUrl)}">${escape(block.file)}</a>.</figcaption>`,
		"</figure>",
	].join("");
}

/**
 * Horizontal bars, one group per row and one bar per chart column, all on one
 * scale from zero. Each bar has its column's name and its value beside it, so
 * no bar is told apart by colour alone. The table under it has the same
 * values, so a screen reader is given only the table.
 */
function renderChart(table: Table, label: number, { file, chart = [] }: ReportBlock): string {
	const at = chart.map((column) => table.columns.indexOf(column));
	const values = table.rows.flatMap((row) => at.map((c) => cellNumber(row[c])));
	const max = Math.max(...values.map((v) => v ?? 0));
	if (max <= 0) throw new Error(`no numbers to chart in ${chart.join(", ")} of ${file}`);
	if (values.some((v) => v !== undefined && v < 0)) throw new Error(`can't chart negative numbers in ${file}`);
	const bar = (row: string[], c: number) => {
		const value = cellNumber(row[c]);
		// No number, no bar: "unsupported" is not a short time.
		const mark = value === undefined ? "" : `<span class="bar" style="width:${((100 * value) / max).toFixed(2)}%"></span>`;
		// The value alone: the brackets after it stay in the table.
		const text = value === undefined ? row[c] : row[c].replaceAll("*", "").split(" ")[0];
		return [
			`<div class="report-bar"><span class="name">${inline(table.columns[c])}</span>`,
			`<span class="track">${mark}<span class="value">${inline(text)}</span></span></div>`,
		].join("");
	};
	const groups = table.rows.map(
		(row) => `<div class="report-group"><div class="label">${inline(row[label])}</div>${at.map((c) => bar(row, c)).join("")}</div>`,
	);
	return `<div class="report-chart" aria-hidden="true">${groups.join("")}</div>`;
}
