<script lang="ts">
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import { sd } from './draft.svelte';
  import { app, isManaged } from '../../lib/stores/app.svelte';
  import { t } from '../../lib/i18n/index.svelte';
  import { Users, Lock, TriangleAlert } from '@lucide/svelte';

  const d = $derived(sd.draft!);
  const managed = $derived(isManaged('security.require_login'));
  const turningOn = $derived(d.security.require_login && !app.settings?.security.require_login);

  $effect(() => {
    sd.setClientError('security.session_days', d.security.session_days < 1 || d.security.session_days > 365 ? t('set.rangeError', { min: 1, max: 365 }) : null);
  });
</script>

<Section title={t('set.sec.loginTitle')} description={t('set.sec.loginDesc')}>
  <Field label={t('set.sec.access')} managed={managed}>
    <div class="choices" role="radiogroup" aria-label={t('set.sec.access')}>
      <button
        type="button"
        class="choice"
        role="radio"
        aria-checked={!d.security.require_login}
        disabled={managed}
        onclick={() => (d.security.require_login = false)}
      >
        <span class="ic"><Users size={20} /></span>
        <span class="tx">
          <span class="tt">{t('set.sec.openTitle')}</span>
          <span class="ds">{t('set.sec.openDesc')}</span>
        </span>
      </button>
      <button
        type="button"
        class="choice"
        role="radio"
        aria-checked={d.security.require_login}
        disabled={managed}
        onclick={() => (d.security.require_login = true)}
      >
        <span class="ic"><Lock size={20} /></span>
        <span class="tx">
          <span class="tt">{t('set.sec.loginTitleOpt')}</span>
          <span class="ds">{t('set.sec.loginOptDesc')}</span>
        </span>
      </button>
    </div>
  </Field>
  {#if turningOn}
    <div class="warn small" role="note">
      <TriangleAlert size={16} />
      <span>{t('set.sec.turnOnHint')} <a href="/settings/users">{t('set.nav.users')}</a></span>
    </div>
  {/if}
  <div class="grid-2">
    <Field label={t('set.sec.sessionDays')} for="sec-days" help={t('set.sec.sessionDaysHelp')} managed={isManaged('security.session_days')} error={sd.error('security.session_days')}>
      <input id="sec-days" type="number" min="1" max="365" class="input" bind:value={d.security.session_days} disabled={isManaged('security.session_days') || !d.security.require_login} />
    </Field>
  </div>
</Section>

<style>
  .choices {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: var(--sp-3);
  }
  .choice {
    display: flex;
    gap: var(--sp-3);
    align-items: flex-start;
    text-align: left;
    padding: var(--sp-4);
    border: 1.5px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-elev);
    color: var(--text);
    font: inherit;
    cursor: pointer;
    transition: border-color var(--dur-fast), background var(--dur-fast);
  }
  .choice:hover:not(:disabled) {
    border-color: var(--border-strong);
  }
  .choice[aria-checked='true'] {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 55%, var(--bg-elev));
  }
  .choice:disabled {
    cursor: not-allowed;
    opacity: 0.7;
  }
  .ic {
    width: 36px;
    height: 36px;
    border-radius: 10px;
    display: grid;
    place-items: center;
    background: var(--bg-sunken);
    color: var(--text-2);
    flex-shrink: 0;
  }
  .choice[aria-checked='true'] .ic {
    background: var(--accent);
    color: #fff;
  }
  .tx {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .tt {
    font-weight: 600;
  }
  .ds {
    font-size: var(--fs-sm);
    color: var(--text-3);
    line-height: 1.45;
  }
  .warn {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    padding: var(--sp-3);
    border-radius: var(--r-md);
    background: var(--warning-soft);
    color: var(--warning-soft-text);
  }
  .warn :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }
  .small {
    font-size: var(--fs-sm);
  }
</style>
