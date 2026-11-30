<script lang="ts">
  import { sd } from './draft.svelte';
  import { t } from '../../lib/i18n/index.svelte';
  import { fly } from 'svelte/transition';
  import { CircleAlert } from '@lucide/svelte';
</script>

{#if sd.dirty}
  <div class="savebar" role="region" aria-label={t('common.unsavedChanges')} transition:fly={{ y: 24, duration: 180 }}>
    <span class="msg">
      <CircleAlert size={16} />
      {sd.hasClientErrors ? t('set.fixErrors') : t('common.unsavedChanges')}
    </span>
    <span class="spacer"></span>
    <button class="btn" onclick={() => sd.reset()} disabled={sd.saving}>{t('common.discard')}</button>
    <button class="btn primary" onclick={() => sd.save()} disabled={sd.saving || sd.hasClientErrors}>
      {sd.saving ? t('common.saving') : t('common.save')}
    </button>
  </div>
{/if}

<style>
  .savebar {
    position: sticky;
    bottom: var(--sp-4);
    z-index: 30;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    flex-wrap: wrap;
    margin-top: var(--sp-5);
    padding: var(--sp-3) var(--sp-3) var(--sp-3) var(--sp-4);
    background: var(--bg-elev);
    border: 1px solid var(--border-strong);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow-lg);
  }
  .msg {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-weight: 560;
    font-size: var(--fs-md);
  }
  .msg :global(svg) {
    color: var(--warning);
  }
  @media (max-width: 640px) {
    .savebar {
      bottom: calc(var(--sp-3) + 72px);
    }
  }
</style>
