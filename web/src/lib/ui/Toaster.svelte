<script lang="ts">
  import { toasts, dismiss, pauseToast, resumeToast } from '../stores/toast.svelte';
  import { CircleCheck, CircleAlert, Info, TriangleAlert, Printer, X } from '@lucide/svelte';
  import { t } from '../i18n/index.svelte';
  import { navigate } from '../router.svelte';
  import { fly } from 'svelte/transition';
</script>

<div class="toaster" role="region" aria-label={t('a11y.notifications')}>
  {#each toasts.items as item (item.id)}
    <div
      class="toast {item.kind}"
      role={item.kind === 'error' ? 'alert' : 'status'}
      in:fly={{ y: 16, duration: 200 }}
      out:fly={{ x: 40, duration: 160 }}
      onmouseenter={() => pauseToast(item.id)}
      onmouseleave={() => resumeToast(item.id)}
      onfocusin={() => pauseToast(item.id)}
    >
      <span class="ico" aria-hidden="true">
        {#if item.kind === 'success'}<CircleCheck size={18} />
        {:else if item.kind === 'error'}<CircleAlert size={18} />
        {:else if item.kind === 'warning'}<TriangleAlert size={18} />
        {:else if item.kind === 'fax'}<Printer size={18} />
        {:else}<Info size={18} />{/if}
      </span>
      <div class="content">
        {#if item.href}
          <button
            class="title linklike"
            onclick={() => {
              navigate(item.href!);
              dismiss(item.id);
            }}>{item.title}</button
          >
        {:else}
          <div class="title">{item.title}</div>
        {/if}
        {#if item.message}<div class="msg">{item.message}</div>{/if}
      </div>
      {#if item.action}
        <button
          class="btn sm subtle action"
          onclick={() => {
            item.action!.run();
            dismiss(item.id);
          }}>{item.action.label}</button
        >
      {/if}
      <button class="btn ghost icon sm x" aria-label={t('common.dismiss')} onclick={() => dismiss(item.id)}><X size={16} /></button>
    </div>
  {/each}
</div>

<style>
  .toaster {
    position: fixed;
    right: var(--sp-4);
    bottom: var(--sp-4);
    z-index: 1000;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    width: min(400px, calc(100vw - 2 * var(--sp-4)));
    pointer-events: none;
  }
  .toast {
    pointer-events: auto;
    display: flex;
    align-items: flex-start;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-3) var(--sp-3) var(--sp-4);
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow-lg);
    border-left: 4px solid var(--info);
  }
  .toast.success {
    border-left-color: var(--success);
  }
  .toast.error {
    border-left-color: var(--danger);
  }
  .toast.warning {
    border-left-color: var(--warning);
  }
  .toast.fax {
    border-left-color: var(--accent);
  }
  .ico {
    margin-top: 1px;
    color: var(--info);
    display: flex;
  }
  .success .ico {
    color: var(--success);
  }
  .error .ico {
    color: var(--danger);
  }
  .warning .ico {
    color: var(--warning);
  }
  .fax .ico {
    color: var(--accent);
  }
  .content {
    flex: 1;
    min-width: 0;
  }
  .title {
    font-weight: 600;
    font-size: var(--fs-md);
  }
  .linklike {
    background: none;
    border: 0;
    padding: 0;
    color: inherit;
    font: inherit;
    font-weight: 600;
    font-size: var(--fs-md);
    cursor: pointer;
    text-align: left;
  }
  .linklike:hover {
    text-decoration: underline;
  }
  .msg {
    color: var(--text-2);
    font-size: var(--fs-sm);
    margin-top: 2px;
  }
  .action {
    align-self: center;
  }
  .x {
    margin: -2px -2px 0 0;
    color: var(--text-3);
  }
  @media (max-width: 560px) {
    .toaster {
      left: var(--sp-3);
      right: var(--sp-3);
      bottom: calc(var(--sp-3) + env(safe-area-inset-bottom));
      width: auto;
    }
  }
</style>
