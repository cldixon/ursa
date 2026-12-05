<script lang="ts">
  // The page: the bar, and the workspace, which holds the terminal and, once
  // `.graph` draws, the Graph view beside it (graph-pane.js adds its markup
  // there).
  import Bar from "./Bar.svelte";
  import Terminal from "./Terminal.svelte";
  import { createShell, type Shell } from "./lib/shell";

  let shell = $state<Shell | null>(null);
  let fileInput = $state<HTMLInputElement>();
  let workspace: HTMLElement;
</script>

<Bar {shell} bind:fileInput />

<div bind:this={workspace} class="workspace">
  <Terminal onready={(term, fit) => (shell = createShell({ term, fit, workspace, pickFiles: () => fileInput?.click() }))} />
</div>
