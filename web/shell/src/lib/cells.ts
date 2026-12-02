// How many cells a character takes, for xterm (which draws it) and for the
// line editor (which puts the cursor): the same function, so they agree.
// xterm's own table is Unicode 6, where emoji take one cell. Here CJK and
// emoji take two, combining marks none, and an emoji sequence (ZWJ, skin
// tone, flag, variation selector) is joined into one cluster of two cells.
// No DOM: tests/shell-lib.test.ts runs it.

const WIDE = [
  [0x1100, 0x115f], [0x231a, 0x231b], [0x2329, 0x232a], [0x2e80, 0x303e], [0x3041, 0x33ff], [0x3400, 0x4dbf],
  [0x4e00, 0x9fff], [0xa000, 0xa4cf], [0xa960, 0xa97f], [0xac00, 0xd7a3], [0xf900, 0xfaff], [0xfe10, 0xfe19],
  [0xfe30, 0xfe6f], [0xff00, 0xff60], [0xffe0, 0xffe6], [0x16fe0, 0x18d8f], [0x1aff0, 0x1b2ff], [0x1f200, 0x1f2ff],
  [0x20000, 0x2fffd], [0x30000, 0x3fffd],
];
const ZERO_WIDTH = /^[\p{Mn}\p{Me}\p{Cf}]$/u;
const EMOJI = /^\p{Emoji_Presentation}$/u;
const PICTOGRAPHIC = /^\p{Extended_Pictographic}$/u;
// A character's class: its width (the low 2 bits) and what it joins.
const JOINS = 4, PICT = 8, RI = 16, ZWJ = 32, MODIFIER = 64, VS16 = 128;
const classes = new Map<number, number>();
function charClass(cp: number): number {
  let c = classes.get(cp);
  if (c !== undefined) return c;
  const ch = String.fromCodePoint(cp);
  if (cp >= 0x1f3fb && cp <= 0x1f3ff) c = 2 | MODIFIER;
  else if (cp >= 0x1f1e6 && cp <= 0x1f1ff) c = 2 | RI;
  else if (ZERO_WIDTH.test(ch) || (cp >= 0x1160 && cp <= 0x11ff) || (cp >= 0xd7b0 && cp <= 0xd7ff)) c = JOINS | (cp === 0x200d ? ZWJ : 0) | (cp === 0xfe0f ? VS16 : 0);
  else c = (EMOJI.test(ch) || WIDE.some(([a, b]) => cp >= a && cp <= b) ? 2 : 1) | (PICTOGRAPHIC.test(ch) ? PICT : 0);
  classes.set(cp, c);
  return c;
}
// What follows a character: an emoji (a ZWJ, skin tone or VS16 joins it), a
// ZWJ after an emoji (the next emoji joins it), or one regional indicator
// (the next one makes a flag).
const AFTER_EMOJI = 1, AFTER_ZWJ = 2, AFTER_RI = 3;
const props = (state: number, width: number, join: boolean) => (state << 3) | (width << 1) | (join ? 1 : 0);
const propsWidth = (p: number) => (p >> 1) & 3;
/** xterm's charProperties: `cp`'s width, and whether it joins the cell before. */
export function charProperties(cp: number, preceding: number): number {
  if (cp < 0x300) return props(0, cp < 32 || (cp >= 0x7f && cp < 0xa0) ? 0 : 1, false);
  const c = charClass(cp);
  const state = preceding >>> 3;
  const before = propsWidth(preceding);
  if (before > 0) {
    if (c & RI && state === AFTER_RI) return props(0, 2, true);
    if (c & PICT && state === AFTER_ZWJ) return props(AFTER_EMOJI, Math.max(before, c & 3), true);
    if (c & MODIFIER && state === AFTER_EMOJI) return props(AFTER_EMOJI, 2, true);
    if (c & JOINS) {
      const next = state === AFTER_EMOJI ? (c & ZWJ ? AFTER_ZWJ : AFTER_EMOJI) : 0;
      return props(next, c & VS16 ? 2 : before, true);
    }
  }
  // A mark with nothing to join takes a cell of its own, as xterm draws it.
  return props(c & RI ? AFTER_RI : c & (PICT | MODIFIER) ? AFTER_EMOJI : 0, c & 3 || 1, false);
}
export const wcwidth = (cp: number) => (cp < 0x300 ? propsWidth(charProperties(cp, 0)) : charClass(cp) & 3);

/** A place on screen: column `x`, row `y`, and the last character's properties `p`. */
export type Place = { x: number; y: number; p: number };

/**
 * Where `s` leaves the cursor, written from column `x` of row `y` as xterm
 * writes it: a character that doesn't fit wraps to the next row (a wide one
 * leaves the last cell empty), and `x` may be `cols`, waiting to wrap.
 */
export function place(s: string, { x, y, p }: Place, cols: number): Place {
  for (const ch of s) {
    const f = charProperties(ch.codePointAt(0)!, p);
    const width = propsWidth(f);
    const joined = f & 1 ? propsWidth(p) : 0;
    p = f;
    if (x + width - joined > cols) {
      x = joined;
      y++;
    }
    x += x && f & 1 ? width - joined : width;
  }
  return { x, y, p };
}
export const cellWidth = (s: string) => place(s, { x: 0, y: 0, p: 0 }, Infinity).x;

// Characters as a person sees them (an emoji with its skin tone, a flag, a
// letter and its accent): the cursor moves over them, and deletes them, whole.
const segmenter = typeof Intl.Segmenter === "function" ? new Intl.Segmenter(undefined, { granularity: "grapheme" }) : null;
export const graphemes = (s: string): string[] => (segmenter ? Array.from(segmenter.segment(s), (g) => g.segment) : Array.from(s));
/** The start of the character before index `i` of `s`. */
export function before(s: string, i: number): number {
  if (i <= 0) return 0;
  if (segmenter) return segmenter.segment(s).containing(i - 1)!.index;
  return i - (i >= 2 && /[\udc00-\udfff]/.test(s[i - 1]) && /[\ud800-\udbff]/.test(s[i - 2]) ? 2 : 1);
}
/** The end of the character at index `i` of `s`. */
export function after(s: string, i: number): number {
  if (i >= s.length) return s.length;
  if (segmenter) {
    const g = segmenter.segment(s).containing(i)!;
    return g.index + g.segment.length;
  }
  return i + (s.codePointAt(i)! > 0xffff ? 2 : 1);
}
