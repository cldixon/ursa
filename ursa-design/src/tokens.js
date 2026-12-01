// Ursa's design tokens: the one source. `bun run build` writes tokens.css
// from this file, and the tests check that tokens.css is current and that
// every role meets its contrast floor in every palette and mode.
//
// Two independent axes:
//   palette  `data-palette` on <html>: "night" (the default) or "borealis".
//   mode     `data-theme` on <html>: "light" or "dark", as the site, Starlight
//            and the shell already use it; with no attribute, the system's
//            prefers-color-scheme decides.
// A component names roles (--ursa-bg, --ursa-primary, ...) and nothing else,
// so it works in every palette and mode without knowing which it is in.

/** The two palettes. Both have exactly the same slots. */
export const palettes = {
  // Purple, for the night sky the constellations sit in.
  night: {
    page: "#FFFFFF",
    tile: "#F5F3FF",
    rule: "#E7E4F0",
    ink: "#120E1F",
    muted: "#5B566B",
    ground: "#160F2E",
    panel: "#2A2340",
    onGround: "#F5F3FF",
    onGroundMuted: "#A39DBF",
    // Fills: buttons, the focus ring, selection.
    primary: "#6A4CF0",
    onPrimary: "#FFFFFF",
    // Text: links, the ursa> prompt.
    link: "#6A4CF0",
    linkOnGround: "#9B85FF",
    // Strings, highlights.
    accent: "#6A4CF0",
    accentOnGround: "#C9B8FF",
  },
  // The northern lights, by way of the Alaska Airlines livery.
  borealis: {
    page: "#FFFFFF",
    tile: "#F1F6FA",
    rule: "#DCE6EE",
    ink: "#061A3A",
    muted: "#4D6178",
    ground: "#062A66",
    panel: "#0F3A7A",
    onGround: "#F4F8FB",
    onGroundMuted: "#9FB3C8",
    primary: "#34D6A6",
    onPrimary: "#062A66",
    link: "#1450B4",
    linkOnGround: "#34D6A6",
    accent: "#1450B4",
    accentOnGround: "#7FC4F2",
  },
};

/** Shared by both palettes. */
export const shared = {
  error: "#C0262D",
  errorOnGround: "#FF8A80",
};

/**
 * The halftone sweep's colour stops, darkest first, per palette. These are
 * for the motif only and are never text.
 */
export const motif = {
  night: ["#3A2A7A", "#7C5CFF", "#C9B8FF"],
  borealis: ["#1450B4", "#3B9BE0", "#34D6A6"],
};

/**
 * Roles: what components use. Each maps to a palette slot (or a shared
 * colour) in light mode and in dark mode. Dark mode puts the page on the
 * palette's ground.
 */
export const roles = {
  //            light                dark
  bg: ["page", "ground"],
  surface: ["tile", "panel"],
  rule: ["rule", "panel"],
  fg: ["ink", "onGround"],
  muted: ["muted", "onGroundMuted"],
  primary: ["primary", "primary"],
  "on-primary": ["onPrimary", "onPrimary"],
  link: ["link", "linkOnGround"],
  accent: ["accent", "accentOnGround"],
  error: ["shared.error", "shared.errorOnGround"],
};

/**
 * Code and the shell, as roles of roles: the prompt and dot-commands in the
 * link colour, strings in the accent, comments muted, keywords in the text
 * colour (bold, by the component), errors in red.
 */
export const codeRoles = {
  "code-bg": "surface",
  "code-fg": "fg",
  "code-prompt": "link",
  "code-keyword": "fg",
  "code-string": "accent",
  "code-comment": "muted",
  "code-command": "link",
  "code-error": "error",
};

/** The contrast each role needs against the page it sits on (WCAG AA). */
export const contrastFloors = [
  // [foreground role, background role, minimum ratio]
  ["fg", "bg", 7],
  ["muted", "bg", 4.5],
  ["link", "bg", 4.5],
  ["accent", "bg", 4.5],
  ["error", "bg", 4.5],
  ["fg", "surface", 4.5],
  ["muted", "surface", 4.5],
  ["link", "surface", 4.5],
  ["accent", "surface", 4.5],
  ["on-primary", "primary", 4.5],
];

export const type = {
  sans: '"Geist", ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif',
  mono: '"Geist Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
  // name: [size, line height, tracking, weight]
  scale: {
    display: ["4.5rem", "1", "-0.045em", 600],
    h1: ["2.75rem", "1.1", "-0.035em", 600],
    h2: ["1.75rem", "1.2", "-0.025em", 600],
    h3: ["1.25rem", "1.4", "-0.01em", 500],
    body: ["1rem", "1.6", "0", 400],
    small: ["0.875rem", "1.45", "0", 400],
    label: ["0.75rem", "1.4", "0.06em", 500],
    code: ["0.875rem", "1.6", "0", 400],
  },
};

export const space = { 1: "4px", 2: "8px", 3: "12px", 4: "16px", 6: "24px", 8: "32px", 12: "48px", 16: "64px", 24: "96px" };

export const radius = { sm: "8px", md: "12px", lg: "20px", full: "999px" };
