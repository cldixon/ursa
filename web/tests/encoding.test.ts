// What a result's columns draw (console/encoding.js).
import { expect, test } from "bun:test";
import { categoryOf, encoding } from "../console/encoding.js";

const column = (name: string, type: string, role?: string) => ({ name, type, metadata: role ? { "ursa.role": role } : {} });
/** An Arrow table, as far as encoding() reads one. */
const table = (...columns: unknown[][]) => ({ numRows: columns[0].length, getChildAt: (i: number) => ({ get: (r: number) => columns[i][r] }) });

test("text is a category when its values repeat", () => {
  expect(categoryOf(["a", "a", "a", "b", "b", "b"])).toBe(true);
  expect(categoryOf(["a", "a", "a"])).toBe(false);
  expect(categoryOf(["a", "b", "c", "a"])).toBe(false);
  expect(categoryOf([null, null])).toBe(false);
});

test("the first number sizes, the first category colours, and a name labels", () => {
  const columns = [column("id", "Int64"), column("name", "Utf8"), column("club", "Utf8"), column("score", "Float64"), column("age", "Int64")];
  const rows = table([1, 2, 3, 4, 5, 6], ["a", "b", "c", "d", "e", "f"], ["x", "x", "x", "y", "y", "y"], [1, 2, 3, 4, 5, 6], [1, 1, 1, 1, 1, 1]);
  expect(encoding(columns, rows)).toEqual({ size: "score", color: "club", label: "name" });
});

test("an algorithm's groups colour, though they are numbers", () => {
  const columns = [column("node", "Int64", "node"), column("community", "Int64", "category")];
  expect(encoding(columns, table([1, 2], [0, 1]))).toEqual({ size: null, color: "community", label: null });
});

test("the node's own key is none of them", () => {
  expect(encoding([column("id", "Int64")], table([1, 2]))).toEqual({ size: null, color: null, label: null });
});
