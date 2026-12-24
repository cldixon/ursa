// The use cases (../usecases/), as examples of the Ursa Shell: each directory
// with a usecase.toml, but not one that starts with `_`. Writes into dist/
//
//   usecases.js              what examples.js adds to its list: each use
//                            case's name, story, setup and queries, in order
//   usecases/<slug>/<file>   the files of sample/ that its SQL reads, and its
//                            PROVENANCE.md (the source and the licence)
//
// Nothing here names a use case: a new directory is a new example. `{data}`
// stays in the SQL; the page puts its own origin there
// (shell/src/lib/usecases.ts), so one build serves every address. What cannot
// work in a browser fails the build: a sample file over 5 MB, a use case with
// no query to run, a file that sample/ does not have, a query that writes
// beside the data. The `[shell]` table of usecase.toml says what to leave out
// (usecases/_template/usecase.toml).
//
// scripts/build.ts runs this. Alone, on a built dist/:
//
//   bun scripts/usecases.ts [use cases directory] [dist directory]
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import type { UseCase, UseCaseQuery } from "../shell/src/lib/usecases";
import { REPO, WEB } from "./common";
import { splitCommands } from "./share-link";

/** The most a sample file may weigh: the contract's limit (usecases/README.md). */
export const MAX_SAMPLE_BYTES = 5_000_000;

/** What a use case's directory gives the page, and the sample files to serve. */
export type Built = { usecase: UseCase; files: string[] };

/** `sql` without its `--` comment lines. */
const code = (sql: string) =>
  sql
    .split("\n")
    .filter((l) => !/^\s*--/.test(l))
    .join("\n");

/** The files `sql` reads, or writes, in `{data}`. */
export const dataFiles = (sql: string): string[] => [...new Set([...code(sql).matchAll(/\{data\}\/([^'"\s]+)/g)].map((m) => m[1]))];

/**
 * The question a query answers: its first comment, up to the question mark,
 * over as many lines as it takes, without the `Question:` before it. A comment
 * that asks nothing gives its first sentence.
 */
export function question(sql: string): string {
  const comment: string[] = [];
  for (const line of sql.trimStart().split("\n")) {
    if (!line.startsWith("--")) break;
    comment.push(line.replace(/^--\s?/, "").trim());
  }
  const text = comment.join(" ").replace(/^Question:\s*/i, "");
  const asked = text.match(/^.*?\?(?=\s|$)/)?.[0] ?? text.match(/^.*?\.(?=\s|$)/)?.[0] ?? text;
  // A capital to start, but not on a name with a case of its own (serde_json).
  return /^[a-z]+[ ,]/.test(asked) ? asked[0].toUpperCase() + asked.slice(1) : asked;
}

/** The menu's second line: the story, as far as the last clause that fits on it. */
export function shortNote(story: string, width = 60): string {
  const text = story.replace(/\.$/, "");
  if (text.length <= width) return text;
  const head = text.slice(0, width + 1);
  const clause = head.match(/^(.*)[,:;?](?=\s)/)?.[1];
  return clause ?? `${head.replace(/\s+\S*$/, "")}…`;
}

/** A use case's directory as an example. Throws, naming the file, if it cannot be one. */
export function readUseCase(dir: string): Built {
  const slug = basename(dir);
  const fail = (what: string): never => {
    throw new Error(`usecases/${slug}: ${what}`);
  };
  const toml = Bun.TOML.parse(readFileSync(join(dir, "usecase.toml"), "utf8")) as Record<string, any>;
  const { name, story, shell = {} } = toml;
  if (toml.slug !== slug || !/^[a-z0-9][a-z0-9-]*$/.test(slug)) fail(`usecase.toml's slug is '${toml.slug}', not the directory's name in lower case`);
  if (typeof name !== "string" || typeof story !== "string") fail("usecase.toml has no name or no story");
  const { menu = true, skip = [], ...unknown } = shell;
  if (Object.keys(unknown).length) fail(`[shell] has no field '${Object.keys(unknown)[0]}' (menu and skip)`);
  if (typeof menu !== "boolean" || !Array.isArray(skip)) fail("[shell]: menu is true or false, and skip a list of query names");

  const sql = (file: string) => readFileSync(join(dir, file), "utf8").trim();
  const setup = sql("setup.sql");
  const files = readdirSync(join(dir, "queries"))
    .filter((f) => f.endsWith(".sql"))
    .sort();
  const read = new Set(dataFiles(setup));
  const queries: UseCaseQuery[] = [];
  const skipped: string[] = [];
  for (const file of files) {
    const query = file.slice(0, -".sql".length);
    const number = Number(query.match(/^(\d+)-[a-z0-9-]+$/)?.[1] ?? fail(`queries/${file} is not named NN-name.sql`));
    if ([...queries.map((q) => q.name), ...skipped].some((q) => parseInt(q) === number)) fail(`two queries are numbered ${number}`);
    if (skip.includes(query)) {
      skipped.push(query);
      continue;
    }
    const text = sql(`queries/${file}`);
    if (/\bTO\s+'\{data\}/i.test(code(text))) fail(`queries/${file} writes into {data}, which a browser only reads: list "${query}" in [shell] skip`);
    for (const f of dataFiles(text)) read.add(f);
    // The rows it gives on the sample, as far as expected/ says: none, if it
    // holds only the header.
    const expected = join(dir, "expected", `${query}.csv`);
    const empty = existsSync(expected) && readFileSync(expected, "utf8").trim().split("\n").length === 1;
    // The shell runs a statement once a line ends with `;`.
    queries.push({ number, name: query, question: question(text), sql: text.endsWith(";") ? text : `${text}\n;`, ...(empty ? { empty } : {}) });
  }
  const missing = skip.find((s: string) => !skipped.includes(s));
  if (missing !== undefined) fail(`[shell] skip names '${missing}', which is not a query`);
  if (!queries.length) fail("no query to run");
  for (const f of read) {
    // Served by name: plain names only, and no globs (a web server lists nothing).
    if (!/^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(f)) fail(`{data}/${f} is not a plain file name, which is all a browser can read`);
    const path = join(dir, "sample", f);
    if (!existsSync(path)) fail(`its SQL reads {data}/${f}, which sample/ does not have`);
    const { size } = statSync(path);
    if (size > MAX_SAMPLE_BYTES) fail(`sample/${f} is ${(size / 1e6).toFixed(1)} MB; the Shell serves files up to ${MAX_SAMPLE_BYTES / 1e6} MB`);
  }
  const provenance = existsSync(join(dir, "sample", "PROVENANCE.md"));
  return {
    usecase: { id: slug, title: name, note: shortNote(story), story, menu, setup: splitCommands(setup), queries, skipped, provenance },
    files: [...read, ...(provenance ? ["PROVENANCE.md"] : [])].sort(),
  };
}

/** Every use case under `root`, by name. */
export function readUseCases(root = join(REPO, "usecases")): (Built & { dir: string })[] {
  return readdirSync(root)
    .filter((d) => !d.startsWith("_") && existsSync(join(root, d, "usecase.toml")))
    .sort()
    .map((d) => ({ dir: join(root, d), ...readUseCase(join(root, d)) }));
}

/** Write dist/usecases.js and dist/usecases/. */
export function buildUseCases(root?: string, dist = join(WEB, "dist")): void {
  const built = readUseCases(root);
  rmSync(join(dist, "usecases"), { recursive: true, force: true });
  let bytes = 0;
  for (const { dir, usecase, files } of built)
    for (const f of files) {
      const to = join(dist, "usecases", usecase.id, f);
      mkdirSync(dirname(to), { recursive: true });
      cpSync(join(dir, "sample", f), to);
      bytes += statSync(to).size;
    }
  writeFileSync(
    join(dist, "usecases.js"),
    `// Generated from usecases/ by web/scripts/usecases.ts.\nexport const USECASES = ${JSON.stringify(built.map((b) => b.usecase), null, 1)};\n`,
  );
  console.log(`${built.length} use cases in the examples: ${built.map((b) => `${b.usecase.id} (${b.usecase.queries.length})`).join(", ")}; ${(bytes / 1e6).toFixed(1)} MB of samples`);
}

if (import.meta.main) {
  const [root, dist] = Bun.argv.slice(2);
  buildUseCases(root && resolve(root), dist && resolve(dist));
}
