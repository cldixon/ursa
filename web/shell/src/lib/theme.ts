// The shell is dark only: index.html says data-theme="dark", and nothing
// changes it (no toggle, no saved choice, not the system's).
//
// The terminal's colours: the design system's code tokens (--ursa-code-*,
// tokens.css), read from the page, so the terminal matches the rest of the
// page. The ANSI colours the shell
// uses (ursa-shell/src/highlight.rs and table.rs) map onto them: 256-colour
// 208 for the prompt, yellow strings, blue dot-commands (bold, so xterm draws
// them in bright blue: both are set), bright black for comments, types and
// nulls, and red errors. The colours it never sends take the nearest role.

/** A CSS colour as #rrggbb, by the browser's own parsing. */
let ctx: CanvasRenderingContext2D | null = null;
function toHex(color: string): string {
  ctx ??= document.createElement("canvas").getContext("2d")!;
  ctx.fillStyle = "#000";
  ctx.fillStyle = color;
  return ctx.fillStyle as string; // #rrggbb for an opaque colour
}

/** xterm.js's theme, from the page's tokens as they are now. */
export function xtermTheme() {
  const css = getComputedStyle(document.documentElement);
  const token = (name: string) => toHex(css.getPropertyValue(`--ursa-${name}`).trim());
  const bg = token("bg");
  const fg = token("code-fg");
  const prompt = token("code-prompt");
  const string = token("code-string");
  const command = token("code-command");
  const muted = token("code-comment");
  const error = token("code-error");
  const accent = token("accent");
  // 256-colour 208 (the prompt's) is extendedAnsi[208 - 16].
  const extendedAnsi: string[] = [];
  extendedAnsi[208 - 16] = prompt;
  return {
    background: bg, foreground: fg, cursor: fg, cursorAccent: bg,
    selectionBackground: `${prompt}40`, selectionInactiveBackground: `${prompt}26`,
    black: fg, red: error, green: accent, yellow: string, blue: command,
    magenta: accent, cyan: accent, white: muted,
    brightBlack: muted, brightRed: error, brightGreen: accent, brightYellow: string,
    brightBlue: command, brightMagenta: accent, brightCyan: accent, brightWhite: fg,
    scrollbarSliderBackground: `${fg}26`, scrollbarSliderHoverBackground: `${fg}4d`, scrollbarSliderActiveBackground: `${fg}66`,
    extendedAnsi,
  };
}
