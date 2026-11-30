<script lang="ts">
  import { live } from '../stores/live.svelte';
  import { t, fmtDuration } from '../i18n/index.svelte';
  import { regTone } from '../domain';

  let { accountId, compact = false }: { accountId: string | null; compact?: boolean } = $props();

  const status = $derived(accountId ? live.registrations.find((r) => r.account_id === accountId) : undefined);
  const state = $derived(status?.registration.state);
  const tone = $derived(state ? regTone(state) : 'off');

  const hint = $derived.by(() => {
    if (!status || state !== 'failed') return '';
    const code = status.registration.status_code;
    if (code === 401 || code === 403 || code === 407) return t('set.reg.hintAuth');
    if (code === 404) return t('set.reg.hintNotFound');
    if (code === 503 || code === 408 || code === 480) return t('set.reg.hintUnreachable');
    const r = (status.registration.reason ?? '').toLowerCase();
    if (!code || r.includes('timeout') || r.includes('timed out') || r.includes('unreachable') || r.includes('dns'))
      return t('set.reg.hintUnreachable');
    return '';
  });
</script>

<div class="rs" class:compact role="status" aria-live="polite">
  {#if !accountId}
    <span class="dot"></span>
    <span class="txt muted">{t('set.reg.notSaved')}</span>
  {:else if !status}
    <span class="dot"></span>
    <span class="txt muted">{t('set.reg.unknown')}</span>
  {:else}
    <span class="dot {tone === 'off' ? '' : tone}"></span>
    <div class="body">
      <span class="txt" class:bad={tone === 'bad'} class:ok={tone === 'ok'}>
        {t(`reg.state.${status.registration.state}`)}
        {#if state === 'registered' && status.registration.expires_in_secs && !compact}
          <span class="muted"> · {t('reg.renewsIn', { d: fmtDuration(status.registration.expires_in_secs) })}</span>
        {/if}
      </span>
      {#if state === 'failed' && !compact}
        {#if status.registration.reason || status.registration.status_code}
          <span class="reason">
            {status.registration.status_code ? `SIP ${status.registration.status_code}` : ''}{status.registration.status_code && status.registration.reason ? ' · ' : ''}{status.registration.reason ?? ''}
          </span>
        {/if}
        {#if hint}<span class="hint">{hint}</span>{/if}
      {/if}
    </div>
  {/if}
</div>

<style>
  .rs {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    font-size: var(--fs-md);
  }
  .rs .dot {
    margin-top: 6px;
  }
  .body {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .txt {
    font-weight: 560;
  }
  .txt.ok {
    color: var(--success);
  }
  .txt.bad {
    color: var(--danger);
  }
  .reason {
    font-size: var(--fs-sm);
    color: var(--text-3);
    font-family: var(--font-mono);
  }
  .hint {
    font-size: var(--fs-sm);
    color: var(--text-2);
  }
  .compact {
    font-size: var(--fs-sm);
  }
</style>
