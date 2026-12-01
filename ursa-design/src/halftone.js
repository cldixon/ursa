// The halftone sweep: dots on a staggered grid, sized by a few bands that
// rise to the right, after the borealis livery. Deterministic: the same
// size and options draw the same pixels. No dependencies; runs in any page.
//
//   import { drawHalftone } from "ursa-design/halftone.js";
//   drawHalftone(canvas, { palette: "night" });
import { motif } from "./tokens.js";

const hex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));

function ramp(stops, t) {
  const x = Math.min(Math.max(t, 0), 1) * (stops.length - 1);
  const i = Math.min(Math.floor(x), stops.length - 2);
  const f = x - i;
  return stops[i].map((v, k) => Math.round(v * (1 - f) + stops[i + 1][k] * f));
}

/** The bands' strength, 0 to 1, at (u, v) in [0, 1]. */
export function bandStrength(u, v, { clearLeft = 0.46, clearTop = 0.12 } = {}) {
  let s = 0;
  const bands = [
    [1.0, 0.2, 1.0],
    [0.78, 0.14, 0.85],
    [0.58, 0.1, 0.7],
  ];
  bands.forEach(([off, width, amp], k) => {
    const centre = off - 0.7 * u ** 1.5 + 0.04 * Math.sin(4 * u + k);
    const d = Math.abs(v - centre) / width;
    s = Math.max(s, amp * Math.max(0, 1 - d) ** 1.4);
  });
  // Keep a text column on the left and a bar along the top clear.
  const left = Math.min(1, Math.max(0, (u - clearLeft) / 0.24)) ** 1.3;
  const top = Math.min(1, Math.max(0, (v - clearTop) / 0.1));
  return s * left * top;
}

/**
 * Draw the sweep on a canvas, at its CSS size times the device pixel ratio.
 * Options: palette ("night" | "borealis"), or stops (hex colours, darkest
 * first); pitch (CSS px between dots, default 7); clearLeft and clearTop
 * (fractions of the canvas kept free of dots); background (a hex colour, or
 * none for a transparent canvas).
 */
export function drawHalftone(canvas, options = {}) {
  const { palette = "night", pitch = 7, background = null, clearLeft, clearTop } = options;
  const stops = (options.stops ?? motif[palette]).map(hex);
  const dpr = globalThis.devicePixelRatio || 1;
  const w = Math.round((canvas.clientWidth || canvas.width) * dpr);
  const h = Math.round((canvas.clientHeight || canvas.height) * dpr);
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (background) {
    ctx.fillStyle = background;
    ctx.fillRect(0, 0, w, h);
  } else {
    ctx.clearRect(0, 0, w, h);
  }
  const step = pitch * dpr;
  for (let row = 0, y = 0; y <= h + step; row++, y += step) {
    for (let x0 = 0; x0 <= w + step; x0 += step) {
      const x = x0 + (row % 2 ? step / 2 : 0);
      const s = bandStrength(x / w, y / h, { clearLeft, clearTop });
      if (s < 0.04) continue;
      const [r, g, b] = ramp(stops, 0.15 + 0.85 * (x / w) * (0.6 + 0.4 * (1 - y / h)));
      ctx.fillStyle = `rgb(${r} ${g} ${b})`;
      ctx.beginPath();
      ctx.arc(x, y, (step / 2) * s ** 0.8, 0, Math.PI * 2);
      ctx.fill();
    }
  }
}
