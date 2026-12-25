// Query parameters (console/params.js): what a statement declares, what is
// sent for it, and where the nodes of the next drawing go. `bun test`.
import { describe, expect, test } from "bun:test";
import { filled, firstValues, holdPlaces, loadChoices, parseParams, valuesText } from "../console/params.js";
import { statements } from "../console/statements.js";

const MAP = `-- @title Traffic
-- @param month slider = '2026-02' FROM (SELECT DISTINCT month FROM r ORDER BY 1)
-- what it carried
-- @param measure toggle passengers|freight
.graph SELECT src, $measure FROM r -- $month
  WHERE month = $month AND note <> 'a  $month'
  NODES (SELECT id, season_$measure AS s FROM a) SIZE BY $measure;`;
const months = async () => ({ values: ["2026-01", "2026-02", null, "2026-02"], numeric: false });

describe("a statement with parameters", () => {
  test("is read, asked for its choices, and sent as one plain .graph line", async () => {
    const asked: string[] = [];
    const t = await loadChoices(parseParams(MAP)!, (sql: string) => (asked.push(sql), months()));
    expect(asked).toEqual(["SELECT DISTINCT month FROM r ORDER BY 1"]);
    expect(t.title).toBe("Traffic");
    const values = firstValues(t);
    expect(values).toEqual({ month: 1, measure: 0 });
    expect(filled(t, { month: 0, measure: 1 })).toBe(".graph SELECT src, freight FROM r WHERE month = '2026-01' AND note <> 'a  $month' NODES (SELECT id, season_freight AS s FROM a) SIZE BY freight");
    expect(valuesText(t, values)).toBe("month 2026-02, measure passengers");
  });
  test("SQL keeps its lines, numbers are bare, and written strings are strings", async () => {
    const t = await loadChoices(parseParams("-- @param k slider FROM (SELECT 1)\n-- @param c toggle 'A|B'|'it''s'\nSELECT $k,\n $c, $kk")!, async () => ({ values: [1n, 2n], numeric: true }));
    expect(filled(t, { k: 1, c: 1 })).toBe("SELECT 2,\n 'it''s', $kk");
    expect(t.params[1].choices.map((c: any) => c.label)).toEqual(["A|B", "it's"]);
  });
  test("a title needs no parameters", async () => {
    const t = await loadChoices(parseParams("-- @title Every company\n.graph g\n  SIZE BY n;")!, months);
    expect([t.title, t.params, filled(t, firstValues(t))]).toEqual(["Every company", [], ".graph g SIZE BY n"]);
    expect(() => parseParams("-- @title Every company\n")).toThrow("no statement under the @title line");
  });
  test("none, and what is wrong with one", async () => {
    expect(parseParams("-- a comment\nSELECT $1")).toBeNull();
    expect(() => parseParams("-- @param a dial 1|2\nSELECT $a")).toThrow("not a control");
    expect(() => parseParams("-- @param a slider\nSELECT $a")).toThrow();
    expect(() => parseParams("-- @param a toggle 1|2\nSELECT '$a'")).toThrow("does not use it");
    expect(() => parseParams("-- @param a toggle 1|2\n")).toThrow("no statement");
    expect(() => firstValues(parseParams("-- @param a toggle = 3 1|2\nSELECT $a")!)).toThrow("not one of its choices");
    await expect(loadChoices(parseParams("-- @param a slider FROM (SELECT 1)\nSELECT $a")!, async () => ({ values: [], numeric: true }))).rejects.toThrow("no rows");
  });
  test("is one statement among others, a .graph over several lines too", () => {
    const text = `SELECT 1;\n${MAP}\nSELECT 2;\n-- @param a toggle 1|2\n.graph x\n WHERE $a\n\n.tables`;
    const all = statements(text);
    expect(all.map((s: any) => [Boolean(s.params), s.command])).toEqual([[false, false], [true, false], [false, false], [true, false], [false, true]]);
    expect(all[1].text).toBe(MAP.slice(0, -1));
    expect(text.slice(all[1].from, all[1].to)).toBe(MAP);
    expect(all[3].text).toBe("-- @param a toggle 1|2\n.graph x\n WHERE $a");
    expect(statements("-- a comment\nSELECT 1").length).toBe(1);
  });
});

describe("holdPlaces", () => {
  const graph = (ids: string[], edges: number[][]) => ({ n: ids.length, src: edges.map((e) => e[0]), dst: edges.map((e) => e[1]), ids: { get: (i: number) => ids[i] } });
  const places = new Map([["a", [0, 0]], ["b", [10, 0]], ["c", [0, 10]]]);
  test("puts the nodes it knows where they were, in any order", () => {
    expect([...holdPlaces(graph(["c", "a"], []), places)!]).toEqual([0, 0, 10, 0]);
  });
  test("puts a new one beside its neighbours", () => {
    const xy = holdPlaces(graph(["a", "b", "c", "new", "far"], [[3, 1], [4, 3]]), places)!;
    expect(Math.hypot(xy[3] - 10, xy[8])).toBeLessThan(3);
    expect(Math.hypot(xy[4] - 10, xy[9])).toBeLessThan(6);
    expect([...xy].every(Number.isFinite)).toBe(true);
  });
  test("leaves another graph to its layout", () => {
    expect(holdPlaces(graph(["a", "x", "y", "z"], []), places)).toBeNull();
  });
});
