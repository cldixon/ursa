// What the composer's text is: a note to the others in the session, SQL, or a
// dot-command. Notes are prose, and prose begins with SQL's words too ("with
// Denver closed, who is stranded?", "show me what breaks", "select the hubs"),
// so a first word alone never makes it SQL: it has to go on as a statement of
// that kind does, and not read as a sentence.
//
//   intent("with Denver closed, who is stranded?")   // {kind: "note", text, ambiguous: true}
//   intent("with t as (select 1) select * from t")   // {kind: "sql", …}
//
// `#` in front always makes a note, and a `;` at the end always makes SQL.
// `ambiguous` says that the text begins with one of SQL's words, or is
// punctuated as a statement: the composer then says which it took it for, and
// changes it at a click. No session is asked: it is decided at each keystroke.

/** The words a statement starts with. */
const FIRST = /^(select|with|from|values|show|describe|desc|explain|create|drop|alter|insert|update|delete|truncate|copy|set|reset|attach|detach|call|use|pragma|summarize|load|install|pivot|unpivot|merge|refresh)\b/i;

/** Words of a sentence that SQL never has bare: not names, not aliases, not keywords. */
const PROSE = new Set(
  "the this that these those me my mine you your please who whose what why how would could should can cannot can't don't doesn't isn't let's we our they them their there here some more most is are was were be been does did do".split(" "),
);
/** Of those, the ones that SQL has after another word: `IS NULL`, `ON CONFLICT DO`. */
const SQL_AFTER = { is: /^(not|null|true|false|unknown|distinct|json|normalized|labeled|source|destination|directed)$/, do: /^(nothing|update)$/ };

const NAME = String.raw`(?:"[^"]*"|[\w$]+)(?:\.(?:"[^"]*"|[\w$]+))*`;
const re = (source) => new RegExp(source.replaceAll("NAME", NAME), "i");

/** How a statement goes on after its first word, by that word. */
const SHAPES = {
  // Something no sentence has: a FROM, a star, a call, a number, a string, an operator.
  select: re(String.raw`^select\s+(?:(?:distinct|all)\s+)?(?:[\s\S]*\bfrom\b|[-+]?[\d.'"$*(]|NAME\s*(?:\(|::|[-+*/%=<>|]\s*[\w'"(]|,\s*NAME\s*(?:,|$)|\s+as\s+NAME\s*(?:,|$))|(?:null|true|false|current_\w+)\b)`),
  with: re(String.raw`^with\s+(?:recursive\s+)?NAME\s*(?:\([^)]*\)\s*)?as\s*(?:(?:not\s+)?materialized\s*)?\(`),
  from: re(String.raw`^from\s+(?:NAME|'[^']*')\s*(?:$|\(|,\s*NAME\s*$|(?:as\s+)?(?:NAME\s+)?(?:select|where|join|inner|left|right|full|cross|limit|order|group)\b)`),
  values: /^values\s*\(/i,
  show: re(String.raw`^show\s+(?:all|tables|columns|functions|databases|schemas|catalogs|views|variables|(?:create\s+(?:table|view)|columns\s+(?:from|in)|tables\s+from|functions\s+like|time\s+zone)\b[\s\S]*|[\w$]+(?:\.[\w$]+)+)\s*$`),
  describe: re(String.raw`^describe\s+(?:(?:NAME|'[^']*')\s*$|(?:select|with|table)\b)`),
  desc: re(String.raw`^desc\s+(?:NAME|'[^']*')\s*$`),
  create: /^create\s+(?:or\s+replace\s+)?(?:(?:temp|temporary|unbounded|external|materialized|unique|global|local)\s+)*(?:table|view|property\s+graph|schema|database|catalog|function|index|sequence|macro|type|secret)\s+\S/i,
  drop: /^drop\s+(?:materialized\s+)?(?:table|view|property\s+graph|schema|database|function|index|sequence|macro|type|secret)\s+\S/i,
  alter: /^alter\s+(?:table|view|property\s+graph|schema|database|session|system)\s+\S/i,
  insert: /^insert\s+(?:or\s+\w+\s+)?(?:into|overwrite)\s+\S/i,
  update: re(String.raw`^update\s+NAME\s+(?:(?:as\s+)?NAME\s+)?set\s+NAME\s*=`),
  delete: re(String.raw`^delete\s+from\s+NAME\s*(?:$|(?:(?:as\s+)?NAME\s+)?(?:where|using)\b)`),
  truncate: re(String.raw`^truncate\s+(?:table\s+)?NAME\s*$`),
  copy: re(String.raw`^copy\s+(?:\(|(?:NAME)\s*(?:\([^)]*\)\s*)?(?:to|from)\s+['"$])`),
  set: re(String.raw`^set\s+(?:(?:session|local|variable)\s+)?(?:NAME\s*=|NAME\s+to\s+['"\d]|time\s+zone\b)`),
  reset: re(String.raw`^reset\s+NAME\s*$`),
  attach: /^attach\s+(?:database\s+)?(?:if\s+not\s+exists\s+)?'/i,
  detach: re(String.raw`^detach\s+(?:database\s+)?(?:if\s+exists\s+)?NAME\s*$`),
  call: re(String.raw`^call\s+NAME\s*\(`),
  pragma: re(String.raw`^pragma\s+NAME\s*(?:$|[(=])`),
  merge: /^merge\s+into\s+\S/i,
};

/** `sql` without its strings, quoted names and comments: what is left are its own words. */
function bare(sql) {
  return sql
    .replace(/--[^\n]*/g, " ")
    .replace(/\/\*[\s\S]*?(\*\/|$)/g, " ")
    .replace(/\$(\w*)\$[\s\S]*?(\$\1\$|$)/g, "''")
    // A quote inside a word is an apostrophe (don't): a sentence's, not a string's.
    .replace(/(?<![\p{L}\p{N}])'(?:[^']|'')*('|$)/gu, "''")
    .replace(/"[^"]*("|$)/g, '""');
}

/** Whether `words` (bare()'s) read as a sentence. */
function sentence(words) {
  // It asks: but `id = ?` is a parameter.
  if (/\?\s*$/.test(words) && !/(?:[=<>(,+*/%-]|\b(?:limit|offset|in|like|and|or))\s*\?\s*$/i.test(words)) return true;
  const found = [...words.toLowerCase().matchAll(/(?<![\w$."])([\p{L}][\p{L}\p{N}_$]*(?:['’][\p{L}]+)?)(?!\s*\.\s*[\w"*])/gu)].map((m) => ({ word: m[1].replace("’", "'"), after: words.slice(m.index + m[1].length).trimStart() }));
  return found.some(({ word, after }, i) => {
    if (!PROSE.has(word)) return false;
    // A name it was given (`count(*) AS most`), or a call of one.
    if (found[i - 1]?.word === "as" || after.startsWith("(")) return false;
    return !SQL_AFTER[word]?.test(found[i + 1]?.word ?? "");
  });
}

/** Whether `text` is a statement, and not prose that begins as one. */
export function looksLikeSql(text) {
  const t = text.trim().replace(/^\(+\s*(?=(?:select|with|values|from)\b)/i, "");
  const first = t.match(FIRST)?.[1].toLowerCase();
  if (!first) return false;
  if (first === "explain") {
    const rest = t.replace(/^explain\s+(?:(?:analyze|verbose|format\s+\w+)\s+|\([^)]*\)\s*)*/i, "");
    return rest !== t && looksLikeSql(rest);
  }
  if (!SHAPES[first]) return false;
  // The first statement says what the text is; what it names is as it was typed.
  const words = bare(t);
  return !sentence(words.split(";")[0].trim()) && SHAPES[first].test(t.replace(/\/\*[\s\S]*?\*\/|--[^\n]*/g, " "));
}

/**
 * What `raw` is: {kind: "note" | "sql" | "command" | "script", text, ambiguous}.
 * `forced` ("note" or "sql") is the kind its author chose instead.
 */
export function intent(raw, forced = null) {
  const t = raw.trim();
  const is = (kind, text = t, ambiguous = false) => ({ kind, text, ambiguous });
  if (t.startsWith("#")) return is("note", t.replace(/^#+\s*/, ""));
  // A script (a finding's steps, replayed) may start with a comment.
  const code = t.replace(/^(\s*(--[^\n]*(\n|$)|\/\*[\s\S]*?\*\/))+/, "").trim();
  if (code !== t) return code ? is("script") : is("note");
  if (/^\.\S.*\n/.test(t)) return is("script");
  if (/^\.[a-z]/i.test(t)) return is("command");
  const ambiguous = FIRST.test(t.replace(/^\(+\s*/, "")) || /;$/.test(t);
  if (forced && t) return is(forced, t, true);
  // Ended as a statement is, it is one.
  if (/;$/.test(t)) return is("sql", t, ambiguous);
  return is(looksLikeSql(t) ? "sql" : "note", t, ambiguous);
}
