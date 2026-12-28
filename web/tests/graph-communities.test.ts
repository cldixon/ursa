// The colours of a drawing with none of its own (public/graph-communities.js).
//
//   bun test tests/graph-communities.test.ts
import { describe, expect, test } from "bun:test";
import { coloursOf, communityOf, worthColouring } from "../public/graph-communities.js";

/** A drawing of `n` nodes, called a, b, c … where `names` has them and by their ids where not. */
function drawing(n: number, edges: [number, number][] = [], more: object = {}) {
  return {
    n,
    src: Uint32Array.from(edges, (e) => e[0]),
    dst: Uint32Array.from(edges, (e) => e[1]),
    removed: new Uint8Array(n),
    ids: { get: (i: number) => BigInt(100 + i) },
    nameOf: (i: number) => (i < 2 ? "ab"[i] : null),
    ...more,
  } as any;
}

describe("worthColouring", () => {
  test("a graph with neither colours, groups nor a fixed layout, from 200 nodes up", () => {
    expect(worthColouring(drawing(200))).toBe(true);
    expect(worthColouring(drawing(199))).toBe(false);
    expect(worthColouring(drawing(200, [], { color: new Uint32Array(200) }))).toBe(false);
    expect(worthColouring(drawing(200, [], { grouped: { groups: 3 } }))).toBe(false);
    expect(worthColouring(drawing(200, [], { layout: { kind: "rings" } }))).toBe(false);
  });
});

describe("communityOf", () => {
  const of = Uint32Array.of(0, 0, 1);
  test("a node added since takes a neighbour's, at either end of the edge", () => {
    const graph = drawing(6, [[3, 2], [1, 4]]);
    expect([...communityOf(graph, of)]).toEqual([0, 0, 1, 1, 0, 8]);
  });
  test("an edge between nodes there were changes neither", () => {
    expect([...communityOf(drawing(4, [[1, 2], [2, 3]]), of)]).toEqual([0, 0, 1, 1]);
  });
  test("nodes taken away again take theirs with them", () => {
    expect([...communityOf(drawing(2), of)]).toEqual([0, 0]);
  });
});

describe("coloursOf", () => {
  const of = Uint32Array.of(0, 0, 0, 1, 1, 8);
  const degree = Uint32Array.of(1, 5, 2, 3, 3, 1);
  test("each is named by its largest node, by its name or else its id, and counted", () => {
    const graph = coloursOf(drawing(6), of, degree);
    expect(graph.colorBy).toBe("community");
    expect([...graph.color]).toEqual([...of]);
    expect(graph.colorLabels).toEqual(["b", "103"]);
    expect(graph.colorCounts).toEqual([3, 2]);
    expect([graph.colorOther, graph.colorMissing]).toEqual([1, 0]);
  });
  test("a hidden node is neither counted nor names one", () => {
    const graph = coloursOf(drawing(6, [], { removed: Uint8Array.of(0, 1, 0, 1, 1, 0) }), of, degree);
    expect(graph.colorLabels).toEqual(["102"]);
    expect(graph.colorCounts).toEqual([2]);
  });
  test("a drawing's own colours stay", () => {
    const own = drawing(6, [], { color: Uint32Array.of(1, 1, 1, 0, 0, 0), colorBy: "club" });
    expect(coloursOf(own, of, degree).colorBy).toBe("club");
  });
});
