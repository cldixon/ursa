// What sizes, colours and names the nodes of a result whose rows are nodes
// (core.js): the first number, the first category and the first name among
// its columns. So a plain SELECT says how it is drawn, by what it selects and
// in which order.
//
//   encoding(columns, rows)  // {size: "pagerank", color: "club", label: null}
//
// `columns` are `query`'s, and `rows` its first rows (an Arrow table): text is
// a category when its values repeat, which only the rows can tell. A column's
// `ursa.role`, or the name an algorithm's column goes by, says it outright.

const ROLE = "ursa.role";
const CATEGORY = /^(community|component|cluster|label|group)$/i;
const NAME = /^(name|title)$/i;
const NUMBER = /^(U?Int\d+|Float\d+|Decimal)/;
const TEXT = /^(Utf8|LargeUtf8|Dictionary|Boolean)/;
const KEY = /^(id|node)$/i;

/** Whether text values repeat enough to be categories: two of them or more, each on three rows or more on average. */
export function categoryOf(values) {
  const seen = new Set(values.filter((v) => v !== null && v !== undefined));
  return seen.size >= 2 && seen.size * 3 <= values.length;
}

export function encoding(columns, rows) {
  const role = (c) => c.metadata?.[ROLE] ?? null;
  const marked = columns.some((c) => role(c) === "node");
  // Not the node's own key, and not another table's.
  const others = columns.map((c, i) => ({ ...c, i })).filter((c) => (marked ? role(c) !== "node" : !KEY.test(c.name)));
  const values = (c) => Array.from({ length: rows.numRows }, (_, r) => rows.getChildAt(c.i).get(r));
  const category = (c) => role(c) === "category" || (role(c) !== "metric" && (CATEGORY.test(c.name) || (TEXT.test(c.type) && !NAME.test(c.name) && categoryOf(values(c)))));
  const color = others.find(category);
  const size = others.find((c) => c !== color && NUMBER.test(c.type) && !category(c));
  const label = others.find((c) => c !== color && TEXT.test(c.type) && NAME.test(c.name));
  return { size: size?.name ?? null, color: color?.name ?? null, label: label?.name ?? null };
}
