// Serves the package so preview.html can load its CSS, fonts and modules:
// `bun run preview`, then open the URL it prints.
import { join, normalize } from "node:path";

const root = join(import.meta.dir, "..");
const server = Bun.serve({
  port: Number(process.env.PORT ?? 4310),
  fetch(req) {
    const path = decodeURIComponent(new URL(req.url).pathname);
    const full = join(root, normalize(path === "/" ? "/preview.html" : path));
    if (!full.startsWith(root + "/")) return new Response("Not found", { status: 404 });
    const file = Bun.file(full);
    return file.exists().then((ok) => (ok ? new Response(file) : new Response("Not found", { status: 404 })));
  },
});
console.log(`Ursa design system preview: http://localhost:${server.port}/`);
