// tokens.css, as a string, from tokens.js. scripts/build.js writes it; the
// tests compare it with the committed file.
import { palettes, shared, motif, roles, actors, codeRoles, type, space, radius } from "./tokens.js";

const kebab = (s) => s.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());

/** The value of a role (or an actor) in a palette, for light (0) or dark (1). */
export function resolve(palette, role, mode) {
  if (actors[role]) return actors[role][mode];
  const slot = roles[role][mode];
  return slot.startsWith("shared.") ? shared[slot.slice(7)] : palettes[palette][slot];
}

function block(selector, lines, indent = "") {
  return `${indent}${selector} {\n${lines.map((l) => `${indent}  ${l}`).join("\n")}\n${indent}}`;
}

// The palette's slots as --ursa-p-*: what the roles point at.
const slotLines = (name) => Object.entries(palettes[name]).map(([k, v]) => `--ursa-p-${kebab(k)}: ${v};`);

// The roles for one mode, pointing at the active palette's slots.
const roleLines = (mode) =>
  Object.entries(roles).map(([role, slots]) => {
    const slot = slots[mode];
    const value = slot.startsWith("shared.") ? `var(--ursa-shared-${kebab(slot.slice(7))})` : `var(--ursa-p-${kebab(slot)})`;
    return `--ursa-${role}: ${value};`;
  });

// The actors for one mode: the same in every palette.
const actorLines = (mode) => Object.entries(actors).map(([role, values]) => `--ursa-${role}: ${values[mode]};`);

const codeLines = Object.entries(codeRoles).map(([k, v]) => `--ursa-${k}: var(--ursa-${v});`);

export function tokensCss() {
  const fixed = [
    ...Object.entries(shared).map(([k, v]) => `--ursa-shared-${kebab(k)}: ${v};`),
    ...Object.entries(palettes).flatMap(([name, p]) =>
      Object.entries(p).map(([k, v]) => `--ursa-${name}-${kebab(k)}: ${v};`),
    ),
    `--ursa-font-sans: ${type.sans};`,
    `--ursa-font-mono: ${type.mono};`,
    ...Object.entries(type.scale).flatMap(([name, [size, lh, tracking, weight]]) => [
      `--ursa-text-${name}: ${size};`,
      `--ursa-leading-${name}: ${lh};`,
      `--ursa-tracking-${name}: ${tracking};`,
      `--ursa-weight-${name}: ${weight};`,
    ]),
    ...Object.entries(space).map(([k, v]) => `--ursa-space-${k}: ${v};`),
    ...Object.entries(radius).map(([k, v]) => `--ursa-radius-${k}: ${v};`),
  ];

  const parts = [
    `/* Generated from src/tokens.js by \`bun run build\`. Do not edit by hand. */`,
    `/* Palette: data-palette="night" (default) | "borealis" on <html>.
   Mode: data-theme="light" | "dark" on <html>; without it, the system's
   prefers-color-scheme. Components use the --ursa-<role> tokens only. */`,
    block(":root", fixed),
    `/* The active palette's slots. */`,
    block(':root,\n:root[data-palette="night"]', slotLines("night")),
    block(':root[data-palette="borealis"]', slotLines("borealis")),
    `/* Roles, light mode (the default). */`,
    block(":root", [...roleLines(0), ...actorLines(0), ...codeLines, "color-scheme: light;"]),
    `/* Roles, dark mode: by the system unless the page says light, or when
   the page says dark. .ursa-ground puts one section (a hero, the shell's
   window) on the dark ground in either mode. */`,
    `@media (prefers-color-scheme: dark) {\n${block(':root:not([data-theme="light"])', [...roleLines(1), ...actorLines(1), ...codeLines, "color-scheme: dark;"], "  ")}\n}`,
    block(':root[data-theme="dark"],\n.ursa-ground', [...roleLines(1), ...actorLines(1), ...codeLines, "color-scheme: dark;"]),
    `/* A ground section's own text and background: its children inherit the
   colour computed here, not the page's. */`,
    block(".ursa-ground", ["background-color: var(--ursa-bg);", "color: var(--ursa-fg);"]),
  ];
  return parts.join("\n\n") + "\n";
}

/** The motif's colour stops, for halftone.js. */
export { motif };
