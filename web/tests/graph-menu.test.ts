// What the Graph view's menu offers, and what it says a command did
// (graph-menu.js), and how the session's pins are read from a result
// (graph-data.js): no browser. tests/graph-actions.ts drives them in one.
//
//   bun test web/tests/graph-menu.test.ts

import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { readResult } from "../../ursa-viz/ui/ugr.js";
import { drawingOf } from "../public/graph-data.js";
import { word } from "../public/graph-inspector.js";
import { GRAPH_KEYS, menuItems, spoken } from "../public/graph-menu.js";

const labels = (of: any) => menuItems(of).filter(Boolean).map((i: any) => (i.disabled ? `(${i.label})` : i.label));

test("a node's menu has every action, and paths once one has begun", () => {
  expect(labels({ nodes: 1, key: "7" })).toEqual(["Expand", "Expand all", "Hide", "Hide others", "Pin", "Path from here", "(Path to here)", "Inspect", "Copy id"]);
  expect(labels({ nodes: 1, key: "7", pinned: true, pathFrom: { key: "3" } })).toContain("Path to here from 3");
  expect(labels({ nodes: 1, key: "7", pinned: true })).toContain("Unpin");
  // Not from a node to itself.
  expect(labels({ nodes: 1, key: "3", pathFrom: { key: "3" } })).toContain("(Path to here)");
});

test("several nodes have a path between them when they are two", () => {
  expect(labels({ nodes: 2 })).toContain("Path between them");
  expect(labels({ nodes: 3 })).toContain("(Path between them)");
  expect(labels({ nodes: 3 })).toContain("Copy ids");
});

test("a query's rows have no neighbours, and a grouped drawing no pins", () => {
  expect(labels({ nodes: 1, key: "7", graph: false })).toEqual(["(Expand)", "(Expand all)", "Hide", "Hide others", "Pin", "Inspect", "Copy id"]);
  expect(labels({ nodes: 1, key: "7", grouped: true, group: "closed" })).toEqual(["Open the group", "Hide", "Hide others", "Inspect", "Copy id"]);
  expect(labels({ nodes: 1, key: "7", grouped: true, group: "open" })[0]).toBe("Close the group");
});

test("empty space has the view's menu", () => {
  expect(labels({ nodes: 0 })).toEqual(["Undo", "Redo", "(Show the hidden nodes)", "Fit the graph", "Find nodes…", "Keys…"]);
  expect(labels({ nodes: 0, hidden: 1200 })).toContain("Show the hidden nodes (1,200)");
});

test("every key the menu names is in the list of keys", () => {
  const listed = GRAPH_KEYS.flatMap(([keys]) => keys.split(", "));
  for (const of of [{ nodes: 0 }, { nodes: 1, key: "7" }]) {
    for (const item of menuItems(of)) {
      if (item?.keys && item.keys !== "Shift+Enter") expect(listed).toContain(item.keys);
    }
  }
});

test("what a command did is said as a sentence", () => {
  expect(spoken(".expand 2", "+4 nodes, +18 edges")).toBe("Expanded 2: 4 nodes and 18 edges added");
  expect(spoken(".hide 33", "-1 node, -17 edges\n")).toBe("Hid 33: 1 node and 17 edges gone");
  expect(spoken(".hide others 0 33", "-32 nodes, -78 edges")).toBe("Hid every node but 0 33: 32 nodes and 78 edges gone");
  expect(spoken(".show all", "+1 node, +0 edges")).toBe("Showed all: 1 node and 0 edges added");
  // What the engine says in words already is said as it is.
  for (const said of ["Undid .hide 33: +1 node, +17 edges", "Pinned 5 at 1, 2", "Nothing to undo"]) expect(spoken(".undo", said)).toBe(said);
});

test("a node called a word of the commands is named in quotes", () => {
  expect(["33", "others", "AT", "all", "New York", "it's"].map(word)).toEqual(["33", "'others'", "'AT'", "'all'", "'New York'", "'it''s'"]);
});

test("a result with no pins has none", () => {
  const file = readFileSync(join(import.meta.dir, "../../ursa-engine/tests/fixtures/graph_view_karate.ugr"));
  const g: any = drawingOf(readResult(file.buffer.slice(file.byteOffset, file.byteOffset + file.byteLength) as ArrayBuffer), 0);
  expect(g.pins).toBeNull();
});
