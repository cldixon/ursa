// The Console's example data (demo/datasets.ts), for a build: each dataset's
// files with their source and licence, and console/examples.js, the module the
// core page reads what to offer from.
import { cpSync, mkdirSync } from "node:fs";
import { basename, join } from "node:path";
import { REPO, WEB } from "./common";
import { DATASETS } from "../demo/datasets";

const CLASSICS = join(REPO, "datasets");
const USECASES = join(REPO, "usecases");
/** Each dataset's files (demo/datasets.ts), from the repository; its source and licence go with it. */
export const FILES: Record<string, string[]> = {
  karate: ["karate_nodes.csv", "karate_edges.csv", "LICENSES.md"].map((f) => join(CLASSICS, f)),
  lesmis: ["lesmis_edges.csv", "LICENSES.md"].map((f) => join(CLASSICS, f)),
  florentine: ["florentine_edges.csv", "LICENSES.md"].map((f) => join(CLASSICS, f)),
  airlines: ["airports", "routes", "routes_monthly", "airports_monthly", "places"].map((f) => join(USECASES, "airlines", "console-demo", "year", `${f}.parquet`)).concat(join(USECASES, "airlines", "console-demo", "year", "PROVENANCE.md")),
  ownership: ["nodes.parquet", "edges.parquet", "PROVENANCE.md"].map((f) => join(USECASES, "ownership", "sample", "gleif", f)),
  crates: ["nodes.parquet", "edges.parquet", "PROVENANCE.md"].map((f) => join(USECASES, "crates", "sample", f)),
};

/** Each dataset's files, in `dist`/usecases/console-<dataset>/. */
export function copyExamples(dist: string): void {
  for (const [id, files] of Object.entries(FILES)) {
    const data = join(dist, "usecases", `console-${id}`);
    mkdirSync(data, { recursive: true });
    for (const file of files) cpSync(file, join(data, basename(file)));
  }
}

/** console/examples.js: DATASETS, with what the core page needs of each. Its setup names its files as the session's own. */
export function examplesModule(): string {
  const datasets = DATASETS.map(({ id, title, note, setup, questions, tables }) => ({
    id,
    title,
    note,
    files: FILES[id].map((file) => basename(file)).filter((name) => !name.endsWith(".md")),
    setup: setup.replaceAll("{data}/", ""),
    questions,
    ...(tables ? { tables } : {}),
  }));
  return `// Made by scripts/examples.ts from demo/datasets.ts.\nexport const DATASETS = ${JSON.stringify(datasets, null, 1)};\n`;
}
