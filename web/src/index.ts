/**
 * The Ursa Shell's Worker (#279). It does no query work: the engine runs in the
 * browser, in WebAssembly. Every request reaches it first (`runWorkerFirst` in
 * cloudflare.config.ts):
 *
 * - /data/<file> serves a sample dataset from the R2 bucket (key
 *   `datasets/<file>`). The engine reads Parquet and CSV with HTTP range
 *   requests, so this supports HEAD, single byte ranges (206 + Content-Range)
 *   and ETag / If-Range validators, as Plain Text's Worker does for DuckDB-WASM.
 *   The bucket holds only public sample data, so any file under `datasets/` is
 *   served; nothing else in the bucket is reachable.
 * - /engine/<hash>.wasm serves the engine from R2 (key `engine/<hash>.wasm.br`).
 *   It is too big for a static asset (the limit is 25 MiB a file; the engine is
 *   about 31 MB), so it is stored brotli-compressed (about 5 MB) and sent as is,
 *   with `Content-Encoding: br`. The name is a content hash: cached for good.
 * - /usecases/<slug>/<file> serves a use case's sample, a static asset, with
 *   HEAD and byte ranges as /data/ has them: static assets themselves answer a
 *   `Range` with 200 and the whole file, which the engine refuses.
 * - / on console.ursagraph.dev is the hosted Console (dist/console/, web/demo/);
 *   /console/ is too, on every host but shell.ursagraph.dev, which sends its
 *   visitors there.
 * - shell.ursagraph.dev is the latest release's shell: every static asset asked
 *   for there is read from dist/release/, the release's own dist/
 *   (scripts/release.ts). Every other host has main's, in dist/. The engines
 *   and datasets above are one set, for both.
 * - everything else is a static asset (dist/: the page, the engine's JS glue
 *   and engine.json, which names the current .wasm).
 *
 * Every response carries the security headers in headers.ts (a Content
 * Security Policy, nosniff, no referrer, and the three that make the page
 * cross-origin isolated). A path that does not decode (a
 * malformed `%` escape) is not found.
 *
 * Each page load on either site is counted in a Workers Analytics
 * Engine dataset (analytics.ts): no analytics script runs on the page.
 *
 * `Env` (the `ASSETS`, R2 `DATA` and Analytics Engine `ANALYTICS` bindings) is generated from
 * cloudflare.config.ts by `cf workers types` into .cloudflare/types/.
 */

import { CONSOLE_HOST, pageView, SHELL_HOST } from "./analytics";
import { withSecurityHeaders } from "./headers";

const DATA_PREFIX = "/data/";
const ENGINE_PREFIX = "/engine/";
const USECASES_PREFIX = "/usecases/";
/** Where the latest release's dist/ is in the static assets: shell.ursagraph.dev's own (scripts/release.ts). */
const RELEASE_DIR = "/release";

/** A dataset file name: no directories, no dot files. */
const DATA_FILE = /^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/;
/** A content-hashed engine build. */
const ENGINE_FILE = /^[0-9a-f]{16,64}\.wasm$/;

const TYPES: Record<string, string> = {
	parquet: "application/vnd.apache.parquet",
	csv: "text/csv; charset=utf-8",
	json: "application/json",
	md: "text/markdown; charset=utf-8",
};

type ByteRange = { offset: number; length: number };

/**
 * Parses a single-range `Range: bytes=…` header against the object size.
 * Returns null when there is no usable header (serve the whole object),
 * or "unsatisfiable" for a well-formed range outside the object.
 */
function parseRange(header: string | null, size: number): ByteRange | null | "unsatisfiable" {
	if (!header) return null;
	const match = /^bytes=(\d*)-(\d*)$/.exec(header.trim());
	if (!match) return null; // Multi-range or malformed: ignore, as RFC 9110 allows.
	const [, startText = "", endText = ""] = match;
	if (startText === "" && endText === "") return null;

	if (startText === "") {
		// Suffix range: the last N bytes.
		const suffix = Number(endText);
		if (suffix === 0) return "unsatisfiable";
		const length = Math.min(suffix, size);
		return { offset: size - length, length };
	}

	const start = Number(startText);
	if (start >= size) return "unsatisfiable";
	const end = endText === "" ? size - 1 : Math.min(Number(endText), size - 1);
	if (end < start) return null;
	return { offset: start, length: end - start + 1 };
}

function methodNotAllowed(): Response {
	return new Response("Method not allowed\n", { status: 405, headers: { allow: "GET, HEAD" } });
}

/** Serves one dataset with HEAD, a single byte range and ETag / If-Range validators. */
async function serveData(request: Request, env: Env, file: string): Promise<Response> {
	if (request.method !== "GET" && request.method !== "HEAD") return methodNotAllowed();
	if (!DATA_FILE.test(file)) return new Response("Not found\n", { status: 404 });
	const key = `datasets/${file}`;

	const head = await env.DATA.head(key);
	if (!head) return new Response("Not found\n", { status: 404 });

	const headers = new Headers();
	head.writeHttpMetadata(headers);
	if (!headers.has("content-type")) headers.set("content-type", typeOf(file));
	headers.set("etag", head.httpEtag);
	headers.set("last-modified", head.uploaded.toUTCString());
	headers.set("cache-control", "public, max-age=3600");
	return serveRanged(request, headers, head.size, async (range) => (await env.DATA.get(key, range ? { range } : undefined))?.body ?? null);
}

/** The type of a data file, by its extension. */
const typeOf = (file: string) => TYPES[file.slice(file.lastIndexOf(".") + 1)] ?? "application/octet-stream";

/**
 * Answers a GET or HEAD for `size` bytes that `read` gives, whole or a range,
 * under `headers`, whose ETag If-None-Match and If-Range are held to.
 */
async function serveRanged(request: Request, headers: Headers, size: number, read: (range: ByteRange | null) => Promise<BodyInit | null>): Promise<Response> {
	const etag = headers.get("etag");
	headers.set("accept-ranges", "bytes");

	const ifNoneMatch = request.headers.get("if-none-match");
	if (ifNoneMatch && ifNoneMatch === etag) {
		return new Response(null, { status: 304, headers });
	}

	// Ignore Range when If-Range names a different version of the object.
	const ifRange = request.headers.get("if-range");
	const rangeHeader = ifRange && ifRange !== etag ? null : request.headers.get("range");
	const range = parseRange(rangeHeader, size);

	if (range === "unsatisfiable") {
		headers.set("content-range", `bytes */${size}`);
		return new Response(null, { status: 416, headers });
	}

	const length = range ? range.length : size;
	headers.set("content-length", String(length));
	if (range) {
		headers.set("content-range", `bytes ${range.offset}-${range.offset + range.length - 1}/${size}`);
	}
	const status = range ? 206 : 200;

	if (request.method === "HEAD") return new Response(null, { status, headers });

	const body = await read(range);
	if (body === null) return new Response("Not found\n", { status: 404 });
	return new Response(body, { status, headers });
}

/**
 * Serves a use case's sample file from the static assets. It is read whole
 * (5 MB at most, which the build checks) and the range cut from it.
 */
async function serveSample(request: Request, assets: Assets, path: string): Promise<Response> {
	if (request.method !== "GET" && request.method !== "HEAD") return methodNotAllowed();
	const asset = await assets(new Request(request.url));
	if (asset.status !== 200) return asset;
	const bytes = await asset.arrayBuffer();
	// Never kept by the browser, and with no validator. A sample's address
	// stays the same from one deploy to the next, so a kept copy had to be
	// checked again on every read; on the live site the second page to read a
	// sample then got a range of the wrong length and the engine stopped
	// ("range start must not be greater than end"). The files are small.
	const headers = new Headers({ "content-type": typeOf(path), "cache-control": "no-store" });
	return serveRanged(request, headers, bytes.byteLength, async (range) => (range ? bytes.slice(range.offset, range.offset + range.length) : bytes));
}

/** Serves a content-hashed engine build, stored brotli-compressed, as is. */
async function serveEngine(request: Request, env: Env, file: string): Promise<Response> {
	if (request.method !== "GET" && request.method !== "HEAD") return methodNotAllowed();
	if (!ENGINE_FILE.test(file)) return new Response("Not found\n", { status: 404 });

	const object = await env.DATA.get(`engine/${file}.br`);
	if (!object) return new Response("Not found\n", { status: 404 });
	const headers = new Headers({
		"content-type": "application/wasm",
		"content-encoding": "br",
		"content-length": String(object.size),
		etag: object.httpEtag,
		"cache-control": "public, max-age=31536000, immutable",
	});
	if (request.method === "HEAD") return new Response(null, { headers, encodeBody: "manual" });
	// `manual`: the body is already brotli; the runtime must not encode it again.
	return new Response(object.body, { headers, encodeBody: "manual" });
}

/** `pathname` decoded, or null if it has a malformed escape (`%E0%A4%A`). */
function decodePath(pathname: string): string | null {
	try {
		return decodeURIComponent(pathname);
	} catch {
		return null;
	}
}

/** Answers a request from the static assets of the site it is for. */
type Assets = (request: Request) => Promise<Response>;

/**
 * The latest release's assets, for shell.ursagraph.dev: the same paths under
 * RELEASE_DIR. The page never sees that directory, so a redirect (`/index.html`
 * to `/`) is sent back without it.
 */
function releaseAssets(env: Env): Assets {
	return async (request) => {
		const url = new URL(request.url);
		url.pathname = RELEASE_DIR + url.pathname;
		const response = await env.ASSETS.fetch(new Request(url, request));
		const location = response.headers.get("location");
		if (!location) return response;
		const to = new URL(location, url);
		if (to.origin !== url.origin || !to.pathname.startsWith(`${RELEASE_DIR}/`)) return response;
		const headers = new Headers(response.headers);
		headers.set("location", to.pathname.slice(RELEASE_DIR.length) + to.search);
		return new Response(null, { status: response.status, headers });
	};
}

async function route(request: Request, env: Env): Promise<Response> {
	const url = new URL(request.url);
	const assets: Assets = url.hostname === SHELL_HOST ? releaseAssets(env) : (r) => env.ASSETS.fetch(r);
	if (url.hostname === CONSOLE_HOST && url.pathname === "/") {
		return env.ASSETS.fetch(new Request(new URL("/console/", url), request));
	}
	if (url.hostname === SHELL_HOST && /^\/console\/?$/.test(url.pathname)) {
		return new Response(null, { status: 302, headers: { location: `https://${CONSOLE_HOST}/${url.search}` } });
	}
	const path = decodePath(url.pathname);
	if (path === null) return new Response("Not found\n", { status: 404 });
	if (path.startsWith(DATA_PREFIX)) return serveData(request, env, path.slice(DATA_PREFIX.length));
	if (path.startsWith(ENGINE_PREFIX) && path.endsWith(".wasm")) {
		return serveEngine(request, env, path.slice(ENGINE_PREFIX.length));
	}
	if (path.startsWith(USECASES_PREFIX)) return serveSample(request, assets, path);
	return assets(request);
}

export default {
	async fetch(request, env): Promise<Response> {
		// A page load is counted (analytics.ts); the page itself runs no
		// analytics script. Writing never delays or fails the response.
		const view = pageView(request, request.cf?.country as string | undefined);
		if (view) {
			try {
				env.ANALYTICS.writeDataPoint(view);
			} catch {}
		}
		return withSecurityHeaders(await route(request, env));
	},
} satisfies ExportedHandler<Env>;
