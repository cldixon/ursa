# ursa-design

Ursa's design system: the colours, type and shared pieces of
https://ursagraph.dev, its docs and Ursa Shell. Plain CSS and two small ES
modules, no dependencies, no build step for consumers.

The design lives in the Paper file "Ursa", page "Ursa design system" (the
overview, the two palettes, type, and how the palettes meet) and page
"Landing page" (the landing page and the Shell beacon's spec). This package
is the code side of it, and where the two disagree, this package wins.

```bash
cd ursa-design
bun run preview   # http://localhost:4310/ : every token, both palettes, both modes
bun run build     # after editing src/tokens.js: rewrites tokens.css
bun test          # tokens.css is current, contrast floors hold, the motif's layout
```

The preview takes `?palette=borealis&theme=dark` to start in any state.

## Two axes: palette and mode

| axis | attribute on `<html>` | values |
|---|---|---|
| palette | `data-palette` | `night` (default), `borealis` |
| mode | `data-theme` | `light`, `dark`; without it, `prefers-color-scheme` |

`data-theme` is the attribute the site, Starlight, the shell and the console
already use for light and dark, so it keeps that meaning here. The palette is
its own axis, so any palette works in either mode.

- **Night**, the default: purple, for the night sky the constellations sit
  in. Ursa Violet carries the brand; the shell's `ursa>` is violet.
- **Borealis**: polar navy, a mint aurora and a sky blue, after the northern
  lights by way of the Alaska Airlines livery.

The two are never blended into one palette. Ideas for how they meet (a
user setting, Night for the interface and Borealis for data, Borealis for
occasions) are in the Paper file; none is decided.

A section can sit on the dark ground in either mode (a hero, a shell window
on a light page) with `class="ursa-ground"`.

## Roles: what components use

Components use these and nothing else, so they work in every palette and
mode. The palette primitives (`--ursa-night-*`, `--ursa-borealis-*`) exist
for documentation and rare cases; reach for a role first.

| token | light mode | dark mode | for |
|---|---|---|---|
| `--ursa-bg` | page | ground | the page |
| `--ursa-surface` | tile | panel | code blocks, cards, inputs |
| `--ursa-rule` | rule | panel | hairlines, borders |
| `--ursa-fg` | ink | on-ground | text |
| `--ursa-muted` | muted | on-ground-muted | secondary text |
| `--ursa-primary` | primary | primary | buttons, the focus ring (a fill, never text) |
| `--ursa-on-primary` | | | text on a primary fill |
| `--ursa-link` | link | link-on-ground | links, the `ursa>` prompt |
| `--ursa-accent` | accent | accent-on-ground | strings, highlights |
| `--ursa-error` | | | errors |

Actors, for a paired session: who did a thing. They do not follow
`data-palette`; they are the same over Night and Borealis and change only
with the mode.

| token | light mode | dark mode | for |
|---|---|---|---|
| `--ursa-actor-you` | #6A4CF0 | #9B85FF | your marks: text, rings, selection |
| `--ursa-actor-agent` | #0E7A5C | #34D6A6 | the agent's text and borders |
| `--ursa-actor-agent-fill` | #0E7A5C | #34D6A6 | a solid agent fill (Apply) |
| `--ursa-on-actor-agent` | #FFFFFF | #062A22 | text on that fill |
| `--ursa-actor-agent-tint` | #EAF8F3 | #0F1F1B | the agent's quiet background |
| `--ursa-actor-agent-rule` | #A8DCCB | #2A5A4B | the agent's hairline (decoration) |
| `--ursa-actor-agent-dash` | #5A9783 | #2F6F5C | the dashed "not yet" border |

Code and the shell: `--ursa-code-bg`, `-fg`, `-prompt`, `-keyword` (the text
colour, set bold), `-string`, `-comment`, `-command` (dot-commands), `-error`.

Type: `--ursa-font-sans` (Geist), `--ursa-font-mono` (Geist Mono), and for
each of `display`, `h1`, `h2`, `h3`, `body`, `small`, `label`, `code`:
`--ursa-text-*`, `--ursa-leading-*`, `--ursa-tracking-*`, `--ursa-weight-*`.
Space: `--ursa-space-{1,2,3,4,6,8,12,16,24}` (4 to 96 px). Radius:
`--ursa-radius-{sm,md,lg,full}`.

## Rules

- Every text role meets WCAG AA (4.5:1) on `bg` and on `surface`, in both
  palettes and both modes, and `fg` meets 7:1. The tests enforce it; a
  token change that breaks one fails CI.
- Primary colours are fills. Night's violet is 3.4:1 on its own dark
  ground, so text there uses `--ursa-link` (a lighter violet). Borealis's
  mint is 1.9:1 on white, so it is never text on a light page, and its
  buttons take navy text.
- Actor text meets 4.5:1 on `bg` and `surface`, and on the agent's tint;
  the dashed border and the fill's edge meet 3:1 on `bg`. Two hold only
  over Night (and the apps' black ground): Borealis's dark ground is a
  bright navy, where your violet on its panel is 3.8:1 and the dash on its
  ground 2.3:1. Dark mode's mint is a fill only behind dark text.
- Keywords stay in the text colour and gain weight, not colour.
- The halftone's colours are for the motif only, never text.

## Using it

The site and the shell are separate bun projects, so each takes this
package as a local dependency:

```json
"dependencies": { "ursa-design": "file:../ursa-design" }
```

Then:

```css
@import "ursa-design";             /* fonts, tokens and the beacon */
@import "ursa-design/tokens.css";  /* or the tokens alone */
```

```html
<a class="ursa-beacon" href="https://shell.ursagraph.dev">Shell</a>
<canvas id="sweep"></canvas>
<script type="module">
  import { drawHalftone } from "ursa-design/halftone.js";
  drawHalftone(document.getElementById("sweep"), { palette: "night" });
</script>
```

`fonts.css` points at `./fonts/*.woff2` relative to itself, so a bundler
(Astro, Vite) picks the files up, and a build that copies files (the shell's
`web/scripts/build.ts`) copies `fonts/` beside the stylesheet.

### Notes for the pages that adopt it

- **Starlight** reads `--sl-color-*`. Map them to the roles in the site's
  `docs.css` (for example `--sl-color-accent: var(--ursa-link)`), keeping
  Starlight's `:root` (dark) and `:root[data-theme="light"]` blocks.
- **The site deploys** on changes under `site/**` only
  (`site-deploy.yml`); once it depends on this package, add `ursa-design/**`
  to that workflow's paths, and to `docs.yml`'s.
- **The shell** (`web/`) copies `tokens.css`, `fonts.css` and `fonts/`
  into its `dist/` and draws its terminal in Geist Mono. Geist Mono has its
  own box-drawing glyphs on the same 600-unit advance, so the shell needs no
  box-drawing font of its own; its vertical stroke spans 1.31em, so a
  table's lines join at a line height of 1.3 or less (xterm's cell is fine;
  a docs code block at 1.6 is not).
- **The graph view** (`ursa-viz`) draws with its own `Theme` in Rust
  (`scene.rs`). Its background, node and selection colours should follow
  `--ursa-bg`, `--ursa-fg` and `--ursa-link`; its categorical palette is not
  part of this package yet.

## Files

| file | what |
|---|---|
| `src/tokens.js` | the source: palettes, roles, contrast floors, type, space, radius, motif stops |
| `tokens.css` | generated from it (`bun run build`); committed |
| `fonts.css`, `fonts/` | Geist and Geist Mono, variable, Latin, Latin Extended and box drawing (OFL 1.1) |
| `beacon.css` | the Shell beacon: a slow light crosses the item (a word, or an icon and a word) three times, then it stays lit. A mask, so the page must not set the item's colour |
| `src/halftone.js` | the halftone sweep on a canvas |
| `index.css` | fonts, tokens and beacon together |
| `preview.html`, `scripts/preview.js` | the specimen page |
| `tests/` | `bun test` |
