// The benchmark page's arithmetic and its charts, from benchmarks/board/board.json.
// The page draws them at build time, and the browser again when a control
// changes. No Astro imports.

export type Clock = "files" | "loaded";
export type Cell = { status: string } & Partial<Record<Clock, number>>;
export type Cells = Record<string, Cell>;
export interface Named {
	id: string;
	name: string;
}
export interface Graph {
	id: string;
	name: string;
	edges: number;
	rows: Record<string, Cells>;
}

export function duration(s: number): string {
	if (s < 0.001) return "<1 ms";
	if (s < 0.0995) return `${Math.round(s * 1000)} ms`;
	return `${s < 99.5 ? s.toFixed(1) : Math.round(s)} s`;
}
export const times = (n: number) => `×${n < 9.95 ? n.toFixed(1) : Math.round(n)}`;
export const millions = (n: number) =>
	n < 1e6 ? `${Math.round(n / 1000)} thousand` : `${(n / 1e6).toFixed(1).replace(/\.0$/, "")} million`;

// Why a tool that was asked has no time. "Not tested" is a tool with no direct
// equivalent of the task: GAP estimates betweenness, for one.
const NONE: Record<string, string> = {
	unsupported: "not tested",
	timeout: "timed out",
	memory: "out of memory",
	error: "failed",
	disagreed: "different answer",
};

export interface Bar {
	id: string;
	name: string;
	/** What the bar measures, or why there is none. */
	value: number | string;
	/** Shown under the tools, outside their order: see REFERENCE. */
	reference?: boolean;
}

/** GAP is hand-written research code: how fast a task can go, not a rival. It is
 * drawn below the tools and never ranked. */
export const REFERENCE = "gap";

/** A bar per tool, the shortest first, those without a value after them, and a reference last. */
export function chart(bars: Bar[], label: (value: number) => string): string {
	const size = (bar: Bar) => (typeof bar.value === "number" ? bar.value : Number.POSITIVE_INFINITY);
	const longest = Math.max(...bars.map(size).filter(Number.isFinite));
	const rows = bars
		.toSorted((a, b) => {
			const order = Number(a.reference ?? false) - Number(b.reference ?? false);
			return order || (size(a) === size(b) ? 0 : size(a) - size(b));
		})
		.map(({ id, name, value, reference }) => {
			const bar =
				typeof value === "number"
					? `<span class="bar" style="--size:${(value / longest).toFixed(4)}"></span><span>${label(value)}</span>`
					: `<span class="none">${value}</span>`;
			const kind = id === "ursa" ? ' class="us"' : reference ? ' class="reference"' : "";
			return `<div${kind}><dt>${name}</dt><dd>${bar}${reference ? "<small>speed reference</small>" : ""}</dd></div>`;
		});
	return `<dl class="chart">${rows.join("")}</dl>`;
}

/** The bars of one test. A tool that wasn't asked, or can't start from files, has none. */
export function bars(cells: Cells, tools: Named[], clock: Clock): Bar[] {
	return tools.flatMap(({ id, name }) => {
		const cell = cells[id];
		const value = cell?.[clock] ?? NONE[cell?.status];
		if (value === undefined) return [];
		if (id !== REFERENCE) return [{ id, name, value }];
		// A reference with no time says nothing.
		return typeof value === "number" ? [{ id, name, value, reference: true }] : [];
	});
}

const UNFINISHED = ["timeout", "memory"];

/**
 * Each tool's time over the fastest one's: the geometric mean over the tests
 * that every tool was given. One that a tool couldn't finish counts as `limit`
 * seconds, or giving up would raise a tool's rank. A tool with no time at all is
 * left out, and so is the reference.
 */
export function ranking(tests: Cells[], tools: Named[], clock: Clock, limit: number): { bars: Bar[]; counted: number } {
	const ran = able(tools, tests, clock).filter(({ id }) => id !== REFERENCE);
	const time = (cell?: Cell) => cell?.[clock] ?? (UNFINISHED.includes(cell?.status ?? "") ? limit : undefined);
	const all = tests.map((cells) => ran.map(({ id }) => time(cells[id])));
	const complete = all.filter((test): test is number[] => test.length > 0 && test.every((time) => time !== undefined));
	return {
		counted: complete.length,
		bars: complete.length
			? ran.map((tool, i) => ({
					...tool,
					value: Math.exp(complete.reduce((sum, test) => sum + Math.log(test[i] / Math.min(...test)), 0) / complete.length),
				}))
			: [],
	};
}

export interface Board {
	tasks: Named[];
	tools: Named[];
	graphs: Graph[];
	/** Seconds a tool had for one run. */
	limit: number;
	queries: { name: string; cells: Cells }[];
}
export interface Choice {
	clock: Clock;
	graph: string;
	task: string;
}

const panel = (title: string, note: string, drawn: string) =>
	`<div class="test"><h3>${title}${note && ` <small>${note}</small>`}</h3>${drawn}</div>`;
const count = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"}`;
/** The tools that have any time on this clock: GAP can't start from Parquet files. */
const able = (tools: Named[], tests: Cells[], clock: Clock) =>
	tools.filter(({ id }) => tests.some((cells) => cells[id]?.[clock] !== undefined));
const finished = (cells: Cells) => Object.values(cells).some((cell) => cell.status === "ok");

/** The four tabs, each as HTML, for one choice of controls. */
export const views: Record<string, (board: Board, choice: Choice) => string> = {
	tasks({ tasks, tools, graphs }, { clock, graph }) {
		const { rows } = graphs.find((g) => g.id === graph)!;
		const shown = able(tools, Object.values(rows), clock);
		return tasks
			.filter((task) => finished(rows[task.id]))
			.map((task) => panel(task.name, "", chart(bars(rows[task.id], shown, clock), duration)))
			.join("");
	},
	graphs({ tools, graphs }, { clock, task }) {
		const shown = able(tools, graphs.flatMap((graph) => Object.values(graph.rows)), clock);
		return graphs
			.filter((graph) => finished(graph.rows[task]))
			.toSorted((a, b) => b.edges - a.edges)
			.map((graph) => panel(graph.name, `${millions(graph.edges)} edges`, chart(bars(graph.rows[task], shown, clock), duration)))
			.join("");
	},
	ranking({ tools, graphs, limit }, { clock }) {
		const large = graphs.filter((graph) => graph.edges > 1e6);
		const { bars, counted } = ranking(large.flatMap((graph) => Object.values(graph.rows)), tools, clock, limit);
		return panel("Graphs over a million edges", count(counted, "test"), chart(bars, times));
	},
	queries({ tools, queries, limit }, { clock }) {
		const { bars: ranked, counted } = ranking(queries.map((q) => q.cells), tools, clock, limit);
		const each = queries.map((q) => panel(q.name, "", chart(bars(q.cells, tools, clock), duration)));
		return `${panel("All queries together", `the ${counted} that all three ran`, chart(ranked, times))}
			<details><summary>Each of the ${queries.length} queries, in seconds</summary><div class="tests">${each.join("")}</div></details>`;
	},
};
