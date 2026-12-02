<script lang="ts">
  // The bar, laid out after DuckDB's web shell: New, Share, Import, Graph, the
  // Datasets menu, the logo and the light/dark toggle. A click on a button
  // hands the keys back to the terminal; pressed from the keyboard (a click
  // with no pointer), the button keeps the focus.
  import { DATASETS } from "/datasets.js";
  import DatasetsMenu from "./DatasetsMenu.svelte";
  import type { Shell } from "./lib/shell";
  import { toggleTheme } from "./lib/theme";

  let {
    shell,
    fileInput = $bindable(),
  }: {
    /** The shell, once the terminal is open. */
    shell: Shell | null;
    /** Import's file picker, which `.files add` opens too. */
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
  <nav class="menu" aria-label="Shell">
    <button id="new" type="button" title="Start a new session" onclick={press((s) => s.fresh())}><svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg><span class="label">New</span></button>
    <button id="share" type="button" title="Copy a link that replays this session" onclick={press((s) => s.run(".share"))}><svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M10 14a4 4 0 0 0 5.7 0l3-3A4 4 0 0 0 13 5.3l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg><span class="label">Share</span></button>
    <button id="import" type="button" title="Add a CSV, Parquet or JSON file from your computer" onclick={press(() => fileInput!.click())}><svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v12M7.5 10.5 12 15l4.5-4.5M5 15v4a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg><span class="label">Import</span></button>
    <button id="graph" type="button" title="Draw the last result as a graph (.graph)" onclick={press((s) => s.run(".graph"))}><svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M7.2 7.6 10.6 15M8.4 6.4l8 1.4M17.6 9.6 13.4 15.6"/><circle cx="6" cy="6" r="2.2"/><circle cx="18.6" cy="8.2" r="2.2"/><circle cx="12" cy="17.6" r="2.4"/></g></svg><span class="label">Graph</span></button>
    <DatasetsMenu
      datasets={DATASETS}
      onpick={(dataset, pointer) => {
        shell?.loadDataset(dataset);
        if (pointer) shell?.focus();
      }}
    />
    <input bind:this={fileInput} id="file-input" type="file" multiple hidden accept=".csv,.tsv,.parquet,.json,.jsonl,.ndjson,.gz,.zst,.bz2,.xz" onchange={imported} />
  </nav>
  <a class="brand" href="https://github.com/cldixon/ursa" title="Ursa on GitHub">
    <svg class="logo" viewBox="1 2.2 20.4 8.6" aria-hidden="true">
      <!-- The Big Dipper: Ursa Major's seven bright stars, sized by magnitude. -->
      <path class="logo-line" d="M19.4 4.2 19.2 8.4 15.1 9.1 15.3 5.2 Z M15.3 5.2 11.2 6.0 7.6 4.9 3.2 6.7"/>
      <g class="logo-star">
        <circle cx="19.4" cy="4.2" r="1.5"/><circle cx="15.3" cy="5.2" r="1.0"/>
        <circle cx="15.1" cy="9.1" r="1.15"/><circle cx="19.2" cy="8.4" r="1.2"/>
        <circle cx="11.2" cy="6.0" r="1.85"/><circle cx="7.6" cy="4.9" r="1.3"/>
        <circle cx="3.2" cy="6.7" r="1.7"/>
      </g>
    </svg>
    <span class="label"><b>Ursa</b> Web Shell</span>
  </a>
  <div class="right">
    <button id="theme" type="button" class="theme" title="Switch between light and dark" aria-label="Switch between light and dark" onclick={theme}>
      <svg class="moon" viewBox="0 0 24 24" aria-hidden="true"><path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5Z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/></svg>
      <svg class="sun" viewBox="0 0 24 24" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4"/></g></svg>
    </button>
  </div>
</header>
