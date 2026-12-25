/**
 * Visitor analytics for the Ursa Shell and the hosted Console, counted by the Worker, not the page.
 *
 * The page runs no analytics script: its Content Security Policy (headers.ts)
 * loads code from this origin only, and the terminal holds whatever a visitor
 * queries or uploads, which no third-party script should be able to read. So
 * the Worker, which sees every request anyway, writes one data point to a
 * Workers Analytics Engine dataset (`ANALYTICS`, dataset `ursa_shell_views`)
 * for each page load, and nothing else.
 *
 * A page load is a GET of the page itself (`/` or `/index.html`) that a
 * browser navigates to (`Sec-Fetch-Dest: document`), on the production hosts
 * (shell.ursagraph.dev, console.ursagraph.dev) only: previews, workers.dev and local runs are not counted. Its fields are
 * coarse, and none of them can carry what a visitor typed:
 *
 * - index1 and blob1, the entry: `shell`, `tour`, or `dataset:<name>` for a
 *   sample dataset link (`?dataset=karate`). A dataset name that is not a
 *   plain short word is counted as `dataset:other`. A shared link's commands
 *   are in the URL's fragment (`#…`), which browsers never send, so they never
 *   reach the Worker.
 *   On the Console, `console:` and the dataset opened (`console:karate`, the
 *   first, for an address that names none), or `console:other` for one it
 *   does not know.
 * - blob2, the country, from Cloudflare (`request.cf.country`), or `XX`.
 * - blob3, the referring site's host name (`ursagraph.dev`, `github.com`), or
 *   `direct`. Only the host: never its path or query.
 * - blob4, `phone` or `desktop`, from the User-Agent's "Mobi" token. The
 *   User-Agent itself is not stored.
 * - double1, 1, to sum.
 *
 * No IP address, cookie, user agent string or identifier is written: a data
 * point says that a page was opened, not by whom. Query the dataset with the
 * Analytics Engine SQL API, e.g. page loads per day by entry:
 *
 *   SELECT toDate(timestamp) AS day, blob1 AS entry, SUM(_sample_interval * double1) AS views
 *   FROM ursa_shell_views
 *   WHERE timestamp > NOW() - INTERVAL '30' DAY
 *   GROUP BY day, entry ORDER BY day
 */

/** The hosts whose page loads are counted. */
export const SHELL_HOST = "shell.ursagraph.dev";
export const CONSOLE_HOST = "console.ursagraph.dev";

/** The hosted Console's datasets (demo/datasets.ts), the first the one it opens without a name. */
const CONSOLE_DATASETS = ["karate", "lesmis", "florentine", "airlines", "ownership", "crates"];

/** The dataset names the shell links to: a plain short word. */
const DATASET_NAME = /^[a-z0-9_-]{1,32}$/;

/** What Analytics Engine's `writeDataPoint` takes, as far as this writes. */
export type PageView = { indexes: [string]; blobs: [string, string, string, string]; doubles: [number] };

/** The data point for `request`, or null when it is not a page load to count. */
export function pageView(request: Request, country: string | undefined): PageView | null {
	if (request.method !== "GET") return null;
	const url = new URL(request.url);
	const pages = { [SHELL_HOST]: ["/", "/index.html"], [CONSOLE_HOST]: ["/", "/console/"] }[url.hostname];
	if (!pages?.includes(url.pathname)) return null;
	// A browser's navigation, not a prefetch by a script, a curl or a crawler
	// that does not say what it fetches.
	if (request.headers.get("sec-fetch-dest") !== "document") return null;

	const device = /Mobi/.test(request.headers.get("user-agent") ?? "") ? "phone" : "desktop";
	const entry = url.hostname === CONSOLE_HOST ? consoleEntry(url.searchParams) : shellEntry(url.searchParams);
	return {
		indexes: [entry],
		blobs: [entry, country && /^[A-Z]{2}$/.test(country) ? country : "XX", referrerHost(request), device],
		doubles: [1],
	};
}

function shellEntry(params: URLSearchParams): string {
	const dataset = params.get("dataset");
	return dataset === null ? "shell" : dataset === "tour" ? "tour" : `dataset:${DATASET_NAME.test(dataset) ? dataset : "other"}`;
}

function consoleEntry(params: URLSearchParams): string {
	const dataset = params.get("dataset") ?? CONSOLE_DATASETS[0]!;
	return `console:${CONSOLE_DATASETS.includes(dataset) ? dataset : "other"}`;
}

/** The referring site's host name, or "direct". */
function referrerHost(request: Request): string {
	const referrer = request.headers.get("referer");
	if (!referrer) return "direct";
	try {
		const { protocol, hostname } = new URL(referrer);
		return protocol === "https:" || protocol === "http:" ? hostname.slice(0, 253) : "direct";
	} catch {
		return "direct";
	}
}
