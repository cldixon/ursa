// The line editor's text handling: what is typed (text that may hold
// newlines: Shift+Enter, a paste, a statement from the history) and the
// cursor in it, what each key does to them, and the escape sequences that
// draw them after the prompt. No DOM and no terminal: the shell (shell.ts)
// writes what `drawInput` returns, and tests/shell-lib.test.ts runs the rest.
import { after, before, cellWidth, graphemes, place } from "./cells";

/** What is typed, and the cursor in it (an index into `text`). */
export type Edit = { text: string; cursor: number };

/** What a key asks for: an edit to draw, or something only the shell can do. */
export type KeyResult = { edit: Edit } | { action: "submit" | "cancel" | "clear" | "history-up" | "history-down" } | null;

export const lineStart = ({ text, cursor }: Edit) => text.lastIndexOf("\n", cursor - 1) + 1;
export const lineEnd = ({ text, cursor }: Edit) => (text.indexOf("\n", cursor) < 0 ? text.length : text.indexOf("\n", cursor));
/** The cursor's column in its line, in cells. */
export const column = (e: Edit) => cellWidth(e.text.slice(lineStart(e), e.cursor));
/** The index in the line of `text` starting at `start` that is nearest `col` cells in, not past it. */
export function atColumn(text: string, start: number, col: number): number {
  const end = text.indexOf("\n", start) < 0 ? text.length : text.indexOf("\n", start);
  let i = start;
  for (const g of graphemes(text.slice(start, end))) {
    if (cellWidth(text.slice(start, i + g.length)) > col) break;
    i += g.length;
  }
  return i;
}

/** `s` typed at the cursor. */
export const insert = ({ text, cursor }: Edit, s: string): Edit => ({ text: text.slice(0, cursor) + s + text.slice(cursor), cursor: cursor + s.length });

/** What the key (or paste) `data`, as xterm sends it, does to `e`. */
export function editKey(e: Edit, data: string): KeyResult {
  const { text, cursor } = e;
  // A paste arrives in one piece: its lines stay in the input, to run with Enter.
  if (data.length > 1 && !data.startsWith("\x1b")) return { edit: insert(e, data.replace(/\r\n?/g, "\n")) };
  switch (data) {
    case "\r":
      return { action: "submit" };
    case "\n": // Shift+Enter
      return { edit: insert(e, "\n") };
    case "\x7f": // Backspace
    case "\b": {
      if (cursor <= 0) return null;
      const start = before(text, cursor);
      return { edit: { text: text.slice(0, start) + text.slice(cursor), cursor: start } };
    }
    case "\x1b[3~": // Delete
      if (cursor >= text.length) return null;
      return { edit: { text: text.slice(0, cursor) + text.slice(after(text, cursor)), cursor } };
    case "\x1b[D": // Left
    case "\x02":
      return { edit: { text, cursor: before(text, cursor) } };
    case "\x1b[C": // Right
    case "\x06":
      return { edit: { text, cursor: after(text, cursor) } };
    case "\x1b[H": // Home
    case "\x01": // Ctrl+A
      return { edit: { text, cursor: lineStart(e) } };
    case "\x1b[F": // End
    case "\x05": // Ctrl+E
      return { edit: { text, cursor: lineEnd(e) } };
    case "\x0b": // Ctrl+K: delete to the end of the line
      return { edit: { text: text.slice(0, cursor) + text.slice(lineEnd(e)), cursor } };
    case "\x15": {
      // Ctrl+U: delete to the start of the line
      const start = lineStart(e);
      return { edit: { text: text.slice(0, start) + text.slice(cursor), cursor: start } };
    }
    case "\x17": {
      // Ctrl+W: delete the word before the cursor
      const kept = text.slice(0, cursor).replace(/\S+\s*$/, "");
      return { edit: { text: kept + text.slice(cursor), cursor: kept.length } };
    }
    case "\x1b[A": // Up: the line above, or the history
      if (lineStart(e) === 0) return { action: "history-up" };
      return { edit: { text, cursor: atColumn(text, text.lastIndexOf("\n", lineStart(e) - 2) + 1, column(e)) } };
    case "\x1b[B": // Down: the line below, or the history
      if (lineEnd(e) === text.length) return { action: "history-down" };
      return { edit: { text, cursor: atColumn(text, lineEnd(e) + 1, column(e)) } };
    case "\x03": // Ctrl+C: drop what is typed
      return { action: "cancel" };
    case "\x0c": // Ctrl+L
      return { action: "clear" };
    case "\t":
      return { edit: insert(e, "  ") };
    default:
      if (data >= " " && !data.startsWith("\x1b")) return { edit: insert(e, data) };
      return null;
  }
}

/**
 * Where each line of what is typed goes on screen, after its prompt: the row
 * its last character is on (from the row the line starts on), whether it
 * fills that row exactly (the terminal waits to wrap), and the cursor's row
 * and column if `at` (an index in the line) is where it is.
 */
export function layout(lead: string, line: string, at: number, cols: number) {
  let pos = place(lead, { x: 0, y: 0, p: 0 }, cols);
  let target: { row: number; col: number } | null = null;
  let i = 0;
  for (const g of graphemes(line)) {
    if (i === at) {
      // Where the character's first cell goes: on the next row if it doesn't fit.
      const next = place(String.fromCodePoint(g.codePointAt(0)!), pos, cols);
      target = next.y > pos.y ? { row: next.y, col: 0 } : { row: pos.y, col: pos.x };
    }
    pos = place(g, pos, cols);
    i += g.length;
  }
  if (at === line.length) target = pos.x >= cols ? { row: pos.y + 1, col: 0 } : { row: pos.y, col: pos.x };
  return { last: pos.y, full: pos.x >= cols, target };
}

export type Input = {
  /** What is typed, and the cursor. */
  text: string;
  cursor: number;
  /** The prompt, and the escapes that colour it ([before, after]). */
  prompt: string;
  promptColor: [string, string];
  /** The lines of `text` as they are drawn (coloured, or as typed). */
  colors: string[];
  cols: number;
  /** How many rows the cursor is below where the drawn input starts. */
  cursorRow: number;
};

/**
 * What to write to draw the prompt and what is typed afresh, and put the
 * cursor where it is; and the row the cursor is then on, below where the input
 * starts. `final` draws it for the scrollback: the cursor is left after the
 * last character.
 */
export function drawInput({ text, cursor, prompt, promptColor, colors, cols, cursorRow }: Input, final = false): { out: string; cursorRow: number } {
  const lines = text.split("\n");
  const pad = " ".repeat(cellWidth(prompt));
  let out = "\r" + (cursorRow > 0 ? `\x1b[${cursorRow}A` : "") + "\x1b[J";
  let row = 0; // the row this line starts on
  let end = 0; // the row the cursor is on once all is written
  let offset = 0;
  let target = { row: 0, col: 0 };
  lines.forEach((line, i) => {
    if (i > 0) out += "\r\n";
    out += (i === 0 ? `${promptColor[0]}${prompt}${promptColor[1]}` : pad) + (colors[i] ?? line);
    const at = cursor >= offset && cursor <= offset + line.length ? cursor - offset : -1;
    const placed = layout(i === 0 ? prompt : pad, line, at, cols);
    if (placed.target) target = { row: row + placed.target.row, col: placed.target.col };
    end = row + placed.last;
    // The last line, if it fills its last row exactly, leaves the cursor
    // waiting to wrap: wrap it now, so the cursor can go to the row below.
    // A line before it needs nothing: its newline goes to the next row.
    if (placed.full && i === lines.length - 1 && !final) {
      out += " \r";
      end++;
    }
    row = end + 1;
    offset += line.length + 1;
  });
  if (final) return { out, cursorRow: 0 };
  const up = end - target.row;
  out += (up > 0 ? `\x1b[${up}A` : "") + "\r" + (target.col > 0 ? `\x1b[${target.col}C` : "");
  return { out, cursorRow: target.row };
}

/** What takes the drawn input off the screen. */
export const eraseInput = (cursorRow: number) => "\r" + (cursorRow > 0 ? `\x1b[${cursorRow}A` : "") + "\x1b[J";
