// Serve the shell locally without Cloudflare, as the Worker would: dist/ for
// the page, .data/ at /data/ and the use cases' samples at /usecases/ (with
// HEAD and byte ranges, which the engine reads Parquet with) and the engine
// from .engine/ at /engine/<hash>.wasm, with the Worker's security headers (src/headers.ts) on every response. And
// the hosted Console, from dist/console/ at /console/.
// Build first: `bun run engine`, `bun run upload:data -- --dry` (stages
// .data/) and `bun run build`.
//
//   bun run preview [port]
import { file } from "bun";
import { extname, join, normalize, sep } from "node:path";
import { withSecurityHeaders } from "../src/headers";
import { DATA_DIR, ENGINE_DIR, WEB } from "./common";
import { CONSOLE_DIST } from "./console";

const dist = join(WEB, "dist");
const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json",
  ".wasm": "application/wasm",
  ".csv": "text/csv",
  ".parquet": "application/vnd.apache.parquet",
  ".svg": "image/svg+xml",
  ".mjs": "text/javascript",
  ".woff2": "font/woff2",
};

/** `path` under `root`, or null if it escapes it or does not exist. */
async function within(root: string, path: string) {
  const full = normalize(join(root, path));
  if (!full.startsWith(normalize(root) + sep)) return null;
  const f = file(full);
  return (await f.exists()) ? { f, full } : null;
}

async function serveRange(req: Request, f: ReturnType<typeof file>, type: string): Promise<Response> {
  const size = f.size;
  const headers: Record<string, string> = { "content-type": type, "accept-ranges": "bytes", etag: `"${size}-${f.lastModified}"` };
  const m = req.headers.get("range")?.match(/^bytes=(\d*)-(\d*)$/);
  if (m) {
    let start = m[1] === "" ? size - Number(m[2]) : Number(m[1]);
    const end = m[1] === "" || m[2] === "" ? size - 1 : Math.min(Number(m[2]), size - 1);
    if (start < 0) start = 0;
    if (start > end) return new Response(null, { status: 416, headers: { "content-range": `bytes */${size}` } });
    headers["content-range"] = `bytes ${start}-${end}/${size}`;
    headers["content-length"] = String(end - start + 1);
    return new Response(req.method === "HEAD" ? null : f.slice(start, end + 1), { status: 206, headers });
  }
  headers["content-length"] = String(size);
  return new Response(req.method === "HEAD" ? null : f, { headers });
}

const port = Number(Bun.argv[2] ?? 8788);
const server = Bun.serve({
  port,
  async fetch(req) {
    return withSecurityHeaders(await route(req));
  },
});
console.log(`the shell at http://localhost:${server.port}/`);

async function route(req: Request): Promise<Response> {
  let path: string;
  try {
    path = decodeURIComponent(new URL(req.url).pathname);
  } catch {
    return new Response("not found", { status: 404 });
  }
  if (path.startsWith("/data/")) {
    // A file name, as the Worker takes one: no directories, no dot files.
    if (!/^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(path.slice("/data/".length))) return new Response("not found", { status: 404 });
    const hit = await within(DATA_DIR, path.slice("/data/".length));
    return hit ? serveRange(req, hit.f, TYPES[extname(hit.full)] ?? "application/octet-stream") : new Response("not found", { status: 404 });
  }
  // A use case's sample, with ranges as the Worker sends it.
  if (path.startsWith("/usecases/")) {
    const hit = await within(dist, path);
    if (!hit) return new Response("not found", { status: 404 });
    // Not kept by the browser and with no validator, as the Worker sends it.
    const response = await serveRange(req, hit.f, TYPES[extname(hit.full)] ?? "application/octet-stream");
    response.headers.delete("etag");
    response.headers.set("cache-control", "no-store");
    return response;
  }
  const wasm = path.match(/^\/engine\/([0-9a-f]+)\.wasm$/);
  if (wasm) {
    const hit = await within(ENGINE_DIR, `${wasm[1]}.wasm.br`);
    if (!hit) return new Response("not found", { status: 404 });
    return new Response(hit.f, { headers: { "content-type": "application/wasm", "content-encoding": "br" } });
  }
  // The hosted Console (dist/console/), over the wasm engine; without it (a
  // build with --no-engine), the plain one from dist-console/.
  if (path === "/console") return Response.redirect(`${new URL(req.url).origin}/console/`, 308);
  if (path.startsWith("/console/")) {
    const name = path.endsWith("/") ? `${path}index.html` : path;
    const hit = (await within(dist, name)) ?? (await within(CONSOLE_DIST, name));
    if (hit) return new Response(hit.f, { headers: { "content-type": TYPES[extname(hit.full)] ?? "application/octet-stream" } });
  }
  const hit = await within(dist, path === "/" ? "index.html" : path);
  if (!hit) return new Response("not found", { status: 404 });
  return new Response(hit.f, { headers: { "content-type": TYPES[extname(hit.full)] ?? "application/octet-stream" } });
}
