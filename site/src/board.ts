// The benchmark page's arithmetic and its table of times, from
// benchmarks/board/board.json. The page runs it at build time, and the browser
// again when a control changes. No Astro imports.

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

export interface Versus {
	/** How many times longer the tool took than Ursa, typically: the geometric mean. */
	ratio: number;
	/** The tests both finished, and those Ursa was faster in. */
	ran: number;
	wins: number;
}

/** Ursa against one tool, over the tests that both finished. */
export function versus(tests: Cells[], tool: string, clock: Clock): Versus | undefined {
	const ratios = tests.flatMap((cells) => {
		const [ursa, other] = [cells.ursa?.[clock], cells[tool]?.[clock]];
		return ursa === undefined || other === undefined ? [] : [other / ursa];
	});
	if (!ratios.length) return undefined;
	return {
		ratio: Math.exp(ratios.reduce((sum, r) => sum + Math.log(r), 0) / ratios.length),
		ran: ratios.length,
		wins: ratios.filter((r) => r > 1).length,
	};
}

/** Ursa's side of a ratio, in words: "7× faster", "2.3× slower". */
export function inWords(ratio: number): string {
	const n = ratio >= 1 ? ratio : 1 / ratio;
	if (n < 1.1) return "about the same";
	return `${n < 2.95 ? n.toFixed(1).replace(/\.0$/, "") : Math.round(n)}× ${ratio >= 1 ? "faster" : "slower"}`;
}

export function duration(s: number): string {
	if (s < 0.001) return "<1 ms";
	if (s < 0.0995) return `${Math.round(s * 1000)} ms`;
	return `${s < 9.95 ? s.toFixed(1) : Math.round(s)} s`;
}
export const millions = (n: number) =>
	n < 1e6 ? `${Math.round(n / 1000)} thousand` : `${(n / 1e6).toFixed(1).replace(/\.0$/, "")} million`;

const NONE: Record<string, string> = {
	unsupported: "not offered",
	timeout: "timed out",
	memory: "out of memory",
	error: "failed",
	disagreed: "different answer",
	"not run": "not run",
	ok: "–", // finished, but has no time from a file
};

/** The times of one graph: a row per task, Ursa first, the fastest in bold. */
export function timesTable(tasks: Named[], tools: Named[], graph: Graph, clock: Clock): string {
	const head = tools.map((t) => `<th scope="col"${t.id === "ursa" ? ' class="us"' : ""}>${t.name}</th>`).join("");
	const body = tasks
		.filter((task) => Object.values(graph.rows[task.id]).some((cell) => cell.status === "ok"))
		.map((task) => {
			const cells = graph.rows[task.id];
			const best = Math.min(...tools.map((t) => cells[t.id][clock] ?? Number.POSITIVE_INFINITY));
			const tds = tools.map((t) => {
				const time = cells[t.id][clock];
				const us = t.id === "ursa" ? "us" : "";
				if (time === undefined) return `<td class="none">${NONE[cells[t.id].status]}</td>`;
				return `<td class="${us}">${time === best ? `<strong>${duration(time)}</strong>` : duration(time)}</td>`;
			});
			return `<tr><th scope="row">${task.name}</th>${tds.join("")}</tr>`;
		});
	return `<table><thead><tr><th scope="col">Task</th>${head}</tr></thead><tbody>${body.join("")}</tbody></table>`;
}
