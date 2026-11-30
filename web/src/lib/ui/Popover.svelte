<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    trigger: Snippet;
    children: Snippet<[() => void]>;
    label: string;
    align?: 'left' | 'right';
    width?: string;
    buttonClass?: string;
    hover?: boolean;
  }
  let { trigger, children, label, align = 'right', width = '320px', buttonClass = 'btn ghost', hover = false }: Props = $props();
  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();
  let btn: HTMLButtonElement | undefined = $state();
  let hoverTimer: ReturnType<typeof setTimeout> | null = null;
  const id = `pop-${Math.random().toString(36).slice(2, 8)}`;

  function close() {
    open = false;
  }
  function onDoc(e: MouseEvent) {
    if (open && root && !root.contains(e.target as Node)) open = false;
  }
  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape' && open) {
      e.stopPropagation();
      open = false;
      btn?.focus();
    }
  }
  function enter() {
    if (!hover) return;
    if (hoverTimer) clearTimeout(hoverTimer);
    hoverTimer = setTimeout(() => (open = true), 150);
  }
  function leave() {
    if (!hover) return;
    if (hoverTimer) clearTimeout(hoverTimer);
    hoverTimer = setTimeout(() => (open = false), 250);
  }
</script>

<svelte:document onclick={onDoc} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="pop-root" bind:this={root} onkeydown={onKey} onmouseenter={enter} onmouseleave={leave}>
  <button
    bind:this={btn}
    class={buttonClass}
    aria-expanded={open}
    aria-controls={id}
    aria-label={label}
    title={hover ? undefined : label}
    onclick={() => (open = !open)}
  >
    {@render trigger()}
  </button>
  {#if open}
    <div class="pop {align}" id={id} role="dialog" aria-label={label} style:width>
      {@render children(close)}
    </div>
  {/if}
</div>

<style>
  .pop-root {
    position: relative;
    display: inline-flex;
  }
  .pop {
    position: absolute;
    top: calc(100% + 8px);
    z-index: 200;
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow-lg);
    animation: pin var(--dur-fast) var(--ease);
    max-width: calc(100vw - 24px);
    max-height: 75vh;
    overflow: auto;
  }
  .pop.right {
    right: 0;
  }
  .pop.left {
    left: 0;
  }
  @keyframes pin {
    from {
      opacity: 0;
      transform: translateY(-4px);
    }
  }
  @media (max-width: 560px) {
    .pop {
      position: fixed;
      top: calc(var(--topbar-h) + 4px);
      left: 12px !important;
      right: 12px !important;
      width: auto !important;
    }
  }
</style>
