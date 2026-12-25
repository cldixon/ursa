// The Ursa Web Shell: the `ursa` shell itself, in a terminal on the page.
//
// The shell (dot-commands, SQL, tables) is the CLI's, compiled to WebAssembly
// and running in a Web Worker (engine-worker.js), or `ursa serve`'s native
// session. This is the terminal around it, as a real terminal is around the
// CLI: xterm.js draws the screen (Terminal.svelte), and the line editor here
// sends the shell each typed line and writes back what it printed. It adds
// what only a page can do: examples, Share, Upload, downloads, the Graph view
// (graph-pane.js) and the page's own dot-commands. The bar (Bar.svelte) calls
// the functions `createShell` returns.
import type { FitAddon } from "@xterm/addon-fit";
import type { IMarker, Terminal } from "@xterm/xterm";
import { DATASETS, EXAMPLES, findDataset, findExample } from "/examples.js";
import { createPane } from "/graph-pane.js";
import { HELP_FIRST, HIDDEN_COMMANDS, HOST_COMMANDS, LOOKS, SHORTCUTS } from "./commands";
import { engine, engineStarted, startEngine } from "./engine";
import { History } from "./history";
import { drawInput, editKey, eraseInput, insert as inserted } from "./line-editor";
import { decodeCommands, encodeCommands } from "./share-link";
import { fitLines, formatBytes, visible, wrapWords } from "./text";
import { nextQuestion, pick, questionList, refill, withData, type UseCase } from "./usecases";

/** A sample graph: what an example sets up first, quietly, and the line shown instead. */
export type Dataset = { id: string; title: string; example: string; loaded: string; setup: string[] };
/** An item of the Examples menu: its dataset's setup, then its commands, shown as typed. Or a use case, whose first query they are. */
export type Example = { id: string; title: string; note: string; group?: string; dataset?: string; commands: string[]; usecase?: UseCase };

/** The most edges the graph view draws on a phone: ursa.graph_max_edges there (5,000,000 elsewhere, the engine's default). */
const PHONE_MAX_EDGES = 500_000;

/**
 * Whether this is a phone, for the graph view's edge cap (#502; the test
 * the design gives #448): the device reports a coarse pointer and at most
 * 4 GB of memory. A browser that does not say how much memory it has
 * (Safari, Firefox) is taken to have no more: a touch-first device there is
 * a phone or a tablet.
 */
function onPhone(): boolean {
  return matchMedia("(pointer: coarse)").matches && ((navigator as any).deviceMemory ?? 4) <= 4;
}

const EXTENSIONS: Record<string, string> = { csv: "csv", parquet: "parquet", json: "json", arrow: "arrows" };
const MIME: Record<string, string> = { csv: "text/csv", parquet: "application/vnd.apache.parquet", json: "application/json", arrow: "application/vnd.apache.arrow.stream" };

export type Shell = ReturnType<typeof createShell>;

export function createShell({
  term,
  fit,
  workspace,
  pickFiles,
}: {
  /** xterm.js, opened in the terminal's element with the page's cell widths. */
  term: Terminal;
  fit: FitAddon;
  /** Where the Graph view goes, beside the terminal. */
  workspace: HTMLElement;
  /** Open the file picker (Upload, `.files add`). */
  pickFiles: () => void;
}) {
  /** Tables fit the terminal, a column kept free. */
  function sendWidth() {
    engine("width", { columns: Math.max(20, term.cols - 1) });
  }
  new ResizeObserver(() => {
    const size = `${term.cols}x${term.rows}`;
    fit.fit();
    sendWidth();
    // The terminal rewraps what is on screen: draw what is typed afresh.
    if (!busy && `${term.cols}x${term.rows}` !== size) redrawInput();
  }).observe(term.element!.parentElement!);

  term.attachCustomKeyEventHandler((e) => {
    // Tab and Shift+Tab move the focus on, as anywhere on a page (there is no
    // completion for them to do), so the keyboard can leave the terminal.
    if (e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) return false;
    // Esc clears the Graph view's selection, or else closes the view, the
    // terminal keeping the focus.
    if (e.key === "Escape" && graphOpen()) {
      if (e.type === "keydown") pane.escape();
      return false;
    }
    // Shift+Enter starts a new line in what is typed. xterm would send Enter for
    // it (on keydown, and again on keypress), so it never reaches xterm.
    if (e.key === "Enter" && e.shiftKey && !e.isComposing) {
      e.preventDefault();
      if (e.type === "keydown") onKey("\n");
      return false;
    }
    if (e.type !== "keydown") return true;
    // Ctrl+C (Cmd+C) with text selected copies it, as in a terminal app.
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c" && term.hasSelection()) {
      navigator.clipboard?.writeText(term.getSelection());
      return false;
    }
    return true;
  });

  const write = (s: string) => new Promise<void>((resolve) => term.write(s, resolve));
  // What the shell printed, with its tables' lines (box drawing) in bright
  // black, the theme's muted colour: the values stand out from the grid.
  const output = (s: string) => write(s.replace(/[\u2500-\u257f]+/g, "\x1b[90m$&\x1b[39m"));

  // ---------------------------------------------------------------- the line editor

  // What is typed, and the cursor in it.
  let text = "";
  let cursor = 0;
  // The prompt for the next line, from the shell: `ursa> ` or spaces as wide.
  let prompt = "ursa> ";
  let promptColor: [string, string] = ["", ""];
  // How many rows the cursor is below where the drawn input starts.
  let cursorRow = 0;
  let busy = true;
  // `text` coloured by the shell's highlighter, once it has answered.
  let colored = { text: "", ansi: "" };

  const history = new History();

  /** Lines of `text`, coloured once the shell's highlighter has answered. */
  function coloredLines() {
    if (colored.text === text) return colored.ansi.split("\n");
    highlight().then((done) => done && !busy && draw());
    return text.split("\n");
  }

  // Each request to the highlighter is numbered: a reply to an older one, for
  // text since changed, is dropped.
  let highlightSeq = 0;
  let highlighting: { text: string; done: Promise<boolean> } | null = null;
  /** Ask the highlighter for `text`, once; resolves true if `colored` is now current. */
  function highlight(): Promise<boolean> {
    if (colored.text === text) return Promise.resolve(true);
    if (highlighting?.text === text) return highlighting.done;
    const asked = text;
    const seq = ++highlightSeq;
    const done = engine("highlightAnsi", { text: asked }).then(
      ({ text: ansi }) => {
        if (seq !== highlightSeq || asked !== text) return false;
        colored = { text: asked, ansi };
        return true;
      },
      () => false,
    );
    highlighting = { text: asked, done };
    return done;
  }

  /** What was typed ran: the shell's state changed, and with it the colours. */
  function forgetColors() {
    colored = { text: "", ansi: "" };
    highlighting = null;
    highlightSeq++;
  }

  // The row the drawn input starts on, which the terminal moves as it rewraps.
  let inputStart: IMarker | undefined;

  /**
   * Draw the prompt and what is typed, and put the cursor where it is. `final`
   * draws it for the scrollback: the cursor is left after the last character.
   */
  function draw(final = false) {
    const drawn = drawInput({ text, cursor, prompt, promptColor, colors: coloredLines(), cols: term.cols, cursorRow }, final);
    cursorRow = drawn.cursorRow;
    if (final) {
      term.write(drawn.out);
      return;
    }
    const rows = cursorRow;
    term.write(drawn.out, () => {
      // Where the input starts, kept by the terminal as it rewraps: see redrawInput.
      inputStart?.dispose();
      inputStart = term.registerMarker(-rows);
    });
  }

  /** Draw what is typed again, after the terminal changed size and rewrapped. */
  function redrawInput() {
    term.write("", () => {
      if (busy || !inputStart || inputStart.isDisposed || inputStart.line < 0) return;
      const top = Math.max(0, inputStart.line - term.buffer.active.baseY);
      term.write(`\x1b[${top + 1};1H`);
      cursorRow = 0;
      draw();
    });
  }

  /** Take what is drawn off the screen (before the page runs a command). */
  function erase() {
    term.write(eraseInput(cursorRow));
    cursorRow = 0;
  }

  function setText(s: string) {
    text = s;
    cursor = s.length;
    draw();
  }

  /** Leave the input on screen as typed, coloured, and go to the next line for output. */
  async function finishLine() {
    await highlight();
    cursor = text.length;
    draw(true);
    await write("\r\n");
  }

  // Keys pressed while a line runs wait for it, as a terminal keeps them.
  let typeahead: string[] = [];

  term.onData((data) => onKey(data));

  function onKey(data: string) {
    if (answer) answer(data);
    else if (busy) typeahead.push(data);
    else key(data);
  }

  // A question the page asks (a shared link's "Run N shared commands? [y/N]"):
  // while one waits, the next key answers it.
  let answer: ((data: string) => void) | null = null;

  /** Write `question` and resolve to the next key pressed ("" if a fresh session starts first). */
  function ask(question: string): Promise<string> {
    return write(question).then(
      () =>
        new Promise((resolve) => {
          term.options.cursorBlink = true;
          answer = (data) => {
            answer = null;
            term.options.cursorBlink = false;
            resolve(data);
          };
        }),
    );
  }

  function key(data: string) {
    const r = editKey({ text, cursor }, data);
    if (!r) return;
    if ("edit" in r) {
      ({ text, cursor } = r.edit);
      draw();
      return;
    }
    switch (r.action) {
      case "submit":
        return submitTyped();
      case "cancel":
        return cancelTyped();
      case "clear":
        return clearScreen();
      case "history-up": {
        const entry = history.up(text);
        if (entry !== null) setText(entry);
        return;
      }
      case "history-down": {
        const entry = history.down();
        if (entry !== null) setText(entry);
        return;
      }
    }
  }

  /** Ctrl+C: drop what is typed, and the statement the shell holds. */
  function cancelTyped() {
    enqueue(async () => {
      await finishLine();
      await write("^C\r\n");
      await cancelPending();
      text = "";
      cursor = 0;
      forgetColors();
      history.reset();
    });
  }

  function clearScreen() {
    term.clear();
    term.write("\x1b[H\x1b[2J");
    cursorRow = 0;
    draw();
  }

  // ---------------------------------------------------------------- running

  // Everything that runs does so as a job, one after another: typed lines, the
  // page's commands, an example, Reset. While jobs are waiting the terminal is busy
  // and keys wait for them (`typeahead`). A job that throws never stops the
  // ones after it: its error is printed, and a crashed engine is replaced.
  let queue: Promise<unknown> = Promise.resolve();
  let waiting = 0;
  // The statements and commands this session ran, for Share.
  let ran: string[] = [];
  // The lines of the statement being fed, until it runs.
  let statement: string[] = [];
  let uploads: { name: string; url: string; bytes: number }[] = [];
  // Bumped by every fresh session (Reset, an example, a crash): jobs queued for an
  // older session are skipped.
  let generation = 0;
  // What was typed when the page started running its own commands, to put back.
  let stash: { text: string; cursor: number } | null = null;

  function setBusy(on: boolean) {
    busy = on;
    term.options.cursorBlink = !on;
  }

  /** Queue `job`; resolves to its result, or to `undefined` if it failed. */
  function enqueue<T>(job: () => Promise<T>): Promise<T | undefined> {
    waiting++;
    setBusy(true);
    const done = queue.then(job).catch(async (e) => {
      await failed(e);
      return undefined;
    });
    queue = done.finally(() => {
      if (--waiting === 0) ready();
    });
    return done;
  }

  /** A job threw: say so, and if the engine broke, start a new one. */
  async function failed(e: any) {
    if (!e?.crash) {
      await write(`\x1b[31mError: ${String(e?.message ?? e)}\x1b[0m\r\n`);
      return;
    }
    await write(`\x1b[31mError: the engine stopped (${e.message}). Starting a fresh session: what was defined is gone.\x1b[0m\r\n`);
    startEngine();
    generation++;
    await restart({ clear: false });
  }

  /** Back at the prompt: draw it, then the keys pressed meanwhile. */
  function ready() {
    setBusy(false);
    if (stash && !text) ({ text, cursor } = stash);
    stash = null;
    draw();
    const keys = typeahead;
    typeahead = [];
    // A key may start another job (Enter): the rest wait for it.
    for (let i = 0; i < keys.length; i++) {
      if (busy) {
        typeahead.push(...keys.slice(i));
        return;
      }
      key(keys[i]);
    }
  }

  /** Enter: what is typed goes to the shell, a line at a time. */
  function submitTyped() {
    const entry = text;
    enqueue(async () => {
      await finishLine();
      history.remember(entry);
      text = "";
      cursor = 0;
      forgetColors();
      for (const line of entry.split("\n")) await feed(line, { echo: false });
    });
  }

  /**
   * Run the page's `commands` as if typed, each drawn after the prompt and fed
   * to the shell a line at a time, in order, stopping at the first that fails.
   * They are queued at once, so nothing queued later runs between them, and
   * they are skipped if a fresh session starts before they run. What is being
   * typed is put back afterwards. Resolves to whether all of them ran.
   *
   * `quiet` commands (an example's setup) run first and are not drawn: `note`
   * is written once in their place, dimmed. They still count for Share, and
   * an error in one is printed, as any error is.
   */
  function runAll(commands: string[], { session = generation, replay = false, fit = false, quiet = [] as string[], note = "" } = {}): Promise<boolean> {
    let ok = true;
    const all = [...quiet.map((command) => ({ command, echo: false })), ...commands.map((command) => ({ command, echo: true }))];
    const jobs = all.map(({ command, echo }, i) =>
      enqueue(async () => {
        if (!ok || session !== generation) return (ok = false);
        setAside();
        // A statement left half typed would take this command as its next line.
        if (statement.length) await cancelPending();
        if (i === 0 && note) await write(`\x1b[90m${wrapWords(note, term.cols - 1).join("\r\n")}\x1b[0m\r\n`);
        const lines = echo && fit ? fitLines(command, term.cols - prompt.length - 1) : command.split("\n");
        replaying = replay;
        try {
          for (const line of lines) ok = (await feed(line, { echo })) && ok;
        } finally {
          replaying = false;
        }
        return ok;
      }),
    );
    return Promise.all(jobs).then((results) => results.every((r) => r === true));
  }

  const run = (command: string) => runAll([command]);

  // Whether the commands running are a shared link's, which may not download.
  let replaying = false;

  /** Take what is typed off the screen, to put back once the page's jobs are done. */
  function setAside() {
    if (text && !stash) stash = { text, cursor };
    erase();
    text = "";
    cursor = 0;
  }

  /** Drop the statement the shell holds, unrun. */
  async function cancelPending() {
    const r = await engine("cancelInput");
    prompt = r.prompt;
    statement = [];
  }

  /** Feed one line to the shell and write what it printed. True if no error. */
  async function feed(line: string, { echo, from = "" }: { echo: boolean; from?: string }): Promise<boolean> {
    if (echo) {
      // Shown as typed, but with control characters escaped: a command from a
      // shared link cannot rewrite the screen as it is echoed. The shell's
      // highlighter leaves comments plain: the page greys them.
      const shown = visible(line);
      const { text: ansi } = /^\s*--/.test(line) ? { text: `\x1b[90m${shown}\x1b[0m` } : await engine("highlightAnsi", { text: shown });
      // `from` says where a command the user did not type came from, dimmed.
      await write(`${from ? `\x1b[2m${from}\x1b[0m ` : ""}${promptColor[0]}${prompt}${promptColor[1]}${ansi}\r\n`);
    }
    statement.push(line);
    const r = await engine("feed", { line });
    let ok = !r.err;
    if (r.flow === "host") {
      statement = [];
      ok = (await hostCommand(r.command)) !== false;
    } else {
      // A plain .help starts with the tour, before the list.
      if (!r.err && /^\s*\.help\s*;?\s*$/.test(line)) await write(HELP_FIRST.flatMap((l) => wrapWords(l, term.cols - 1)).join("\r\n") + "\r\n\r\n");
      await output(r.out + r.err);
      if (r.flow === "exit") await write("This shell lives in the page: Reset starts a fresh session.\r\n");
      if (!r.pending) {
        const done = statement.join("\n");
        statement = [];
        if (done.trim() && ok && !LOOKS.test(done)) ran.push(done);
      }
    }
    prompt = r.pending ? r.continuation : r.prompt;
    return ok;
  }

  // ---------------------------------------------------------------- the page's own commands

  const errorLine = (message: string) => write(`\x1b[31mError: ${message}\x1b[0m\r\n`).then(() => false);

  /** Run a command the page added. False if it failed. */
  async function hostCommand(line: string): Promise<boolean> {
    const [name, ...rest] = line.trim().replace(/;\s*$/, "").split(/\s+/);
    const arg = rest.join(" ");
    switch (name) {
      case ".graph":
        if (/^echo\b/i.test(arg)) return graphEcho(rest.slice(1));
        // A drawing, .graph detail or .graph history: the pane's.
        return graphCommand(line);
      case ".find":
      case ".expand":
      case ".path":
      case ".collapse":
      case ".hide":
      case ".show":
      case ".pin":
      case ".unpin":
      case ".undo":
      case ".redo":
        return graphCommand(line);
      case ".clear":
        term.clear();
        await write("\x1b[H\x1b[2J");
        return true;
      case ".share":
        return share();
      case ".export":
        if (replaying) {
          await write("Skipped .export: a shared link does not download files. Run it yourself to download.\r\n");
          return true;
        }
        return exportLast(arg.toLowerCase());
      case ".files":
        if (arg === "add") {
          pickFiles();
          return true;
        }
        if (arg) return errorLine("usage: .files ?add?");
        return listFiles();
      case ".history": {
        const n = arg ? Number(arg) : 20;
        if (!Number.isInteger(n) || n < 1) return errorLine("usage: .history ?N?");
        const entries = history.entries;
        const first = Math.max(0, entries.length - n);
        const width = String(entries.length).length;
        for (let i = first; i < entries.length; i++) {
          const { text: ansi } = await engine("highlightAnsi", { text: entries[i], alone: true });
          await write(`\x1b[90m${String(i + 1).padStart(width)}\x1b[0m  ${ansi.replace(/\n/g, "\n" + " ".repeat(width + 2))}\r\n`);
        }
        return true;
      }
      case ".tour":
        if (arg) return errorLine("usage: .tour");
        loadExample(findExample("tour")!);
        return true;
      // .dataset is the name it had before there were examples: it lists the
      // same, and a dataset's name picks that dataset's first example.
      case ".example":
      case ".dataset": {
        if (!arg) {
          const sq = (t: string) => `'${t.replace(/'/g, "''")}'`;
          const datasetTitle = (e: Example) =>
            e.usecase ? `Use case, ${e.usecase.queries.length} questions` : DATASETS.find((d: Dataset) => d.id === (e.dataset ?? "karate"))!.title;
          const rows = EXAMPLES.map((e: Example) => `(${sq(e.id)}, ${sq(e.title)}, ${sq(datasetTitle(e))})`).join(", ");
          return quiet(`SELECT * FROM (VALUES ${rows}) AS examples(name, title, dataset);`);
        }
        const e: Example | undefined = (name === ".example" ? findExample : findDataset)(arg) ?? findExample(rest[0]);
        if (!e || (rest.length > 1 && !e.usecase)) return errorLine(`no example named '${arg}'; ${name} lists them`);
        // Of a use case, the query a second word names (.example airlines 7).
        if (e.usecase) return openUseCase(e.usecase, rest.slice(1).join(" "));
        // Queued now, it runs once this line's job has finished.
        loadExample(e);
        return true;
      }
    }
    return errorLine(`unknown command ${name}`);
  }

  // ---------------------------------------------------------------- the Graph view

  // The pane beside the terminal (under it on a phone): graph-pane.js, which
  // draws in it with graph.js, imported on the first `.graph`, so a session
  // that draws no graph downloads none of it. The pane runs the graph commands
  // (.graph, .find, .expand, …); the terminal is its commands sink: what the
  // view, its inspector and its search ask for is typed here and run.
  const pane = createPane({
    container: workspace,
    engine: { call: (op: string, args: object) => engine(op, args) },
    commands: (command: string, { via, current }: { via: string; current: () => boolean }) => (via === "view" ? fromGraph(command, current) : run(command)),
    // The view failed while drawing (a lost GPU, a layout that stopped): say so.
    status: (message: string) =>
      enqueue(async () => {
        setAside();
        await errorLine(message);
      }),
    focus: () => term.focus(),
  });
  const graphOpen = (): boolean => pane.isOpen();

  /**
   * A graph command (graph-pane.js's exec): .graph, .find and the explore
   * commands. Writes what it printed (an explore command's only with the echo
   * on, unless it failed), and keeps a command that changed the drawing for a
   * shared link to replay. False if it failed.
   */
  async function graphCommand(line: string): Promise<boolean> {
    const r = (await pane.exec(line))!;
    if (!unechoed || r.err) await output(r.out + r.err);
    if (r.replay) ran.push(r.replay);
    return r.error ? errorLine(r.error) : r.ok;
  }

  // Whether a command the Graph view runs (a double-click's .expand) is shown
  // in the terminal, with its answer: `.graph echo off|on`.
  let graphEchoes = true;

  /** `.graph echo ?on|off?`: show the view's commands in the terminal, or not. */
  async function graphEcho(words: string[]): Promise<boolean> {
    const word = (words[0] ?? "").toLowerCase();
    if (words.length > 1 || !["", "on", "off"].includes(word)) return errorLine("usage: .graph echo on|off");
    if (word) graphEchoes = word === "on";
    await write(
      graphEchoes
        ? "The graph view's commands are shown here as they run (.graph echo off hides them).\r\n"
        : "The graph view's commands run without being shown here; .history still lists them (.graph echo on shows them again).\r\n",
    );
    return true;
  }

  // Set while a command the view asked for runs with the echo off: its answer
  // is not written, unless it is an error.
  let unechoed = false;

  /**
   * Run `command` for the Graph view (`.expand 33`, a double-click on node
   * 33) as a typed line runs: in its turn after whatever is running, echoed
   * after the prompt with a dimmed "from the graph" before it, its answer
   * under it, and kept in the history. With `.graph echo off` neither is
   * written (an error still is). Resolves to whether it ran without an error.
   * It is dropped if the drawing it was asked of is closed or replaced before
   * its turn (`current()` is false).
   */
  function fromGraph(command: string, current: () => boolean) {
    const session = generation;
    return enqueue(async () => {
      if (session !== generation || !current()) return false;
      setAside();
      // A statement left half typed would take this command as its next line.
      if (statement.length) await cancelPending();
      history.remember(command);
      unechoed = !graphEchoes;
      try {
        return await feed(command, { echo: graphEchoes, from: "from the graph" });
      } finally {
        unechoed = false;
      }
    });
  }

  /** Run `sql` in the shell for a listing the page makes; not recorded. */
  async function quiet(sql: string): Promise<boolean> {
    const r = await engine("feed", { line: sql });
    await output(r.out + r.err);
    return !r.err;
  }

  let manifest: any = null;
  async function listFiles(): Promise<boolean> {
    manifest ??= await (await fetch("/data/manifest.json")).json();
    const rows: string[] = manifest.datasets.flatMap((d: any) => d.files.map((f: any) => `('${f.name}', ${f.bytes}, '${d.title.replace(/'/g, "''")}')`));
    rows.push(...uploads.map((u) => `('${u.url.replace(/'/g, "''")}', ${u.bytes}, 'imported')`));
    // The files COPY … TO 'name' wrote in this session (#517), read by name.
    const { files } = await engine("files");
    const imported = new Set(uploads.map((u) => u.url));
    rows.push(...files.filter((f: any) => !imported.has(f.url)).map((f: any) => `('${f.name.replace(/'/g, "''")}', ${f.bytes}, 'written here')`));
    return quiet(`SELECT name AS file, bytes, dataset FROM (VALUES ${rows.join(", ")}) AS t(name, bytes, dataset) ORDER BY dataset IN ('imported', 'written here'), dataset, name;`);
  }

  async function exportLast(format: string): Promise<boolean> {
    if (!EXTENSIONS[format]) return errorLine("usage: .export csv|parquet|json|arrow");
    let bytes: ArrayBuffer;
    try {
      ({ bytes } = await engine("export", { format }));
    } catch (e: any) {
      return errorLine(e.message);
    }
    const name = `ursa-result.${EXTENSIONS[format]}`;
    const url = URL.createObjectURL(new Blob([bytes], { type: MIME[format] }));
    Object.assign(document.createElement("a"), { href: url, download: name }).click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
    await write(`Downloaded ${name} (${formatBytes(bytes.byteLength)}).\r\n`);
    return true;
  }

  // ---------------------------------------------------------------- sessions

  /** A fresh shell (Reset, an example, after a crash), and a clear screen. */
  async function restart({ clear = true } = {}) {
    const r = await engine("start", { commands: HOST_COMMANDS, hidden: HIDDEN_COMMANDS, shortcuts: SHORTCUTS, graphMaxEdges: onPhone() ? PHONE_MAX_EDGES : undefined, version: __URSA_RELEASE__ });
    prompt = r.prompt;
    promptColor = r.promptColor;
    sendWidth();
    ran = [];
    uploads = [];
    statement = [];
    openCase = "";
    replaceUrl("");
    if (clear) term.reset();
    cursorRow = 0;
    // Where to start: the examples. Broken between words when the terminal is
    // too narrow (a phone) to hold it on one line.
    const hint = wrapWords("Pick an example from the Examples menu, or type .tour", term.cols - 1);
    await write(`Ursa Web Shell running...\r\nUrsa v${r.version}\r\nEnter ".help" for usage hints.\r\n${hint.join("\r\n")}\r\n`);
  }

  /** Start a fresh session; what was queued for the old one is skipped. */
  function fresh(): number {
    const session = ++generation;
    // A question waiting (a shared link's) is answered no.
    answer?.("");
    // What the pane drew belongs to the old session.
    pane.close();
    enqueue(async () => {
      if (session === generation) await restart();
    });
    return session;
  }

  /** An example in a fresh session: its dataset set up quietly, then its commands as typed. */
  function loadExample(e: Example, which = "") {
    if (e.usecase) return openUseCase(e.usecase, which);
    const session = fresh();
    const d = DATASETS.find((x: Dataset) => x.id === e.dataset);
    return runAll(e.commands, { session, fit: true, quiet: d?.setup ?? [], note: d ? `-- ${d.loaded}` : "" });
  }

  // The use case whose views and graphs this session has, so that its next
  // query runs beside the last one and not in a fresh session.
  let openCase = "";

  const dimmed = (lines: string[]) => write(lines.map((l) => `\x1b[90m${l}\x1b[0m\r\n`).join(""));

  /**
   * A query of a use case, as typed (`which`: see `pick`), or `list` its
   * questions. With no query named, or in a session that is not the use
   * case's, it starts a fresh one: its setup run quietly, the query, and then
   * the other questions. False if there is no such query.
   */
  async function openUseCase(u: UseCase, which: string): Promise<boolean> {
    const picked = pick(u, which);
    if ("error" in picked) return errorLine(picked.error);
    if ("list" in picked) {
      const from = u.provenance ? wrapWords(`The sample's source and licence: ${withData("{data}/PROVENANCE.md", u.id, location.origin)}`, term.cols - 1) : [];
      await dimmed([...questionList(u, { width: term.cols - 1 }), ...from]);
      return true;
    }
    const { queries } = picked;
    const starts = !which.trim() || openCase !== u.id;
    const session = starts ? fresh() : generation;
    const data = (sql: string) => withData(sql, u.id, location.origin);
    const done = runAll(
      queries.map((q) => data(refill(q.sql, q.question, term.cols - prompt.length - 1))),
      { session, fit: true, ...(starts ? { quiet: u.setup.map(data), note: `-- ${u.title}. ${u.story}` } : {}) },
    );
    // Queued after them all, so `done` is settled by then.
    enqueue(async () => {
      if (!(await done) || session !== generation) return;
      openCase = u.id;
      const width = term.cols - 1;
      if (queries.length > 1) return;
      setAside();
      // Half the screen at most, so the answer stays on it.
      await dimmed(starts ? questionList(u, { shown: queries[0], width, rows: Math.floor(term.rows / 2) }) : nextQuestion(u, queries[0], width));
    });
    return true;
  }

  // ---------------------------------------------------------------- share

  // Share: a link whose fragment holds the session's commands, replayed on open.
  async function share(): Promise<boolean> {
    if (!ran.length) {
      await write("No commands to share.\r\n");
      return true;
    }
    const url = `${location.origin}${location.pathname}${encodeCommands(ran)}`;
    replaceUrl(url);
    const n = `${ran.length} command${ran.length === 1 ? "" : "s"}`;
    try {
      await navigator.clipboard.writeText(url);
      await write(`Copied a link that replays ${n}.\r\n`);
    } catch {
      await write(`A link that replays ${n} is in the address bar.\r\n`);
    }
    if (uploads.length) await write("Uploaded files stay in this browser: whoever opens the link uploads them again.\r\n");
    return true;
  }

  function replaceUrl(url: string) {
    window.history.replaceState(null, "", url || location.pathname);
  }

  /**
   * A shared link's commands: show them (control characters escaped, so none
   * can hide what it runs) and run them only if the answer is y. A link cannot
   * download files: `.export` is skipped as they run.
   */
  function confirmShared(shared: string[], session: number) {
    const n = `${shared.length} shared command${shared.length === 1 ? "" : "s"}`;
    enqueue(async () => {
      await write(`This link runs ${n}:\r\n`);
      for (const command of shared) {
        const { text: ansi } = await engine("highlightAnsi", { text: visible(command), alone: true });
        await write(`  ${ansi.replace(/\n/g, "\r\n  ")}\r\n`);
      }
      const reply = await ask(`Run ${n}? [y/N] `);
      const yes = reply === "y" || reply === "Y";
      await write(`${yes ? "y" : "N"}\r\n`);
      if (session !== generation) return;
      if (!yes) {
        await write("Not run.\r\n");
        return;
      }
      await write(`Replaying ${n} from a shared link.\r\n`);
      runAll(shared, { session, replay: true });
    });
  }

  // ---------------------------------------------------------------- upload

  /** Upload: each file from this computer becomes a view named after it. */
  function importFiles(files: File[]) {
    for (const file of files) {
      // Letters (any script) and digits; the rest become _.
      const view =
        file.name
          .replace(/\.(gz|zst|bz2|xz)$/i, "")
          .replace(/\.[^.]+$/, "")
          .toLowerCase()
          .replace(/[^\p{L}\p{N}_]+/gu, "_")
          .replace(/^(\p{N})/u, "_$1") || "imported";
      // Quoted: a file may be named after a keyword (order.csv).
      const quoted = `"${view.replace(/"/g, '""')}"`;
      enqueue(async () => {
        // Off the prompt line: an error prints on lines of its own, and the
        // prompt and what was typed are drawn again after it.
        setAside();
        const buffer = await file.arrayBuffer();
        const { url } = await engine("addFile", { name: file.name }, [{ name: "file", kind: "bytes", bytes: buffer }]);
        uploads.push({ name: file.name, url, bytes: file.size });
        runAll([`CREATE OR REPLACE VIEW ${quoted} AS SELECT * FROM '${url.replace(/'/g, "''")}';`, `FROM ${quoted} LIMIT 10;`]);
      });
    }
    term.focus();
  }

  // ---------------------------------------------------------------- start

  term.write("Loading the engine (about 5 MB)...\r\n");
  setBusy(true);
  engineStarted().then(
    () => {
      const shared = decodeCommands(location.hash);
      // ?example=pagerank, or a use case and one of its queries
      // (?example=airlines&query=7); ?dataset=karate, the older form, still works.
      const params = new URLSearchParams(location.search);
      const example = params.get("example");
      const wanted: Example | undefined = example === null ? findDataset(params.get("dataset")) : findExample(example);
      if (wanted && !shared.length) {
        const which = params.get("query") ?? "";
        const wrong = wanted.usecase && pick(wanted.usecase, which);
        if (wrong && !("queries" in wrong)) {
          // The use case all the same, from its first query, and what was wrong.
          loadExample(wanted);
          if ("error" in wrong)
            enqueue(async () => {
              setAside();
              await errorLine(wrong.error);
            });
        } else loadExample(wanted, which);
      } else {
        const session = fresh();
        if (shared.length) confirmShared(shared, session);
      }
      term.focus();
    },
    (e: any) => term.write(`\x1b[31mThe engine failed to start: ${e.message}\x1b[0m\r\n`),
  );

  // For tests: the screen as text, and a promise that resolves once everything
  // queued so far has run.
  (window as any).ursaShell = {
    async idle() {
      let seen;
      do {
        seen = queue;
        await seen;
      } while (seen !== queue || waiting > 0);
    },
    screen() {
      const buffer = term.buffer.active;
      const lines = [];
      for (let i = 0; i < buffer.length; i++) lines.push(buffer.getLine(i)?.translateToString(true) ?? "");
      return lines.join("\n").replace(/\n+$/, "");
    },
    busy: () => busy,
    // The first line shown, counted from the top of the scrollback.
    viewportY: () => term.buffer.active.viewportY,
    // The cursor, as a line of the screen (as `screen` numbers them) and a column.
    cursor: () => ({ y: term.buffer.active.baseY + term.buffer.active.cursorY, x: term.buffer.active.cursorX }),
    // A line's cells: the character, its colour (-1 the default) and if bold.
    cells(y: number) {
      const line = term.buffer.active.getLine(y);
      const cells = [];
      for (let x = 0; line && x < line.length; x++) {
        const cell = line.getCell(x)!;
        if (cell.getWidth() === 0) continue;
        cells.push({ ch: cell.getChars(), fg: cell.isFgDefault() ? -1 : cell.getFgColor(), bold: !!cell.isBold() });
      }
      return cells;
    },
    // Keys, as if typed, all at once: before any reply from the engine.
    input: (keys: string[]) => keys.forEach((k) => term.input(k)),
    cols: () => term.cols,
    rows: () => term.rows,
    selection: () => term.getSelection(),
    examples: EXAMPLES,
    datasets: DATASETS,
    // The Graph view: whether it is open, and (once graph.js is loaded) what it
    // draws, a frame's inked pixels, and the node at a canvas pixel.
    graphOpen,
    graph: () => pane.view()?.info() ?? null,
    // The last explore command (.expand, .hide, …): {command, nodes, edges,
    // deltaBytes, drawn}, the engine's counts of what is shown after it, and
    // what the pane drew of its delta ({nodes, edges, slots, bytesUploaded,
    // restored}; null with no delta).
    explored: () => pane.explored(),
    // The last .find: {command, ms, matched, selected, notShown, notShownTotal}.
    found: () => pane.found(),
    // The last .graph: when each step ended, in ms after Enter; and what the
    // view costs to use (#430, graph-timings.js): `frames` (how many, and the
    // p50, p95 and max of the time in render() and of the time between frames
    // while the view moves), `pick` (the last and the p95), `actions` (each
    // one's command, its ms in the engine and applying the answer, and its ms
    // from the input to the page being free of the frame that showed it) and
    // `longTasks` (the page's tasks over 50 ms: start, in ms after Enter, and
    // duration).
    graphTimings: () => {
      const times = pane.times();
      return (
        times && {
          ...Object.fromEntries(Object.entries(times).filter(([, v]) => typeof v === "number").map(([k, v]) => [k, Math.round((v as number) - times.enter)])),
          ...pane.view()?.readTimings(times.enter),
        }
      );
    },
    // For tests: forget the frames and picks timed so far.
    graphTimingsReset: () => pane.view()?.resetTimings(),
    // Memory: each wasm instance's (`wasm.engine`, `wasm.view`, `wasm.layout`,
    // in bytes) and, cross-origin isolated, what the browser measures for the
    // page and its workers (`userAgent`; see graph.js's memory()).
    graphMemory: async (options: unknown) => {
      const [{ bytes }, rest] = await Promise.all([engine("memory"), pane.view()?.memory(options)]);
      return { crossOriginIsolated, userAgent: null, ...rest, wasm: { engine: bytes, view: null, layout: null, ...rest?.wasm } };
    },
    graphInked: async () => pane.view()?.inked() ?? null,
    graphNodeAt: (x: number, y: number) => pane.view()?.nodeAt(x, y) ?? null,
    // For tests: shown nodes with edges not shown, the most first, each with its place.
    graphExpandable: (limit: number) => pane.view()?.expandable(limit) ?? [],
    // For tests: the edge a click at a CSS pixel of the canvas picks, and what
    // the inspector shows.
    graphEdgeAt: (x: number, y: number) => pane.view()?.edgeAt(x, y) ?? null,
    graphInspector: () => pane.view()?.inspected() ?? null,
    // For tests: where the node with a key is drawn, {index, x, y} in CSS pixels of the canvas.
    graphNodePlace: (id: unknown) => pane.view()?.nodePlace(id) ?? null,
    // Where every node is, by its key: {ids, xy} (graph.js's placement).
    graphPlacement: () => pane.view()?.placement() ?? null,
  };

  // What the bar and the page do with the shell.
  return {
    /** Reset: a fresh session. */
    fresh,
    /** Run a command as if typed (Share and Graph run `.share` and `.graph`). */
    run,
    loadExample,
    importFiles,
    focus: () => term.focus(),
  };
}
