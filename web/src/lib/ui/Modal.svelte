<script lang="ts">
  import type { Snippet } from 'svelte';
  import { X } from '@lucide/svelte';
  import { t } from '../i18n/index.svelte';

  interface Props {
    open: boolean;
    title?: string;
    description?: string;
    size?: 'sm' | 'md' | 'lg' | 'xl' | 'full';
    onclose?: () => void;
    children: Snippet;
    footer?: Snippet;
    header?: Snippet;
    /** Prevent closing via backdrop/Esc (e.g. while saving). */
    persistent?: boolean;
    bodyClass?: string;
  }
  let {
    open = $bindable(),
    title,
    description,
    size = 'md',
    onclose,
    children,
    footer,
    header,
    persistent = false,
    bodyClass = '',
  }: Props = $props();

  let dialog: HTMLDialogElement | undefined = $state();
  const id = `dlg-${Math.random().toString(36).slice(2, 8)}`;

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) {
      dialog.showModal();
      // Avoid a focus ring on the close button: focus [autofocus] if present, else the dialog itself.
      const d = dialog;
      queueMicrotask(() => {
        const af = d.querySelector<HTMLElement>('[autofocus]');
        if (af) af.focus();
        else d.focus();
      });
    } else if (!open && dialog.open) {
      dialog.close();
    }
  });

  function close() {
    if (persistent) return;
    open = false;
    onclose?.();
  }

  function onCancel(e: Event) {
    e.preventDefault();
    close();
  }

  function onBackdrop(e: MouseEvent) {
    if (e.target === dialog) close();
  }
</script>

<dialog
  bind:this={dialog}
  class="modal {size}"
  tabindex="-1"
  aria-labelledby={title ? `${id}-t` : undefined}
  aria-describedby={description ? `${id}-d` : undefined}
  oncancel={onCancel}
  onmousedown={onBackdrop}
>
  {#if open}
    <div class="inner">
      {#if header}
        {@render header()}
      {:else if title}
        <header>
          <div>
            <h2 id="{id}-t">{title}</h2>
            {#if description}<p id="{id}-d" class="desc">{description}</p>{/if}
          </div>
          <button class="btn ghost icon sm close" onclick={close} aria-label={t('common.close')} disabled={persistent}>
            <X size={18} />
          </button>
        </header>
      {/if}
      <div class="body {bodyClass}">
        {@render children()}
      </div>
      {#if footer}
        <footer>{@render footer()}</footer>
      {/if}
    </div>
  {/if}
</dialog>

<style>
  .modal {
    outline: none;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--r-xl);
    background: var(--bg-elev);
    color: var(--text);
    box-shadow: var(--shadow-lg);
    width: min(520px, calc(100vw - 24px));
    max-height: min(88vh, 900px);
    overflow: hidden;
  }
  .modal.sm {
    width: min(420px, calc(100vw - 24px));
  }
  .modal.lg {
    width: min(760px, calc(100vw - 24px));
  }
  .modal.xl {
    width: min(1080px, calc(100vw - 24px));
  }
  .modal.full {
    width: calc(100vw - 32px);
    height: calc(100vh - 32px);
    max-height: none;
  }
  .modal[open] {
    animation: pop var(--dur) var(--ease);
    display: flex;
  }
  .modal::backdrop {
    background: var(--overlay);
    backdrop-filter: blur(2px);
    animation: fade var(--dur) var(--ease);
  }
  .inner {
    display: flex;
    flex-direction: column;
    width: 100%;
    max-height: inherit;
    min-height: 0;
  }
  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--sp-3);
    padding: var(--sp-5) var(--sp-5) var(--sp-3);
  }
  header h2 {
    font-size: var(--fs-lg);
  }
  .desc {
    color: var(--text-3);
    font-size: var(--fs-md);
    margin-top: 4px;
  }
  .close {
    margin: -4px -6px 0 0;
  }
  .body {
    padding: var(--sp-2) var(--sp-5) var(--sp-5);
    overflow: auto;
    flex: 1;
    min-height: 0;
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
    flex-wrap: wrap;
    padding: var(--sp-3) var(--sp-5);
    border-top: 1px solid var(--border);
    background: var(--surface-2);
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: translateY(8px) scale(0.98);
    }
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  @media (max-width: 560px) {
    .modal:not(.full) {
      margin: auto auto 0;
      width: 100vw;
      max-width: 100vw;
      border-radius: var(--r-xl) var(--r-xl) 0 0;
      max-height: 92vh;
    }
  }
</style>
