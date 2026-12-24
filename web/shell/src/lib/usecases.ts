// The use cases (../../../../usecases/) as examples: what the build writes for
// each (scripts/usecases.ts, into dist/usecases.js), which of its queries a
// command or a link asks for, and how they and their list are shown. No DOM.
import { wrapWords } from "./text";

/** One question of a use case. */
export type UseCaseQuery = {
  /** Its number, as its file has it: `.example airlines 7` runs 07-regions. */
  number: number;
  name: string;
  question: string;
  sql: string;
  /** It gives no rows on the sample. */
  empty?: boolean;
};

export type UseCase = {
  id: string;
  title: string;
  note: string;
  story: string;
  /** Whether the menu lists it. Its link and `.example NAME` work either way. */
  menu: boolean;
  setup: string[];
  queries: UseCaseQuery[];
  /** The queries that do not run in the Shell, by name. */
  skipped: string[];
  /** Whether PROVENANCE.md, the sample's source and licence, is served beside it. */
  provenance: boolean;
};

/** `sql` with `{data}` as where the page's server has the use case's sample. */
export const withData = (sql: string, id: string, origin: string) => sql.replaceAll("{data}", `${origin}/usecases/${id}`);

/**
 * What `.example NAME WHICH` and `?query=WHICH` ask for: a query by number
 * (7, 07) or name (07-regions, regions), `all`, `list`, or with nothing, the
 * first.
 */
export function pick(u: UseCase, which: string): { queries: UseCaseQuery[] } | { list: true } | { error: string } {
  const word = which.trim().toLowerCase();
  if (!word) return { queries: u.queries.slice(0, 1) };
  if (word === "all") return { queries: u.queries };
  if (word === "list") return { list: true };
  const named = (name: string) => (/^\d+$/.test(word) ? parseInt(name) === Number(word) : name === word || name.replace(/^\d+-/, "") === word);
  const query = u.queries.find((q) => named(q.name));
  if (query) return { queries: [query] };
  const skipped = u.skipped.find(named);
  if (skipped) return { error: `${skipped} does not run in the Shell; the ursa CLI runs it (usecases/${u.id})` };
  return { error: `${u.id} has no query '${which.trim()}'; .example ${u.id} list shows them` };
}

/**
 * `sql` with the comment it starts with set again for a terminal `width`
 * wide: the question, then what is said after it, each filled to the width
 * (100 columns at most, to read well) in place of the file's own short lines.
 */
export function refill(sql: string, question: string, width: number): string {
  const lines = sql.split("\n");
  const end = lines.findIndex((l) => !l.startsWith("--"));
  if (end <= 0) return sql;
  const text = lines
    .slice(0, end)
    .map((l) => l.replace(/^--\s?/, "").trim())
    .join(" ");
  const at = text.toLowerCase().indexOf(question.toLowerCase()) + question.length;
  const fill = (s: string) => (s.trim() ? wrapWords(s.trim(), Math.min(width, 100) - 3).map((l) => `-- ${l}`) : []);
  return [...fill(text.slice(0, at)), ...fill(text.slice(at)), ...lines.slice(end)].join("\n");
}

/** `text` wrapped, with the commands in it (`.example airlines 7`) each kept on one line. */
const wrapCommands = (text: string, width: number) =>
  wrapWords(text.replace(/\.example \S+ (all|list|\d+)/g, (c) => c.replaceAll(" ", "\0")), width).map((l) => l.replaceAll("\0", " "));

/**
 * The questions of `u` but `shown`, numbered, as lines no wider than `width`:
 * the first ones that fit in `rows` lines, and what to type for each and for
 * the rest.
 */
export function questionList(u: UseCase, { shown, width, rows = Infinity }: { shown?: UseCaseQuery; width: number; rows?: number }): string[] {
  const others = u.queries.filter((q) => q !== shown);
  if (!others.length) return [];
  const pad = Math.max(...others.map((q) => String(q.number).length)) + 2;
  const items = others.map((q) =>
    wrapWords(q.question + (q.empty ? " (no rows in this sample)" : ""), width - pad - 2).map((l, i) => `${(i ? "" : String(q.number)).padStart(pad)}  ${l}`),
  );
  const count = shown ? `${others.length} more question${others.length === 1 ? "" : "s"}` : `${others.length} question${others.length === 1 ? "" : "s"}`;
  const out = wrapCommands(`${count}: .example ${u.id} ${others[0].number} runs number ${others[0].number}, and .example ${u.id} all runs every one.`, width);
  let listed = 0;
  // One question at least, and a line kept for the pointer to the rest.
  while (listed < items.length && (listed === 0 || out.length + items[listed].length + (listed + 1 < items.length ? 1 : 0) <= rows)) out.push(...items[listed++]);
  if (listed < items.length) out.push(...wrapCommands(`… and ${items.length - listed} more: .example ${u.id} list`, width - pad - 2).map((l) => " ".repeat(pad + 2) + l));
  return out;
}

/** After one query: the next one, and how to see the rest. */
export function nextQuestion(u: UseCase, ran: UseCaseQuery, width: number): string[] {
  const next = u.queries[u.queries.indexOf(ran) + 1];
  const rest = `.example ${u.id} list shows them all.`;
  return wrapCommands(next ? `Next, .example ${u.id} ${next.number}: ${next.question} ${rest}` : `That was the last question. ${rest}`, width);
}
