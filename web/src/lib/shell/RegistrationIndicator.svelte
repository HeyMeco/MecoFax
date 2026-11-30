<script lang="ts">
  import Popover from '../ui/Popover.svelte';
  import { live } from '../stores/live.svelte';
  import { app } from '../stores/app.svelte';
  import { t, fmtDuration } from '../i18n/index.svelte';
  import { regTone } from '../domain';
  import { api } from '../api/client';
  import type { SipAccount } from '../api/types';
  import { Phone } from '@lucide/svelte';

  let accounts = $state<SipAccount[]>([]);
  async function loadAccounts() {
    try {
      const r = await api.list<SipAccount>('/sip/accounts');
      accounts = r.items;
    } catch {
      /* ignore */
    }
  }
  $effect(() => {
    void live.registrations.length;
    void loadAccounts();
  });

  const summary = $derived(live.regSummary);
  const label = $derived(
    summary === 'ok' ? t('reg.allOk') : summary === 'warn' ? t('reg.connecting') : summary === 'bad' ? t('reg.problem') : t('reg.none'),
  );
  function name(id: string) {
    return accounts.find((a) => a.id === id)?.name ?? id;
  }
</script>

<Popover label={label} width="340px" buttonClass="btn ghost reg-btn" hover>
  {#snippet trigger()}
    <span class="dot {summary === 'none' ? '' : summary}"></span>
    <span class="reg-text">{label}</span>
  {/snippet}
  {#snippet children(close)}
    <div class="reg-pop">
      <div class="head">{t('reg.title')}</div>
      {#if live.registrations.length === 0}
        <p class="muted small">{t('reg.noneText')}</p>
        {#if app.isAdmin}
          <a class="btn primary sm" href="/settings/lines" onclick={close}>{t('reg.setup')}</a>
        {/if}
      {:else}
        <ul>
          {#each live.registrations as r (r.account_id)}
            {@const tone = regTone(r.registration.state)}
            <li>
              <span class="dot {tone === 'off' ? '' : tone}"></span>
              <div class="info">
                <div class="nm">{name(r.account_id)}</div>
                <div class="st small">
                  {t(`reg.state.${r.registration.state}`)}
                  {#if r.registration.state === 'registered' && r.registration.expires_in_secs}
                    · {t('reg.renewsIn', { d: fmtDuration(r.registration.expires_in_secs) })}
                  {/if}
                </div>
                {#if r.registration.reason}
                  <div class="reason small">
                    {r.registration.status_code ? `${r.registration.status_code} · ` : ''}{r.registration.reason}
                  </div>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
        {#if app.isAdmin}
          <a class="manage small" href="/settings/lines" onclick={close}><Phone size={14} /> {t('reg.manage')}</a>
        {/if}
      {/if}
    </div>
  {/snippet}
</Popover>

<style>
  :global(.reg-btn) {
    gap: 8px !important;
    padding: 0 10px !important;
    font-weight: 500 !important;
    color: var(--text-2) !important;
  }
  .reg-text {
    font-size: var(--fs-sm);
  }
  @media (max-width: 900px) {
    .reg-text {
      display: none;
    }
  }
  .reg-pop {
    padding: var(--sp-4);
  }
  .head {
    font-weight: 650;
    margin-bottom: var(--sp-3);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  li {
    display: flex;
    gap: var(--sp-3);
    align-items: flex-start;
  }
  li .dot {
    margin-top: 7px;
  }
  .nm {
    font-weight: 560;
  }
  .st {
    color: var(--text-2);
  }
  .reason {
    color: var(--danger);
  }
  .manage {
    display: inline-flex;
    gap: 6px;
    align-items: center;
    margin-top: var(--sp-4);
  }
  .small {
    font-size: var(--fs-sm);
  }
</style>
