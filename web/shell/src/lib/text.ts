// Text the shell writes to the terminal: commands broken to fit it, words
// wrapped, control characters made visible. No DOM.

// Control characters, which a terminal would act on (ESC starts a sequence
// that can move the cursor, clear the screen or hide text), and invisible
// format characters, as the shell's `.print` writes them: \u{1b}, \r. Lines
// and tabs stay.
const CONTROL = /[\x00-\x08\x0b-\x1f\x7f-\x9f\u061c\u180e\u200b\u200e\u200f\u2028-\u202e\u2060-\u2064\u2066-\u206f\ufeff\ufff9-\ufffb]/g;
export const visible = (s: string) => s.replace(CONTROL, (c) => (c === "\r" ? "\\r" : `\\u{${c.codePointAt(0)!.toString(16)}}`));

/**
 * The lines of `sql`, those wider than `width` broken at spaces, so that a
 * narrow terminal doesn't wrap them mid-word. A space in a quoted string or
 * after `--` is no place to break; a broken comment carries on as a comment.
 * A break goes on the next line, indented two more than its own; a line
 * indented too far to break loses its indent first.
 */
export function fitLines(sql: string, width: number): string[] {
  const out: string[] = [];
  for (const line of sql.split("\n")) {
    // A dot-command is one line: broken, its rest would run as a command of
    // its own (.graph karate SIZE BY pagerank / COLOR BY club).
    if (line.trimStart().startsWith(".")) {
      out.push(line);
      continue;
    }
    const indent = line.match(/^\s*/)![0];
    const comment = line.trimStart().startsWith("--");
    let pad = indent + (comment ? "-- " : "  ");
    let rest = line;
    let from = indent.length; // breaks come after this, so each line holds something
    while (rest.length > width) {
      let at = -1;
      let quote = "";
      for (let i = 0; i <= width && i < rest.length; i++) {
        const c = rest[i];
        if (quote) {
          if (c === quote) quote = "";
        } else if (!comment && (c === "'" || c === '"')) {
          quote = c;
        } else if (!comment && c === "-" && rest[i + 1] === "-") {
          break;
        } else if (c === " " && i > from && rest[i - 1] !== " ") {
          at = i;
        }
      }
      if (at < 0) {
        if (rest.length - rest.trimStart().length <= 2) break;
        rest = "  " + rest.trimStart();
        pad = comment ? "  -- " : "    ";
        from = 2;
        continue;
      }
      out.push(rest.slice(0, at));
      rest = pad + rest.slice(at).trimStart();
      from = pad.length;
    }
    out.push(rest);
  }
  return out;
}

/** `text`'s words in lines no wider than `width` (a longer word gets a line of its own). */
export function wrapWords(text: string, width: number): string[] {
  const lines: string[] = [];
  for (const word of text.split(" ")) {
    const last = lines.length - 1;
    if (last >= 0 && lines[last].length + 1 + word.length <= width) lines[last] += ` ${word}`;
    else lines.push(word);
  }
  return lines;
}

export function formatBytes(n: number): string {
  return n < 1024 ? `${n} B` : n < 1024 ** 2 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1024 ** 2).toFixed(1)} MB`;
}
