<script lang="ts">
  // The Examples menu, a menu button: arrow keys, Home and End move between
  // its items, Enter or Space picks one, Escape (or Tab) closes it. Each item
  // says what the example does, and under it, its dataset. The tour comes
  // first, then the examples under their groups' headings.
  import { flushSync } from "svelte";
  import type { Example } from "./lib/shell";

  let {
    examples,
    onpick,
  }: {
    examples: Example[];
    /** An example was picked; `byPointer` if with a click (not the keyboard). */
    onpick: (example: Example, byPointer: boolean) => void;
  } = $props();

  /** The examples with no group, then each group, in the order they come. */
  const sections = $derived.by(() => {
    const out: { group: string; items: Example[] }[] = [];
    for (const e of examples) {
      const group = e.group ?? "";
      const at = out.find((s) => s.group === group);
      if (at) at.items.push(e);
      else out.push({ group, items: [e] });
    }
    return out;
  });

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

  function pick(e: MouseEvent, example: Example) {
    open = false;
    const byPointer = e.detail > 0;
    onpick(example, byPointer);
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
  <button bind:this={button} id="examples" type="button" aria-haspopup="menu" aria-expanded={expanded} aria-controls="example-menu" onclick={toggle} onkeydown={buttonKey}>
    Examples
    <svg class="chevron" viewBox="0 0 12 12" aria-hidden="true"><path d="M3 4.5 6 7.5 9 4.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>
  </button>
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div bind:this={menu} id="example-menu" class="dropdown-menu examples" role="menu" aria-labelledby="examples" hidden={!open} onkeydown={menuKey}>
    {#each sections as section, i (section.group)}
      <div class="menu-group" role="group" aria-labelledby={section.group ? `example-group-${i}` : undefined}>
        {#if section.group}
          <div class="menu-heading" id="example-group-{i}" role="presentation">{section.group}</div>
        {/if}
        {#each section.items as example (example.id)}
          <button type="button" role="menuitem" tabindex="-1" data-example={example.id} onclick={(e) => pick(e, example)}>
            <span class="item-title">{example.title}</span>
            <span class="item-note">{example.note}</span>
          </button>
        {/each}
      </div>
    {/each}
  </div>
</div>
