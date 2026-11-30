<script lang="ts" generics="T extends string">
  interface Option {
    value: T;
    label: string;
    hint?: string;
  }
  interface Props {
    value: T;
    options: Option[];
    label?: string;
    disabled?: boolean;
    size?: 'sm' | 'md';
    onchange?: (v: T) => void;
    full?: boolean;
  }
  let { value = $bindable(), options, label, disabled = false, size = 'md', onchange, full = false }: Props = $props();

  let group: HTMLDivElement | undefined = $state();

  function select(v: T) {
    if (disabled) return;
    value = v;
    onchange?.(v);
  }

  function onKey(e: KeyboardEvent) {
    const idx = options.findIndex((o) => o.value === value);
    let next = idx;
    if (e.key === 'ArrowRight' || e.key === 'ArrowDown') next = (idx + 1) % options.length;
    else if (e.key === 'ArrowLeft' || e.key === 'ArrowUp') next = (idx - 1 + options.length) % options.length;
    else return;
    e.preventDefault();
    select(options[next].value);
    (group?.querySelectorAll<HTMLButtonElement>('[role=radio]')[next])?.focus();
  }
</script>

<div
  bind:this={group}
  class="seg {size}"
  class:full
  role="radiogroup"
  aria-label={label}
  aria-disabled={disabled}
  tabindex="-1"
  onkeydown={onKey}
>
  {#each options as o (o.value)}
    <button
      type="button"
      role="radio"
      aria-checked={o.value === value}
      tabindex={o.value === value ? 0 : -1}
      title={o.hint}
      {disabled}
      onclick={() => select(o.value)}>{o.label}</button
    >
  {/each}
</div>

<style>
  .seg {
    display: inline-flex;
    padding: 3px;
    gap: 2px;
    background: var(--bg-sunken);
    border-radius: var(--r-md);
    border: 1px solid var(--border);
    max-width: 100%;
    overflow-x: auto;
  }
  .seg.full {
    display: flex;
    width: 100%;
  }
  .seg.full button {
    flex: 1;
  }
  button {
    border: 0;
    background: transparent;
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-md);
    font-weight: 550;
    padding: 0 var(--sp-3);
    height: 30px;
    border-radius: calc(var(--r-md) - 3px);
    cursor: pointer;
    white-space: nowrap;
    transition:
      background var(--dur-fast),
      color var(--dur-fast);
  }
  .sm button {
    height: 26px;
    font-size: var(--fs-sm);
    padding: 0 var(--sp-2);
  }
  button:hover:not(:disabled) {
    color: var(--text);
  }
  button[aria-checked='true'] {
    background: var(--bg-elev);
    color: var(--text);
    box-shadow: var(--shadow-sm);
  }
  button:disabled {
    cursor: not-allowed;
    opacity: 0.6;
  }
</style>
