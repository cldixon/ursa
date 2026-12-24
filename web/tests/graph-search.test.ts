// The search box's commands (public/graph-search.js), with no browser:
//   bun test tests/graph-search.test.ts
import { expect, test } from "bun:test";
import { exactMatches, findCommand, idWord } from "../public/graph-search.js";

test("the box runs .find with what was typed, on one line", () => {
  expect(findCommand("33")).toBe(".find 33");
  expect(findCommand("  Mr. Hi ")).toBe(".find Mr. Hi");
  expect(findCommand("WHERE club = 'Officer';")).toBe(".find WHERE club = 'Officer'");
  // A line break would be a second command.
  expect(findCommand("a\n.quit")).toBe(".find a .quit");
  expect(findCommand("")).toBeNull();
  expect(findCommand(" ; ")).toBeNull();
});

test("a key is an id an explore command can read", () => {
  expect(idWord("33")).toBe("33");
  expect(idWord("ann")).toBe("ann");
  expect(idWord("cy d")).toBe("'cy d'");
  expect(idWord("o'neil")).toBe("'o''neil'");
  expect(idWord("")).toBe("''");
});

test("what is a node's key, or its name, is that node", () => {
  const nodes = [["DEN", "Denver International Airport"], ["ADK", "Adak"], ["den", "Another"], ["HDN", "Yampa Valley (near Denver)"], ["LGA", "La Guardia"], ["X1", "La Guardia"]];
  const find = (typed: string, shown = (_: number) => true) => exactMatches(typed, nodes.length, { key: (i: number) => nodes[i][0], name: (i: number) => nodes[i][1], shown });
  expect(find("DEN")).toEqual([0]);
  expect(find(" den ")).toEqual([2]);
  expect(find("Den")).toEqual([0, 2]);
  expect(find("adak")).toEqual([1]);
  expect(find("la guardia")).toEqual([4, 5]);
  // Part of a name, a condition and a hidden node are .find's to answer.
  expect(find("Denver")).toEqual([]);
  expect(find("WHERE code = 'DEN'")).toEqual([]);
  expect(find("LGA", (i) => i !== 4)).toEqual([]);
});
