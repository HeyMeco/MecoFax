<script lang="ts">
  interface Props {
    checked: boolean;
    label?: string;
    description?: string;
    disabled?: boolean;
    id?: string;
    onchange?: (v: boolean) => void;
    size?: 'sm' | 'md';
  }
  let { checked = $bindable(), label, description, disabled = false, id, onchange, size = 'md' }: Props = $props();
  const fallbackId = `sw-${Math.random().toString(36).slice(2, 8)}`;
  const uid = $derived(id ?? fallbackId);

  function toggle() {
    if (disabled) return;
    checked = !checked;
    onchange?.(checked);
  }
</script>

<div class="switch-row" class:disabled>
  <button
    type="button"
    role="switch"
    id={uid}
    class="switch {size}"
    aria-checked={checked}
    aria-labelledby={label ? `${uid}-l` : undefined}
    aria-describedby={description ? `${uid}-d` : undefined}
    {disabled}
    onclick={toggle}
  >
    <span class="thumb"></span>
  </button>
  {#if label || description}
    <div class="text">
      {#if label}<label id="{uid}-l" for={uid} class="lbl">{label}</label>{/if}
      {#if description}<div id="{uid}-d" class="desc">{description}</div>{/if}
    </div>
  {/if}
</div>

<style>
  .switch-row {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-3);
  }
  .switch-row.disabled {
    opacity: 0.6;
  }
  .switch {
    position: relative;
    flex-shrink: 0;
    width: 40px;
    height: 24px;
    border-radius: var(--r-full);
    border: 0;
    padding: 0;
    background: var(--border-strong);
    cursor: pointer;
    transition: background var(--dur) var(--ease);
  }
  .switch.sm {
    width: 32px;
    height: 20px;
  }
  .switch[aria-checked='true'] {
    background: var(--accent);
  }
  .switch:disabled {
    cursor: not-allowed;
  }
  .thumb {
    position: absolute;
    top: 3px;
    left: 3px;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 1px 3px rgb(0 0 0 / 0.25);
    transition: transform var(--dur) var(--ease);
  }
  .sm .thumb {
    width: 14px;
    height: 14px;
  }
  .switch[aria-checked='true'] .thumb {
    transform: translateX(16px);
  }
  .switch.sm[aria-checked='true'] .thumb {
    transform: translateX(12px);
  }
  .text {
    min-width: 0;
    padding-top: 1px;
  }
  .lbl {
    font-weight: 560;
    font-size: var(--fs-md);
    cursor: pointer;
    display: block;
  }
  .desc {
    color: var(--text-3);
    font-size: var(--fs-sm);
    margin-top: 2px;
  }
</style>
