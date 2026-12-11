<script lang="ts">
  // The bar, as the docs' header: on the left the name, "Ursa Shell" ("Ursa"
  // linking home, as "Ursa Docs" does), then, past a rule, what the shell does
  // (Reset, Share, Upload, the Examples menu); on the right the ways out
  // (Docs, GitHub) and the light/dark toggle. A click on a button hands the
  // keys back to the terminal; pressed from the keyboard (a click with no
  // pointer), the button keeps the focus.
  //
  // Every link out opens a new tab: the session (its tables, files and
  // output) lives in this page, and leaving it would lose them.
  //
  // Icons are Lucide's, one import per icon, and the GitHub mark is Simple
  // Icons' path, as on the landing page and the docs. The styles here are
  // scoped to the shell: the console shares style.css and its class names.
  import BookOpen from "@lucide/svelte/icons/book-open";
  import Link from "@lucide/svelte/icons/link";
  import Moon from "@lucide/svelte/icons/moon";
  import RotateCcw from "@lucide/svelte/icons/rotate-ccw";
  import Sun from "@lucide/svelte/icons/sun";
  import Upload from "@lucide/svelte/icons/upload";
  import { siGithub } from "simple-icons";
  import { EXAMPLES } from "/examples.js";
  import ExamplesMenu from "./ExamplesMenu.svelte";
  import type { Shell } from "./lib/shell";
  import { toggleTheme } from "./lib/theme";

  const HOME_URL = "https://ursagraph.dev/";
  const DOCS_URL = "https://ursagraph.dev/docs/";
  const GITHUB_URL = "https://github.com/cldixon/ursa";

  let {
    shell,
    fileInput = $bindable(),
  }: {
    /** The shell, once the terminal is open. */
    shell: Shell | null;
    /** Upload's file picker, which `.files add` opens too. */
    fileInput?: HTMLInputElement;
  } = $props();

  const byPointer = (e: MouseEvent) => e.detail > 0;

  /** `action` on the shell, then the focus back to the terminal after a click. */
  const press = (action: (shell: Shell) => void) => (e: MouseEvent) => {
    if (!shell) return;
    action(shell);
    if (byPointer(e)) shell.focus();
  };

  function theme(e: MouseEvent) {
    toggleTheme();
    shell?.retheme();
    if (byPointer(e)) shell?.focus();
  }

  function imported() {
    const files = [...fileInput!.files!];
    fileInput!.value = "";
    shell?.importFiles(files);
  }
</script>

<header class="bar">
  <div class="title">
    <a class="name" href={HOME_URL} target="_blank" rel="noopener" title="ursagraph.dev" translate="no">Ursa<span class="sr-only"> (opens in a new tab)</span></a>
    <span class="shell-name">Shell</span>
  </div>
  <nav class="menu" aria-label="Shell">
    <button id="new" type="button" title="Start a fresh, empty session" onclick={press((s) => s.fresh())}><RotateCcw class="icon" aria-hidden="true" /><span class="label">Reset</span></button>
    <button id="share" type="button" title="Copy a link that replays this session" onclick={press((s) => s.run(".share"))}><Link class="icon" aria-hidden="true" /><span class="label">Share</span></button>
    <button id="import" type="button" title="Upload a CSV, Parquet or JSON file from your computer" onclick={press(() => fileInput!.click())}><Upload class="icon" aria-hidden="true" /><span class="label">Upload</span></button>
    <ExamplesMenu
      examples={EXAMPLES}
      onpick={(example, pointer) => {
        shell?.loadExample(example);
        if (pointer) shell?.focus();
      }}
    />
    <input bind:this={fileInput} id="file-input" type="file" multiple hidden accept=".csv,.tsv,.parquet,.json,.jsonl,.ndjson,.gz,.zst,.bz2,.xz" onchange={imported} />
  </nav>
  <div class="right">
    <nav class="links" aria-label="Site">
      <a href={DOCS_URL} target="_blank" rel="noopener" title="Docs"
        ><BookOpen aria-hidden="true" /><span class="link-label">Docs</span><span class="sr-only"> (opens in a new tab)</span></a
      >
      <a href={GITHUB_URL} target="_blank" rel="noopener" title="GitHub"
        ><svg class="mark" viewBox="0 0 24 24" aria-hidden="true"><path d={siGithub.path} fill="currentColor" /></svg><span class="link-label"
          >GitHub</span
        ><span class="sr-only"> (opens in a new tab)</span></a
      >
    </nav>
    <button id="theme" type="button" class="theme" title="Switch between light and dark" aria-label="Switch between light and dark" onclick={theme}>
      <Moon class="moon" aria-hidden="true" />
      <Sun class="sun" aria-hidden="true" />
    </button>
  </div>
</header>

<style>
  /* One row: the name, the shell's actions past a rule, the ways out. The
     shared .bar (style.css) is the console's too, so this is scoped. */
  .bar {
    display: flex;
    gap: 16px;
  }
  /* The docs' "Ursa Docs", in the same size and weights. */
  .title {
    display: flex;
    flex: none;
    align-items: baseline;
    gap: 8px;
    font-size: 22px;
    line-height: 28px;
    letter-spacing: -0.02em;
    white-space: nowrap;
  }
  .name {
    font-weight: 600;
    color: var(--ursa-fg);
    text-decoration: none;
  }
  .shell-name {
    color: var(--ursa-muted);
  }
  .menu {
    flex: 1;
    min-width: 0;
  }
  .menu::before {
    content: "";
    flex: none;
    width: 1px;
    height: 24px;
    margin-right: 6px;
    background: var(--ursa-rule);
  }
  /* The ways out: the landing page's nav, in the bar's size. Muted, apart
     from the shell's own actions on the left. */
  .right {
    align-items: center;
    gap: 24px;
  }
  .links {
    display: flex;
    align-items: center;
    gap: 24px;
  }
  .links a {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    color: var(--ursa-muted);
    font-size: 14px;
    line-height: 18px;
    text-decoration: none;
  }
  .links a:hover {
    color: var(--ursa-fg);
  }
  .links :global(svg) {
    flex: none;
    width: 16px;
    height: 16px;
  }
  .links .mark {
    width: 15px;
    height: 15px;
  }
  /* The theme toggle: the icon alone, as in the docs, on a 32px target. */
  .bar .theme {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--ursa-muted);
  }
  .bar .theme:hover {
    color: var(--ursa-fg);
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  /* A phone: the links are their icons, their names still read aloud. */
  @media (max-width: 640px) {
    .bar {
      gap: 6px;
    }
    .title {
      font-size: 18px;
      line-height: 24px;
      padding: 0 4px;
    }
    .shell-name {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
      white-space: nowrap;
    }
    .menu::before {
      margin-right: 2px;
    }
    .right,
    .links {
      gap: 4px;
    }
    .links a {
      display: grid;
      place-items: center;
      width: 32px;
      height: 32px;
    }
    .link-label {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
      white-space: nowrap;
    }
  }
  /* The smallest phones (320px): no room for the ways out beside the
     shell's own buttons. The landing page and the docs have both. */
  @media (max-width: 359px) {
    .links {
      display: none;
    }
  }
</style>
