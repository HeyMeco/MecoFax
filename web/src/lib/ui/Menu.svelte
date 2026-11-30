<script lang="ts">
  import type { Snippet } from 'svelte';
  import { tick } from 'svelte';

  interface Props {
    trigger: Snippet;
    children: Snippet<[() => void]>;
    label: string;
    align?: 'left' | 'right';
    placement?: 'bottom' | 'top';
    buttonClass?: string;
    width?: string;
  }
  let { trigger, children, label, align = 'right', placement = 'bottom', buttonClass = 'btn ghost icon', width = '240px' }: Props = $props();
  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();
  let panel: HTMLDivElement | undefined = $state();
  let btn: HTMLButtonElement | undefined = $state();

  function items(): HTMLElement[] {
    return Array.from(panel?.querySelectorAll<HTMLElement>('[role=menuitem],[role=menuitemradio]:not([disabled])') ?? []);
  }

  async function show(focusFirst = false) {
    open = true;
    await tick();
    if (focusFirst) items()[0]?.focus();
  }
  function close(refocus = true) {
    open = false;
    if (refocus) btn?.focus();
  }

  function onDocClick(e: MouseEvent) {
    if (open && root && !root.contains(e.target as Node)) close(false);
  }

  function onKey(e: KeyboardEvent) {
    if (!open) {
      if (e.key === 'ArrowDown' && e.target === btn) {
        e.preventDefault();
        void show(true);
      }
      return;
    }
    const list = items();
    const i = list.indexOf(document.activeElement as HTMLElement);
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      list[(i + 1) % list.length]?.focus();
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      list[(i - 1 + list.length) % list.length]?.focus();
    } else if (e.key === 'Tab') {
      close(false);
    }
  }
</script>

<svelte:document onclick={onDocClick} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="menu-root" bind:this={root} onkeydown={onKey}>
  <button
    bind:this={btn}
    class={buttonClass}
    aria-haspopup="menu"
    aria-expanded={open}
    aria-label={label}
    title={label}
    onclick={() => (open ? close() : show(false))}
  >
    {@render trigger()}
  </button>
  {#if open}
    <div
      class="menu-panel {align} {placement}"
      role="menu"
      tabindex="-1"
      aria-label={label}
      bind:this={panel}
      style:width
    >
      {@render children(() => close())}
    </div>
  {/if}
</div>

<style>
  .menu-root {
    position: relative;
    display: inline-flex;
  }
  .menu-panel {
    position: absolute;
    z-index: 200;
    top: calc(100% + 6px);
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow-lg);
    padding: var(--sp-1);
    animation: menu-in var(--dur-fast) var(--ease);
    max-height: 70vh;
    overflow: auto;
  }
  .menu-panel.top {
    top: auto;
    bottom: calc(100% + 6px);
  }
  .menu-panel.right {
    right: 0;
  }
  .menu-panel.left {
    left: 0;
  }
  @keyframes menu-in {
    from {
      opacity: 0;
      transform: translateY(-4px);
    }
  }
  .menu-panel :global(.menu-item) {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    width: 100%;
    padding: 8px 10px;
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--fs-md);
    text-align: left;
    border-radius: var(--r-sm);
    cursor: pointer;
    text-decoration: none;
  }
  .menu-panel :global(.menu-item:hover),
  .menu-panel :global(.menu-item:focus-visible) {
    background: var(--bg-hover);
    outline: none;
    text-decoration: none;
  }
  .menu-panel :global(.menu-item.danger) {
    color: var(--danger);
  }
  .menu-panel :global(.menu-item svg) {
    color: var(--text-3);
    flex-shrink: 0;
  }
  .menu-panel :global(.menu-sep) {
    height: 1px;
    background: var(--border);
    margin: 4px 0;
  }
  .menu-panel :global(.menu-label) {
    padding: 6px 10px 4px;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
</style>
