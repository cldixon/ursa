<script lang="ts">
  // The Datasets menu, a menu button: arrow keys, Home and End move between
  // its items, Enter or Space picks one, Escape (or Tab) closes it.
  import { flushSync } from "svelte";
  import type { Dataset } from "./lib/shell";

  let {
    datasets,
    onpick,
  }: {
    datasets: Dataset[];
    /** A dataset was picked; `byPointer` if with a click (not the keyboard). */
    onpick: (dataset: Dataset, byPointer: boolean) => void;
  } = $props();

  let open = $state(false);
  const expanded = $derived(open ? "true" : "false");
  let button: HTMLButtonElement;
  let menu: HTMLElement;

  const items = () => [...menu.querySelectorAll<HTMLElement>('[role="menuitem"]')];

  function openMenu(at = 0) {
    open = true;
    // Shown now, so that an item can take the focus.
    flushSync();
    items().at(at)?.focus();
  }

  function pick(e: MouseEvent, dataset: Dataset) {
    open = false;
    const byPointer = e.detail > 0;
    onpick(dataset, byPointer);
    if (!byPointer) button.focus();
  }

  function toggle(e: MouseEvent) {
    e.stopPropagation();
    if (open) open = false;
    else openMenu();
  }

  function buttonKey(e: KeyboardEvent) {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    openMenu(e.key === "ArrowDown" ? 0 : -1);
  }

  function menuKey(e: KeyboardEvent) {
    const all = items();
    const at = all.indexOf(document.activeElement as HTMLElement);
    const to = ({ ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: all.length - 1 } as Record<string, number>)[e.key];
    if (to !== undefined) {
      e.preventDefault();
      all[(to + all.length) % all.length].focus();
    } else if (e.key === "Tab") {
      // Focus moves on from the menu button; the menu closes behind it.
      button.focus();
      open = false;
    }
  }

  function clickAnywhere(e: MouseEvent) {
    const target = e.target as Node;
    if (open && !menu.contains(target) && !button.contains(target)) open = false;
  }

  function escape(e: KeyboardEvent) {
    if (e.key === "Escape" && open) {
      open = false;
      button.focus();
    }
  }
</script>

<svelte:document onclick={clickAnywhere} onkeydown={escape} />

<div class="dropdown">
  <button bind:this={button} id="datasets" type="button" aria-haspopup="menu" aria-expanded={expanded} aria-controls="dataset-menu" onclick={toggle} onkeydown={buttonKey}>
    Datasets
    <svg class="chevron" viewBox="0 0 12 12" aria-hidden="true"><path d="M3 4.5 6 7.5 9 4.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>
  </button>
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div bind:this={menu} id="dataset-menu" class="dropdown-menu" role="menu" aria-labelledby="datasets" hidden={!open} onkeydown={menuKey}>
    {#each datasets as dataset (dataset.id)}
      <button type="button" role="menuitem" tabindex="-1" onclick={(e) => pick(e, dataset)}>{dataset.title}</button>
    {/each}
  </div>
</div>
