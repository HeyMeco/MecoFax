<script lang="ts">
  // Single-line template input with click-to-insert placeholder chips.
  import { tick } from 'svelte';

  interface Chip {
    token: string;
    label: string;
  }
  interface Props {
    value: string;
    chips: Chip[];
    id?: string;
    disabled?: boolean;
    placeholder?: string;
    ariaLabel?: string;
  }
  let { value = $bindable(), chips, id, disabled = false, placeholder, ariaLabel }: Props = $props();
  let input: HTMLInputElement | undefined = $state();
  let sel: [number, number] | null = null;

  function remember() {
    if (input) sel = [input.selectionStart ?? value.length, input.selectionEnd ?? value.length];
  }
  async function insert(token: string) {
    const [s, e] = sel ?? [value.length, value.length];
    value = value.slice(0, s) + token + value.slice(e);
    await tick();
    const pos = s + token.length;
    input?.focus();
    input?.setSelectionRange(pos, pos);
    sel = [pos, pos];
  }
</script>

<input
  bind:this={input}
  {id}
  class="input mono"
  bind:value
  {disabled}
  {placeholder}
  aria-label={ariaLabel}
  onkeyup={remember}
  onclick={remember}
  oninput={remember}
  spellcheck="false"
/>
<div class="chips">
  {#each chips as c (c.token)}
    <button type="button" class="chip" {disabled} title={c.token} onmousedown={(e) => e.preventDefault()} onclick={() => insert(c.token)}>+ {c.label}</button>
  {/each}
</div>

<style>
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 8px;
  }
  .chip {
    height: 24px;
    padding: 0 9px;
    border-radius: var(--r-full);
    border: 1px dashed var(--border-strong);
    background: var(--bg-elev);
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  .chip:hover:not(:disabled) {
    border-color: var(--accent);
    color: var(--accent-soft-text);
    background: var(--accent-soft);
  }
</style>
