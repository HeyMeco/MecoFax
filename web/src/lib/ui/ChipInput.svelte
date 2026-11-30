<script lang="ts">
  import { X } from '@lucide/svelte';
  import { t } from '../i18n/index.svelte';

  interface Props {
    values: string[];
    placeholder?: string;
    validate?: (v: string) => string | null;
    id?: string;
    disabled?: boolean;
    mono?: boolean;
    onchange?: (v: string[]) => void;
    ariaLabel?: string;
  }
  let { values = $bindable(), placeholder, validate, id, disabled = false, mono = false, onchange, ariaLabel }: Props = $props();
  let text = $state('');
  let error = $state<string | null>(null);
  let input: HTMLInputElement | undefined = $state();

  function commit(): boolean {
    const parts = text
      .split(/[,;\n]/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (!parts.length) return false;
    for (const p of parts) {
      const err = validate?.(p) ?? null;
      if (err) {
        error = err;
        return false;
      }
    }
    const next = [...values];
    for (const p of parts) if (!next.includes(p)) next.push(p);
    values = next;
    onchange?.(next);
    text = '';
    error = null;
    return true;
  }

  function remove(i: number) {
    const next = values.filter((_, j) => j !== i);
    values = next;
    onchange?.(next);
    input?.focus();
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === ',' || e.key === ';') {
      if (text.trim()) {
        e.preventDefault();
        commit();
      }
    } else if (e.key === 'Backspace' && !text && values.length) {
      remove(values.length - 1);
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="chips input" class:disabled aria-invalid={!!error} onclick={() => input?.focus()}>
  {#each values as v, i (v)}
    <span class="chip" class:mono>
      {v}
      {#if !disabled}
        <button type="button" aria-label={t('common.removeItem', { item: v })} onclick={() => remove(i)}><X size={12} /></button>
      {/if}
    </span>
  {/each}
  <input
    bind:this={input}
    {id}
    class:mono
    bind:value={text}
    {disabled}
    aria-label={ariaLabel}
    placeholder={values.length ? '' : placeholder}
    onkeydown={onKey}
    onblur={() => text.trim() && commit()}
    oninput={() => (error = null)}
  />
</div>
{#if error}<div class="error-text">{error}</div>{/if}

<style>
  .chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    height: auto;
    min-height: 38px;
    padding: 4px 6px;
    cursor: text;
  }
  .chips:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 22%, transparent);
  }
  .chips.disabled {
    background: var(--bg-sunken);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 26px;
    padding: 0 4px 0 10px;
    border-radius: var(--r-full);
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    font-size: var(--fs-md);
    max-width: 100%;
  }
  .chip.mono {
    font-family: var(--font-mono);
    font-size: var(--fs-sm);
  }
  .chip button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    border: 0;
    border-radius: 50%;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
    padding: 0;
  }
  .chip button:hover {
    background: var(--bg-active);
    color: var(--text);
  }
  input {
    flex: 1;
    min-width: 120px;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
    font: inherit;
    height: 28px;
    padding: 0 4px;
  }
  input.mono {
    font-family: var(--font-mono);
    font-size: var(--fs-md);
  }
</style>
