// The names over the graph view (public/graph-labels.js), without a browser:
// how long one is and how many there are. Which nodes are named and where is
// ursa-viz's (its labels.rs tests); the browser suites look at the result.
//
//   bun test web/tests/graph-labels.test.ts

import { expect, test } from "bun:test";
import { budgetOf, shorten } from "../public/graph-labels.js";

test("a name is one line of at most 28 characters", () => {
  expect(shorten("Denver")).toBe("Denver");
  expect(shorten("  New\n York ")).toBe("New York");
  const long = shorten("Hartsfield–Jackson Atlanta International Airport");
  expect([...long].length).toBeLessThanOrEqual(28);
  expect(long.endsWith("…")).toBe(true);
  // Cut between characters, never inside one.
  expect(shorten("\u{1F6EB}".repeat(40))).toBe(`${"\u{1F6EB}".repeat(27)}…`);
});

test("a larger canvas takes more names, within bounds", () => {
  expect(budgetOf(300, 200)).toBe(40);
  expect(budgetOf(900, 700)).toBe(90);
  expect(budgetOf(4000, 2000)).toBe(150);
});
