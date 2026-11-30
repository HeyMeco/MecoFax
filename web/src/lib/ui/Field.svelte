<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Lock } from '@lucide/svelte';
  import { t } from '../i18n/index.svelte';

  interface Props {
    label?: string;
    for?: string;
    help?: string;
    error?: string | null;
    managed?: boolean;
    optional?: boolean;
    children: Snippet;
    aside?: Snippet;
    class?: string;
  }
  let { label, for: htmlFor, help, error, managed = false, optional = false, children, aside, class: cls = '' }: Props = $props();
</script>

<div class="field {cls}">
  {#if label}
    <div class="head">
      <label class="label" for={htmlFor}>
        {label}
        {#if optional}<span class="opt">{t('common.optional')}</span>{/if}
      </label>
      {#if managed}
        <span class="badge outline managed" title={t('settings.managedHint')}><Lock size={11} /> {t('settings.managed')}</span>
      {/if}
      {#if aside}<div class="aside">{@render aside()}</div>{/if}
    </div>
  {/if}
  {@render children()}
  {#if error}
    <div class="error-text" role="alert">{error}</div>
  {:else if help}
    <div class="help">{help}</div>
  {/if}
</div>

<style>
  .field {
    min-width: 0;
  }
  .head {
    display: flex;
    align-items: baseline;
    gap: var(--sp-2);
  }
  .head .label {
    flex: 0 1 auto;
  }
  .opt {
    font-weight: 400;
    color: var(--text-3);
    font-size: var(--fs-sm);
    margin-left: 4px;
  }
  .managed {
    height: 20px;
    font-weight: 500;
    color: var(--text-3);
  }
  .aside {
    margin-left: auto;
  }
</style>
