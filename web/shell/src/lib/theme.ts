// The theme: light or dark, the one picked (remembered here) or else dark,
// which index.html sets; theme.js sets the picked one before the first paint.
//
// The terminal's colours: the design system's code tokens (--ursa-code-*,
// tokens.css), read from the page as the theme is now, so the terminal
// follows data-theme with the rest of the page. The ANSI colours the shell
// uses (ursa-shell/src/highlight.rs and table.rs) map onto them: 256-colour
// 208 for the prompt, yellow strings, blue dot-commands (bold, so xterm draws
// them in bright blue: both are set), bright black for comments, types and
// nulls, and red errors. The colours it never sends take the nearest role.

export function currentTheme(): "light" | "dark" {
  const set = document.documentElement.dataset.theme;
  if (set === "light" || set === "dark") return set;
  return matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

/** Switch between light and dark, and remember the choice. The graph pane follows data-theme itself. */
export function toggleTheme(): void {
  const next = currentTheme() === "dark" ? "light" : "dark";
  document.documentElement.dataset.theme = next;
  try {
    localStorage.setItem("ursa-theme", next);
  } catch {}
}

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
