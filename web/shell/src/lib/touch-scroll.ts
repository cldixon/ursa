// Scrolling the terminal with a finger. xterm.js 6 scrolls its own element
// (not the browser's overflow) and listens to the wheel only, so on a phone a
// drag did nothing and the scrollback could not be reached. This turns a
// vertical drag into lines scrolled, and a flick into a glide that slows down.
//
// `dragScroller` is the arithmetic, with no DOM in it (tests/shell-lib.test.ts);
// `attachTouchScroll` wires it to an element's touch events.

/** Pixels dragged before a touch counts as a scroll, not a tap. */
const SLOP = 6;
/** How much of its speed a glide keeps each millisecond. */
const FRICTION = 0.997;
/** A glide ends under this speed, in pixels a millisecond. */
const REST = 0.02;

export type DragScroller = {
  /** A finger went down at `y`, at time `t` (ms). Stops a glide. */
  start(y: number, t: number): void;
  /** The finger is at `y`: the lines to scroll by now (negative is up, into the history). */
  move(y: number, t: number): number;
  /** The finger lifted: the speed to glide on at, in pixels a millisecond (0 for none). */
  end(): number;
  /** A glide's next step, `dt` ms later: the lines to scroll by, and whether it goes on. */
  glide(dt: number): { lines: number; moving: boolean };
  /** True once the touch has moved far enough to be a scroll. */
  dragging(): boolean;
};

/** A scroller for rows `cell()` pixels high. */
export function dragScroller(cell: () => number): DragScroller {
  let lastY = 0;
  let lastT = 0;
  let travelled = 0;
  // Pixels owed that are not yet a whole line.
  let owed = 0;
  let speed = 0;
  let active = false;

  /** Whole lines out of the pixels owed; the rest stays owed. */
  const take = () => {
    const height = Math.max(1, cell());
    const lines = Math.trunc(owed / height);
    owed -= lines * height;
    return lines;
  };

  return {
    start(y, t) {
      lastY = y;
      lastT = t;
      travelled = 0;
      owed = 0;
      speed = 0;
      active = false;
    },
    move(y, t) {
      // A finger moving down shows earlier lines: the buffer scrolls up.
      const dy = lastY - y;
      const dt = Math.max(1, t - lastT);
      lastY = y;
      lastT = t;
      travelled += Math.abs(dy);
      if (!active) {
        if (travelled < SLOP) return 0;
        active = true;
      }
      // Smoothed, so one late event does not set the glide's speed.
      speed = 0.7 * (dy / dt) + 0.3 * speed;
      owed += dy;
      return take();
    },
    end() {
      const out = active && Math.abs(speed) > 0.1 ? speed : 0;
      speed = out;
      return out;
    },
    glide(dt) {
      owed += speed * dt;
      speed *= FRICTION ** dt;
      const moving = Math.abs(speed) > REST;
      if (!moving) speed = 0;
      return { lines: take(), moving };
    },
    dragging: () => active,
  };
}

/**
 * Scrolls by touch: a one-finger vertical drag on `element` calls
 * `scroll(lines)`, and a flick glides. A tap is left alone, so it still gives
 * the terminal the focus (and the keyboard). Returns what removes the listeners.
 */
export function attachTouchScroll(element: HTMLElement, cell: () => number, scroll: (lines: number) => void): () => void {
  const scroller = dragScroller(cell);
  let frame = 0;

  const stop = () => {
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
  };
  const onStart = (e: TouchEvent) => {
    stop();
    if (e.touches.length === 1) scroller.start(e.touches[0].clientY, e.timeStamp);
  };
  const onMove = (e: TouchEvent) => {
    if (e.touches.length !== 1) return;
    const lines = scroller.move(e.touches[0].clientY, e.timeStamp);
    // The drag is the terminal's: the page must not pan or bounce with it.
    if (scroller.dragging() && e.cancelable) e.preventDefault();
    if (lines) scroll(lines);
  };
  const onEnd = () => {
    if (!scroller.end()) return;
    let last = performance.now();
    const step = (now: number) => {
      const { lines, moving } = scroller.glide(now - last);
      last = now;
      if (lines) scroll(lines);
      frame = moving ? requestAnimationFrame(step) : 0;
    };
    frame = requestAnimationFrame(step);
  };

  element.addEventListener("touchstart", onStart, { passive: true });
  element.addEventListener("touchmove", onMove, { passive: false });
  element.addEventListener("touchend", onEnd);
  element.addEventListener("touchcancel", onEnd);
  return () => {
    stop();
    element.removeEventListener("touchstart", onStart);
    element.removeEventListener("touchmove", onMove);
    element.removeEventListener("touchend", onEnd);
    element.removeEventListener("touchcancel", onEnd);
  };
}
