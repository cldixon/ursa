<script lang="ts">
  // The terminal: xterm.js, in the room this element gives it, with the
  // page's cell widths (lib/cells.ts). The shell (lib/shell.ts) does the rest:
  // the line editor, the keys, the size.
  import { FitAddon } from "@xterm/addon-fit";
  import { Terminal } from "@xterm/xterm";
  import { onMount } from "svelte";
  import { charProperties, wcwidth } from "./lib/cells";
  import { xtermTheme } from "./lib/theme";
  import { attachTouchScroll } from "./lib/touch-scroll";

  let { onready }: { onready: (term: Terminal, fit: FitAddon) => void } = $props();
  let element: HTMLElement;

  onMount(() => {
    let term: Terminal | undefined;
    let detachTouch: (() => void) | undefined;
    (async () => {
      // xterm measures the font when it opens: have it loaded first. Its DOM
      // renderer draws the text with the browser's own text rendering (and
      // selection). The font is Geist Mono (fonts.css), variable, one file
      // for every weight; box drawing is in a subset of its own, whose
      // strokes span 1.31em, so a table's lines join in xterm's cell.
      //
      // The bold face (the prompt, keywords, commands), the italic (comments)
      // and the box drawing too: the DOM renderer measures each character's
      // width once per face and keeps it, to space it to its cell. A face
      // still loading when its first text is drawn (the bold prompt) is
      // measured in a fallback font, and those widths stay after it loads:
      // the characters measured then are spaced apart from the rest, each in
      // a span of its own, misaligned.
      await Promise.all([
        document.fonts.load('14px "Geist Mono"'),
        document.fonts.load('bold 14px "Geist Mono"'),
        document.fonts.load('italic 14px "Geist Mono"'),
        document.fonts.load('14px "Geist Mono"', "\u2502"),
      ]).catch(() => {});
      term = new Terminal({
        fontFamily: '"Geist Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
        fontSize: 14,
        lineHeight: 1,
        theme: xtermTheme(),
        convertEol: true,
        cursorBlink: true,
        scrollback: 10_000,
        allowProposedApi: true, // term.unicode.register
      });
      const fit = new FitAddon();
      term.loadAddon(fit);
      term.unicode.register({ version: "ursa", wcwidth, charProperties });
      term.unicode.activeVersion = "ursa";
      term.open(element);
      fit.fit();
      // xterm.js 6 scrolls by the wheel only: a finger's drag scrolls here.
      const opened = term;
      const rows = () => element.querySelector<HTMLElement>(".xterm-rows");
      detachTouch = attachTouchScroll(
        element,
        () => (rows()?.clientHeight ?? 0) / opened.rows || 17,
        (lines) => opened.scrollLines(lines),
      );
      onready(term, fit);
    })();
    return () => {
      detachTouch?.();
      term?.dispose();
    };
  });
</script>

<main bind:this={element} id="terminal" class="terminal" aria-label="Ursa shell"></main>
