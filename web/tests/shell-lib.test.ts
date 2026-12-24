// The shell page's plain modules (shell/src/lib/): cell widths, the line
// editor's keys and drawing, the text it writes, and share links. No DOM;
// the e2e test drives them in the page.
// And the use cases as examples: what the build makes of a directory
// (scripts/usecases.ts), and what the page makes of that (lib/usecases.ts).
//
//   bun test tests/shell-lib.test.ts
import { afterAll, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { linkCommands, shareLink } from "../scripts/share-link";
import { buildUseCases, dataFiles, question, readUseCase, readUseCases, shortNote } from "../scripts/usecases";
import { after, before, cellWidth } from "../shell/src/lib/cells";
import { drawInput, editKey, type Edit } from "../shell/src/lib/line-editor";
import { decodeCommands, encodeCommands } from "../shell/src/lib/share-link";
import { fitLines, visible, wrapWords } from "../shell/src/lib/text";
import { dragScroller } from "../shell/src/lib/touch-scroll";
import { nextQuestion, pick, questionList, refill, withData } from "../shell/src/lib/usecases";

test("CJK and emoji take two cells, an emoji sequence or a flag one cluster, a mark none", () => {
  expect(cellWidth("abc")).toBe(3);
  expect(cellWidth("数据")).toBe(4);
  expect(cellWidth("👍")).toBe(2);
  expect(cellWidth("👍🏽")).toBe(2);
  expect(cellWidth("👩‍💻")).toBe(2);
  expect(cellWidth("🇫🇷")).toBe(2);
  expect(cellWidth("é")).toBe(1);
});

test("the cursor moves and deletes by the character as seen", () => {
  const s = "a👩‍💻é🇫🇷";
  expect(after(s, 1)).toBe(1 + "👩‍💻".length);
  expect(before(s, s.length)).toBe(s.length - "🇫🇷".length);
  const e: Edit = { text: s, cursor: s.length };
  const r = editKey(e, "\x7f");
  expect(r && "edit" in r && r.edit.text).toBe("a👩‍💻é");
});

test("the keys", () => {
  const e: Edit = { text: "select 1\nfrom t", cursor: 15 };
  const edit = (data: string, from = e) => {
    const r = editKey(from, data);
    return r && "edit" in r ? r.edit : r;
  };
  expect(edit("\x01")).toEqual({ text: e.text, cursor: 9 });
  expect(edit("\x1b[A")).toEqual({ text: e.text, cursor: 6 });
  expect(edit("\x1b[B")).toEqual({ action: "history-down" });
  expect(edit("\x1b[A", { text: "x", cursor: 1 })).toEqual({ action: "history-up" });
  expect(edit("\x15")).toEqual({ text: "select 1\n", cursor: 9 });
  expect(edit("\x17")).toEqual({ text: "select 1\nfrom ", cursor: 14 });
  expect(edit("\x0b", { text: "abc", cursor: 1 })).toEqual({ text: "a", cursor: 1 });
  expect(edit("\r")).toEqual({ action: "submit" });
  expect(edit("\x03")).toEqual({ action: "cancel" });
  expect(edit("\x0c")).toEqual({ action: "clear" });
  expect(edit("a\r\nb", { text: "", cursor: 0 })).toEqual({ text: "a\nb", cursor: 3 });
  expect(edit("\x7f", { text: "", cursor: 0 })).toBeNull();
});

test("the input is drawn after the prompt, the cursor where it is", () => {
  const drawn = drawInput({ text: "ab\ncd", cursor: 1, prompt: "> ", promptColor: ["", ""], colors: [], cols: 80, cursorRow: 0 });
  expect(drawn.out).toBe("\r\x1b[J> ab\r\n  cd\x1b[1A\r\x1b[3C");
  expect(drawn.cursorRow).toBe(0);
  // A line that fills its row exactly is wrapped, so the cursor can go below.
  expect(drawInput({ text: "abc", cursor: 3, prompt: "> ", promptColor: ["", ""], colors: [], cols: 5, cursorRow: 0 }).cursorRow).toBe(1);
});

test("text for the terminal", () => {
  expect(visible("a\x1b[2Jb\r")).toBe("a\\u{1b}[2Jb\\r");
  expect(wrapWords("one two three", 7)).toEqual(["one two", "three"]);
  expect(fitLines("SELECT 'a b c d' FROM t", 12)).toEqual(["SELECT", "  'a b c d'", "  FROM t"]);
  expect(fitLines(".graph karate SIZE BY pagerank", 10)).toEqual([".graph karate SIZE BY pagerank"]);
});

test("share links: the page's codec reads the docs' links, and they read its", () => {
  const commands = ["SELECT 'données ✓';", ".graph karate"];
  const hash = encodeCommands(commands);
  expect(decodeCommands(hash)).toEqual(commands);
  expect(shareLink(commands, "https://x")).toBe(`https://x/${hash}`);
  expect(linkCommands(`https://x/${hash}`)).toEqual(commands);
  expect(decodeCommands("#run=!!")).toEqual([]);
  expect(decodeCommands("#run=bm90IGpzb24")).toEqual([]);
});

// ---------------------------------------------------------------- use cases

const temp = mkdtempSync(join(tmpdir(), "ursa-usecases-"));
afterAll(() => rmSync(temp, { recursive: true, force: true }));

/** A use case's directory, `files` over a small one that works. */
let made = 0;
function useCase(files: Record<string, string | Uint8Array> = {}, slug = "towns"): string {
  const dir = join(temp, String(++made), slug);
  const all = {
    "usecase.toml": `slug = "${slug}"\nname = "Towns"\nstory = "Which towns are linked, and how."\n`,
    "setup.sql": "-- {data} is the data's directory.\nCREATE VIEW towns AS FROM '{data}/nodes.parquet';\nCREATE VIEW roads AS\n  FROM '{data}/edges.csv';\n",
    "queries/01-count.sql": "-- Question: how many towns are there?\nSELECT count(*) FROM towns;\n",
    "queries/02-far.sql": "-- Question: which town is\n-- furthest? By road.\nSELECT 1",
    "queries/10-map.sql": "-- Question: where are they?\nSELECT 2;\n",
    "expected/02-far.csv": "id\n",
    "sample/nodes.parquet": "nodes",
    "sample/edges.csv": "src,dst\n",
    "sample/truth.json": "{}",
    "sample/PROVENANCE.md": "Made up.",
    ...files,
  };
  for (const [name, text] of Object.entries(all)) {
    mkdirSync(dirname(join(dir, name)), { recursive: true });
    writeFileSync(join(dir, name), text);
  }
  return dir;
}
const withShell = (table: string) => ({ "usecase.toml": `slug = "towns"\nname = "Towns"\nstory = "Which towns."\n[shell]\n${table}\n` });

test("a use case's directory as an example", () => {
  const { usecase: u, files } = readUseCase(useCase());
  expect([u.id, u.title, u.story, u.menu]).toEqual(["towns", "Towns", "Which towns are linked, and how.", true]);
  // Statements, each with the comments before it; only the files they read,
  // and where they are from.
  expect(u.setup).toEqual([
    "-- {data} is the data's directory.\nCREATE VIEW towns AS FROM '{data}/nodes.parquet';",
    "CREATE VIEW roads AS\n  FROM '{data}/edges.csv';",
  ]);
  expect(files).toEqual(["PROVENANCE.md", "edges.csv", "nodes.parquet"]);
  // In order, numbered as the files are; a statement always ends.
  expect(u.queries.map((q) => [q.number, q.name, q.question, q.empty ?? false])).toEqual([
    [1, "01-count", "How many towns are there?", false],
    [2, "02-far", "Which town is furthest?", true],
    [10, "10-map", "Where are they?", false],
  ]);
  expect(u.queries[1].sql.endsWith("SELECT 1\n;")).toBe(true);
});

test("[shell] keeps a use case out of the menu, and skips queries", () => {
  const { usecase: u } = readUseCase(useCase(withShell('menu = false\nskip = ["01-count"]')));
  expect([u.menu, u.queries.map((q) => q.name), u.skipped]).toEqual([false, ["02-far", "10-map"], ["01-count"]]);
  // A skipped query may write its data; another may not.
  const writes = { "queries/01-count.sql": "-- Question: what?\nCOPY (SELECT 1) TO '{data}/out.parquet';" };
  expect(() => readUseCase(useCase(writes))).toThrow('list "01-count" in [shell] skip');
  expect(readUseCase(useCase({ ...writes, ...withShell('skip = ["01-count"]') })).files).toEqual(["PROVENANCE.md", "edges.csv", "nodes.parquet"]);
});

test("what cannot be an example fails the build", () => {
  const fails = (files: Record<string, string | Uint8Array>, says: string) => expect(() => readUseCase(useCase(files))).toThrow(says);
  fails({ "sample/nodes.parquet": new Uint8Array(5_000_001) }, "sample/nodes.parquet is 5.0 MB");
  fails(withShell('skip = ["01-count", "02-far", "10-map"]'), "no query to run");
  fails(withShell('skip = ["03-gone"]'), "'03-gone', which is not a query");
  fails(withShell("hidden = true"), "no field 'hidden'");
  fails({ "queries/count.sql": "SELECT 1;" }, "not named NN-name.sql");
  fails({ "queries/02-near.sql": "SELECT 1;" }, "two queries are numbered 2");
  fails({ "setup.sql": "CREATE VIEW t AS FROM '{data}/gone.parquet';" }, "{data}/gone.parquet, which sample/ does not have");
  fails({ "setup.sql": "CREATE VIEW t AS FROM '{data}/t/*.parquet';" }, "not a plain file name");
  fails({ "usecase.toml": 'slug = "other"\nname = "T"\nstory = "S"' }, "slug is 'other'");
});

test("the build writes the list and the samples; a directory starting with _ is none", async () => {
  const dir = useCase();
  mkdirSync(join(dirname(dir), "_template"));
  writeFileSync(join(dirname(dir), "_template", "usecase.toml"), "");
  const dist = join(temp, "dist");
  mkdirSync(dist);
  buildUseCases(dirname(dir), dist);
  const { USECASES } = await import(join(dist, "usecases.js"));
  expect(USECASES).toEqual([readUseCase(dir).usecase]);
  expect([...new Bun.Glob("usecases/**").scanSync(dist)].sort()).toEqual(["usecases/towns/PROVENANCE.md", "usecases/towns/edges.csv", "usecases/towns/nodes.parquet"]);
});

test("the repository's use cases: every question asks something", () => {
  const all = readUseCases();
  expect(all.map((u) => u.usecase.id)).toContain("karate");
  for (const { usecase } of all) for (const q of usecase.queries) expect(q.question).not.toBe("");
});

test("the question of a query", () => {
  expect(question("-- Question: which one, of\n-- all, is it? And why?\nSELECT 1;")).toBe("Which one, of all, is it?");
  expect(question("-- Question: serde_json 1.0.1: how far?\nSELECT 1;")).toBe("serde_json 1.0.1: how far?");
  expect(question("-- Not a question. More.\nSELECT 1;")).toBe("Not a question.");
  expect(question("SELECT 1; -- which?")).toBe("");
  expect(shortNote("Who leads a club about to split, who holds it together, and who left?", 40)).toBe("Who leads a club about to split");
  expect(shortNote("Which towns are linked.", 40)).toBe("Which towns are linked");
  expect(shortNote("Which of the towns are linked by road", 20)).toBe("Which of the towns…");
});

test("{data} is the use case's files on the page's origin", () => {
  expect(withData("FROM '{data}/a.parquet' JOIN '{data}/b.csv'", "towns", "https://x.dev")).toBe("FROM 'https://x.dev/usecases/towns/a.parquet' JOIN 'https://x.dev/usecases/towns/b.csv'");
  expect(dataFiles("-- {data}/no.csv\nFROM '{data}/a.parquet', '{data}/a.parquet', read_csv('{data}/b.csv')")).toEqual(["a.parquet", "b.csv"]);
});

test("which query of a use case a word picks", () => {
  const { usecase: u } = readUseCase(useCase(withShell('skip = ["02-far"]')));
  const names = (which: string) => {
    const p = pick(u, which);
    return "queries" in p ? p.queries.map((q) => q.name) : p;
  };
  expect(names("")).toEqual(["01-count"]);
  for (const which of ["10", "010", "10-map", "map", " MAP "]) expect(names(which)).toEqual(["10-map"]);
  expect(names("all")).toEqual(["01-count", "10-map"]);
  expect(names("list")).toEqual({ list: true });
  expect(names("2")).toEqual({ error: "02-far does not run in the Shell; the ursa CLI runs it (usecases/towns)" });
  expect(names("3")).toEqual({ error: "towns has no query '3'; .example towns list shows them" });
});

test("a use case's questions, listed to fit", () => {
  const { usecase: u } = readUseCase(useCase());
  expect(questionList(u, { shown: u.queries[0], width: 100 })).toEqual([
    "2 more questions: .example towns 2 runs number 2, and .example towns all runs every one.",
    "   2  Which town is furthest? (no rows in this sample)",
    "  10  Where are they?",
  ]);
  expect(questionList(u, { width: 30 }).every((l) => l.length <= 30)).toBe(true);
  expect(questionList(u, { width: 30 })[0]).toBe("3 questions: .example towns 1");
  // Too many for the rows: the first, and where the rest are.
  expect(questionList(u, { width: 100, rows: 3 }).slice(1)).toEqual(["   1  How many towns are there?", "      … and 2 more: .example towns list"]);
  expect(nextQuestion(u, u.queries[1], 200)).toEqual(["Next, .example towns 10: Where are they? .example towns list shows them all."]);
  expect(nextQuestion(u, u.queries[2], 200)).toEqual(["That was the last question. .example towns list shows them all."]);
});

test("a query's opening comment is filled to the terminal, the question first", () => {
  const sql = "-- Question: which town is\n-- furthest? By road, as\n-- the map has it.\nSELECT 1; -- one";
  expect(refill(sql, "Which town is furthest?", 80)).toBe("-- Question: which town is furthest?\n-- By road, as the map has it.\nSELECT 1; -- one");
  expect(refill(sql, "Which town is furthest?", 24).split("\n").every((l) => l.length <= 24)).toBe(true);
  expect(refill("SELECT 1;", "", 80)).toBe("SELECT 1;");
});

test("a finger's drag scrolls the terminal by whole lines, and a tap by none", () => {
  const s = dragScroller(() => 17);
  // A tap: under the slop, nothing scrolls and nothing glides.
  s.start(300, 0);
  expect(s.move(303, 10)).toBe(0);
  expect(s.dragging()).toBe(false);
  expect(s.end()).toBe(0);
  // The finger moves down 100 px: 5 lines up into the history, 15 px owed.
  s.start(300, 0);
  expect(s.move(350, 16)).toBe(-2);
  expect(s.move(400, 32)).toBe(-3);
  expect(s.dragging()).toBe(true);
  // Lifted while moving: it glides the same way, slows down, and stops.
  expect(s.end()).toBeLessThan(0);
  let lines = 0;
  let steps = 0;
  for (let step = s.glide(16); ; step = s.glide(16)) {
    lines += step.lines;
    steps++;
    if (!step.moving) break;
  }
  expect(lines).toBeLessThan(0);
  expect(steps).toBeLessThan(600);
  // A new touch stops the glide.
  s.start(100, 5000);
  expect(s.glide(16).lines).toBe(0);
});
