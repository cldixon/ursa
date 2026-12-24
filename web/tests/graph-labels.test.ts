// The names over the graph view (public/graph-labels.js), without a browser:
// how long one is and how many there are. Which nodes are named and where is
// ursa-viz's (its labels.rs tests); the browser suites look at the result.
//
//   bun test web/tests/graph-labels.test.ts

import { expect, test } from "bun:test";
import { besideBox, budgetOf, plainNames, shorten } from "../public/graph-labels.js";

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

/** What the canvas calls each of `names`. */
const called = (names: (string | null)[]) => names.map((_, i) => plainNames(names.length, (j: number) => names[j])(i));

test("long names lose the last words that many of them share", () => {
  const airports = ["Denver International Airport", "Chicago O'Hare International Airport", "Pierre Regional Airport", "Riverton Regional Airport", "Miami International Airport", "Chadron Regional Airport", "Nome, AK", null];
  expect(called(airports)).toEqual(["Denver", "Chicago O'Hare", "Pierre", "Riverton", "Miami", "Chadron", "Nome, AK", null]);
});

test("a name stays whole where the short one would be another's, or not a name", () => {
  const twins = ["Jackson International Airport", "Jackson Regional Airport", "Denver International Airport", "Miami International Airport", "Pierre Regional Airport", "Riverton Regional Airport"];
  expect(called(twins).slice(0, 3)).toEqual(["Jackson International Airport", "Jackson Regional Airport", "Denver"]);
  // The state is part of the name: no "Little Port Walter,".
  const towns = ["Little Port Walter, AK", "Crooked Creek Village, AK", "Port Alexander Bay, AK", "Nome, AK"];
  expect(called(towns)).toEqual(towns);
});

test("short names, and names that share no last word, are as they are", () => {
  const people = ["Ann Lee", "Bo Lee", "Cy Lee", "Di Lee"];
  expect(called(people)).toEqual(people);
  const papers = ["Attention Is All You Need", "Deep Residual Learning for Images", "A Theory of the Learnable"];
  expect(called(papers)).toEqual(papers);
});

test("a label goes beside a compact box, clear of what is taken, or nowhere", () => {
  const size = { width: 100, height: 20 };
  const canvas = { w: 800, h: 400, top: 52, bottom: 44 };
  const box = (left: number, top: number, w = 40, h = 40) => ({ left, top, right: left + w, bottom: top + h });
  expect(besideBox(box(300, 200), size, canvas)).toEqual({ x: 348, y: 198 });
  // No room at the right: the left.
  expect(besideBox(box(740, 200), size, canvas)).toEqual({ x: 632, y: 198 });
  // Under the banner at the top, the place beside would be too: below it.
  const under = besideBox(box(300, 36), size, canvas)!;
  expect(under.y).toBeGreaterThanOrEqual(58);
  // Far apart, or out of view: the legend says it.
  expect(besideBox(box(100, 100, 400, 100), size, canvas)).toBeNull();
  expect(besideBox(box(900, 200), size, canvas)).toBeNull();
  expect(besideBox(box(300, 0, 20, 20), size, canvas)).toBeNull();
});
