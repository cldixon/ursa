import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { tokensCss, resolve } from "../src/css.js";
import { palettes, roles, contrastFloors } from "../src/tokens.js";
import { contrast } from "../src/contrast.js";
import { bandStrength } from "../src/halftone.js";

const root = join(import.meta.dir, "..");

test("tokens.css is current (run `bun run build` after editing src/tokens.js)", () => {
  expect(readFileSync(join(root, "tokens.css"), "utf8")).toBe(tokensCss());
});

test("no token refers to itself (a cycle makes it invalid at runtime)", () => {
  for (const [, name, value] of tokensCss().matchAll(/(--[\w-]+):\s*([^;]+);/g)) {
    expect(value).not.toContain(`var(${name})`);
  }
});

test("both palettes have the same slots", () => {
  expect(Object.keys(palettes.borealis).sort()).toEqual(Object.keys(palettes.night).sort());
});

test("every role points at a slot that exists", () => {
  for (const name of Object.keys(palettes)) {
    for (const role of Object.keys(roles)) {
      for (const mode of [0, 1]) {
        expect(resolve(name, role, mode)).toMatch(/^#[0-9A-F]{6}$/);
      }
    }
  }
});

for (const name of Object.keys(palettes)) {
  for (const [mode, label] of [
    [0, "light"],
    [1, "dark"],
  ]) {
    for (const [fg, bg, floor] of contrastFloors) {
      test(`${name} ${label}: ${fg} on ${bg} is at least ${floor}:1`, () => {
        const ratio = contrast(resolve(name, fg, mode), resolve(name, bg, mode));
        expect(ratio).toBeGreaterThanOrEqual(floor);
      });
    }
  }
}

test("the halftone keeps its text column and top bar clear", () => {
  for (let v = 0; v <= 1; v += 0.05) {
    for (let u = 0; u <= 0.46; u += 0.02) expect(bandStrength(u, v)).toBe(0);
  }
  for (let u = 0; u <= 1; u += 0.05) expect(bandStrength(u, 0.1)).toBe(0);
  // and draws something on the right
  expect(bandStrength(0.9, 0.4)).toBeGreaterThan(0.3);
});
