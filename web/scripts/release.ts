// Put the latest release's page in dist/release/, which the Worker serves on
// shell.ursagraph.dev (src/index.ts), beside main's in dist/:
//
//   bun scripts/release.ts <the release's dist/> <its version, 0.17.0>
//
// Run it after `bun run build`, which empties dist/, and before packaging the
// Worker. The release's dist/ is built from its tag, by its own scripts
// (.github/workflows/shell-deploy.yml). A deploy without it would leave
// shell.ursagraph.dev with no page, so `--check` fails when it is not there.
import { cpSync, existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { WEB } from "./common";

const out = join(WEB, "dist", "release");
/** What a release's page cannot run without. */
const NEEDED = ["index.html", "404.html", "engine/engine.json", "engine/ursa_wasm.js"];

/** Stops with the reason if `dir` is not a built page with its engine. */
function check(dir: string): void {
  const missing = NEEDED.filter((file) => !existsSync(join(dir, file)));
  if (missing.length > 0) {
    console.error(`${dir} is not a release's dist/: no ${missing.join(", ")} (web/README.md, Build and deploy)`);
    process.exit(1);
  }
}

const [from, version] = process.argv.slice(2);
if (from === "--check") {
  check(out);
  console.log(`dist/release/ is Ursa ${readFileSync(join(out, "version.txt"), "utf8").trim()}`);
} else {
  if (!from || !/^\d+\.\d+\.\d+$/.test(version ?? "")) {
    console.error("usage: bun scripts/release.ts <the release's dist/> <version> | --check");
    process.exit(1);
  }
  check(from);
  rmSync(out, { recursive: true, force: true });
  cpSync(from, out, { recursive: true });
  // The hosted Console is main's, on its own host: the release's copy is
  // never served.
  rmSync(join(out, "console"), { recursive: true, force: true });
  writeFileSync(join(out, "version.txt"), `${version}\n`);
  console.log(`dist/release/ is Ursa ${version}`);
}
