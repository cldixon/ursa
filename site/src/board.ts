// The benchmark page's arithmetic and its grid, from benchmarks/board/board.json.
// The page runs it once to build the first view, and the browser again on each
// change of a control, so both show the same thing. No Astro imports.

export type Clock = "files" | "loaded";
export type Cell = { status: string } & Partial<Record<Clock, number>>;
export interface Named {
	id: string;
	name: string;
}
export interface Graph {
	id: string;
	kind: string;
	what: string;
	nodes: number;
	edges: number;
	rows: Record<string, Record<string, Cell>>;
}
export interface Grid {
	tools: Named[];
	tasks: Named[];
	graphs: Graph[];
}
/** Seconds by tool, for the tools that finished: one task on one graph. */
export type Test = Record<string, number>;

export interface View {
	clock: Clock;
	/** What the rows are. The other of the two is chosen, or "all" of it. */
	rows: "tasks" | "graphs";
	pick: string;
	/** The tools shown. Hiding one changes no number. */
	tools: string[];
}

const timesOf = (cells: Record<string, Cell>, clock: Clock): Test =>
	Object.fromEntries(Object.entries(cells).flatMap(([tool, cell]) => (cell[clock] === undefined ? [] : [[tool, cell[clock]]])));

/** Each task on each graph that at least two tools finished: one tool alone compares nothing. */
export function testsOf(grid: Grid, clock: Clock, task?: string, graph?: string): Test[] {
	return grid.graphs
		.filter((g) => graph === undefined || g.id === graph)
		.flatMap((g) => grid.tasks.filter((t) => task === undefined || t.id === task).map((t) => timesOf(g.rows[t.id], clock)))
		.filter((test) => Object.keys(test).length > 1);
}

export interface Summary {
	/** How many times longer than the fastest tool, typically: the geometric mean. 1 is always the fastest. */
	typical: number;
	/** The tests it was fastest in, and the tests it finished. */
	first: number;
	ran: number;
}

/** One tool over some tests. The yardstick in each is that test's fastest tool, whichever it is. */
export function summarize(tests: Test[], tool: string): Summary | undefined {
	const mine = tests.filter((test) => test[tool] !== undefined);
	if (!mine.length) return undefined;
	const ratios = mine.map((test) => test[tool] / Math.min(...Object.values(test)));
	return {
		typical: Math.exp(ratios.reduce((sum, r) => sum + Math.log(r), 0) / ratios.length),
		first: ratios.filter((r) => r === 1).length,
		ran: ratios.length,
	};
}

export const ratio = (n: number) => `${n < 9.95 ? n.toFixed(1) : Math.round(n).toLocaleString("en-US")}×`;
export function duration(s: number): string {
	if (s < 0.001) return "<1 ms";
	if (s < 0.9995) return `${Math.round(s * 1000)} ms`;
	return `${s < 9.95 ? s.toFixed(1) : Math.round(s).toLocaleString("en-US")} s`;
}
export function size(n: number): string {
	if (n < 1e6) return `${Math.round(n / 1000).toLocaleString("en-US")} thousand`;
	return `${(n / 1e6).toFixed(1).replace(/\.0$/, "")} million`;
}
/** How strongly a cell is tinted, in percent: full at the fastest, half at twice its time. */
export const heat = (n: number) => `--heat: ${(100 / n).toFixed(1)}%`;

const NONE: Record<string, string> = {
	unsupported: "not offered",
	timeout: "timed out",
	memory: "out of memory",
	error: "failed",
	disagreed: "different answer",
	"not run": "not run",
	// Finished, but with no time on this clock.
	ok: "no figure",
};

const escape = (text: string) =>
	text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");

const timed = (n: number, big: string, small: string) =>
	`<td class="timed${n === 1 ? " fastest" : ""}" style="${heat(n)}">${big}<small>${small}</small></td>`;
const blank = (why: string) => `<td class="none">${why}</td>`;

/** The grid for a view: typical ratios over everything, or the times of one graph or task. */
export function renderGrid(grid: Grid, view: View): string {
	const tools = grid.tools.filter((t) => view.tools.includes(t.id));
	const byTask = view.rows === "tasks";
	const all = view.pick === "all";
	const rows = byTask
		? grid.tasks.map((t) => ({ id: t.id, name: t.name, note: "" }))
		: grid.graphs.map((g) => ({ id: g.id, name: g.id, note: `${g.kind}, ${size(g.edges)} edges` }));
	const body = rows.map((row) => {
		const [task, graph] = byTask ? [row.id, view.pick] : [view.pick, row.id];
		const cells = tools.map((tool) => {
			if (all) {
				const tests = testsOf(grid, view.clock, byTask ? task : undefined, byTask ? undefined : graph);
				const s = summarize(tests, tool.id);
				if (s) return timed(s.typical, ratio(s.typical), `${s.ran} of ${tests.length}`);
				const statuses = grid.graphs
					.filter((g) => byTask || g.id === graph)
					.flatMap((g) => grid.tasks.filter((t) => !byTask || t.id === task).map((t) => g.rows[t.id][tool.id].status));
				const one = new Set(statuses.filter((status) => status !== "not run"));
				return blank(NONE[one.size === 1 ? [...one][0] : one.has("ok") ? "ok" : "not run"]);
			}
			const cell = grid.graphs.find((g) => g.id === graph)!.rows[task][tool.id];
			const time = cell[view.clock];
			if (time === undefined) return blank(NONE[cell.status] ?? escape(cell.status));
			const best = Math.min(...Object.values(timesOf(grid.graphs.find((g) => g.id === graph)!.rows[task], view.clock)));
			return timed(time / best, duration(time), time === best ? "fastest" : ratio(time / best));
		});
		const label = all
			? `<button type="button" data-open="${escape(row.id)}">${escape(row.name)}</button>`
			: escape(row.name);
		return `<tr><th scope="row">${label}${row.note ? `<small>${escape(row.note)}</small>` : ""}</th>${cells.join("")}</tr>`;
	});
	const head = tools.map((t) => `<th scope="col">${escape(t.name)}</th>`).join("");
	return `<table><thead><tr><th scope="col">${byTask ? "Task" : "Graph"}</th>${head}</tr></thead><tbody>${body.join("")}</tbody></table>`;
}
