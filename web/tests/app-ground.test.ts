// The apps' ground (style.css): by night the shell and the console sit on
// their own black, not the design system's Night ground, so the actor
// colours (URSA-91) and the graph view's marks are checked against it here
// as well as by ursa-design's own tests.
import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
// @ts-expect-error: a plain module of the design system.
import { actors } from "../../ursa-design/src/tokens.js";
// @ts-expect-error: a plain module of the design system.
import { contrast } from "../../ursa-design/src/contrast.js";

const css = readFileSync(join(import.meta.dir, "../public/style.css"), "utf8");

/** The value a block sets for a custom property: the first after `after`. */
function value(name: string, after: string): string {
  const from = css.indexOf(after);
  expect(from).toBeGreaterThanOrEqual(0);
  const m = css.slice(from).match(new RegExp(`${name}:\\s*([^;]+);`));
  expect(m).not.toBeNull();
  return m![1].trim();
}

const DARK = ':root[data-theme="dark"] {';
const ground = { light: { bg: "#FFFFFF", surface: "#F5F3FF" }, dark: { bg: value("--ursa-bg", DARK), surface: value("--ursa-surface", DARK) } };
const actor = (name: string, m: "light" | "dark"): string => actors[name][m === "light" ? 0 : 1];

for (const m of ["light", "dark"] as const) {
  test(`${m}: actor text is 4.5:1 on the apps' ground and surface`, () => {
    for (const name of ["actor-you", "actor-agent"]) {
      for (const bg of [ground[m].bg, ground[m].surface]) {
        expect(contrast(actor(name, m), bg)).toBeGreaterThanOrEqual(4.5);
      }
    }
    expect(contrast(actor("on-actor-agent", m), actor("actor-agent-fill", m))).toBeGreaterThanOrEqual(4.5);
  });

  test(`${m}: the dashed border and the fill are 3:1 on the apps' ground`, () => {
    for (const name of ["actor-agent-dash", "actor-agent-fill"]) {
      expect(contrast(actor(name, m), ground[m].bg)).toBeGreaterThanOrEqual(3);
    }
  });
}

test("the graph's marks are 3:1 on the ground in both modes, each its own colour", () => {
  // Light: the first :root block; dark: the data-theme="dark" one, falling
  // back to the light value for marks that flip with their actor token.
  const marks = ["highlight", "selection", "pin", "agent", "ghost"];
  for (const m of ["light", "dark"] as const) {
    const colours = marks.map((k) => {
      const dark = m === "dark" ? css.slice(css.indexOf(':root[data-theme="dark"] {\n  --graph-edge')).match(new RegExp(`--graph-${k}:\\s*([^;]+);`)) : null;
      let v = dark ? dark[1].trim() : value(`--graph-${k}`, ":root {");
      const ref = v.match(/^var\(--ursa-([\w-]+)\)$/);
      if (ref) v = actor(ref[1], m);
      expect(v).toMatch(/^#[0-9a-fA-F]{6}$/);
      expect(contrast(v, ground[m].bg)).toBeGreaterThanOrEqual(3);
      return v.toLowerCase();
    });
    expect(new Set(colours).size).toBe(marks.length);
  }
});
