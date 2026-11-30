<script lang="ts">
  import Modal from '../../lib/ui/Modal.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import type { OkMessage, SipAccount } from '../../lib/api/types';
  import { api } from '../../lib/api/client';
  import { t } from '../../lib/i18n/index.svelte';
  import { errorText } from '../../lib/domain';
  import { isValidNumber } from '../../lib/util/phone';
  import { PhoneCall, CircleCheck, CircleX, LoaderCircle } from '@lucide/svelte';

  interface Props {
    open: boolean;
    accounts: SipAccount[];
    accountId?: string | null;
  }
  let { open = $bindable(), accounts, accountId = null }: Props = $props();

  let acc = $state('');
  let number = $state('');
  let busy = $state(false);
  let result = $state<OkMessage | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    if (open) {
      acc = accountId ?? accounts.find((a) => a.enabled)?.id ?? accounts[0]?.id ?? '';
      result = null;
      error = null;
    }
  });

  const numberOk = $derived(isValidNumber(number));

  async function run() {
    if (!acc || !numberOk) return;
    busy = true;
    result = null;
    error = null;
    try {
      result = await api.post<OkMessage>('/system/test-call', { account_id: acc, number: number.trim() });
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  function infoRows(info: Record<string, unknown> | undefined): [string, string][] {
    if (!info) return [];
    return Object.entries(info)
      .filter(([, v]) => v !== null && v !== undefined && v !== '')
      .map(([k, v]) => [k, typeof v === 'boolean' ? (v ? t('common.yes') : t('common.no')) : String(v)]);
  }
</script>

<Modal bind:open size="md" title={t('set.test.title')} description={t('set.test.desc')} persistent={busy}>
  <div class="stack">
    {#if accounts.length > 1}
      <Field label={t('set.test.account')} for="tc-acc">
        <select id="tc-acc" class="select" bind:value={acc} disabled={busy}>
          {#each accounts as a (a.id)}
            <option value={a.id}>{a.name}</option>
          {/each}
        </select>
      </Field>
    {/if}
    <Field label={t('set.test.number')} for="tc-num" help={t('set.test.numberHelp')}>
      <input
        id="tc-num"
        class="input mono"
        bind:value={number}
        inputmode="tel"
        placeholder="+49 30 1234567"
        disabled={busy}
        onkeydown={(e) => e.key === 'Enter' && run()}
      />
    </Field>

    {#if busy}
      <div class="res busy" role="status">
        <LoaderCircle size={22} class="spin" />
        <div>
          <div class="tt">{t('set.test.calling')}</div>
          <div class="muted small">{t('set.test.callingDesc')}</div>
        </div>
      </div>
    {:else if result}
      <div class="res" class:ok={result.ok} class:bad={!result.ok} role="status">
        {#if result.ok}<CircleCheck size={22} />{:else}<CircleX size={22} />{/if}
        <div class="grow">
          <div class="tt">{result.ok ? t('set.test.ok') : t('set.test.failed')}</div>
          {#if result.message}<div class="small">{result.message}</div>{/if}
          {#if infoRows(result.info).length}
            <dl>
              {#each infoRows(result.info) as [k, v] (k)}
                <dt>{k.replace(/_/g, ' ')}</dt>
                <dd class="mono">{v}</dd>
              {/each}
            </dl>
          {/if}
        </div>
      </div>
    {:else if error}
      <div class="res bad" role="alert"><CircleX size={22} /><div class="small">{error}</div></div>
    {/if}
  </div>
  {#snippet footer()}
    <button class="btn" onclick={() => (open = false)} disabled={busy}>{t('common.close')}</button>
    <button class="btn primary" onclick={run} disabled={busy || !numberOk || !acc}>
      <PhoneCall size={16} />
      {result || error ? t('set.test.again') : t('set.test.start')}
    </button>
  {/snippet}
</Modal>

<style>
  .res {
    display: flex;
    gap: var(--sp-3);
    align-items: flex-start;
    padding: var(--sp-4);
    border-radius: var(--r-lg);
    background: var(--surface-2);
    border: 1px solid var(--border);
  }
  .res.ok {
    background: var(--success-soft);
    color: var(--success-soft-text);
    border-color: transparent;
  }
  .res.bad {
    background: var(--danger-soft);
    color: var(--danger-soft-text);
    border-color: transparent;
  }
  .res :global(svg) {
    flex-shrink: 0;
  }
  .res :global(.spin) {
    animation: spin 1s linear infinite;
    color: var(--accent);
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .tt {
    font-weight: 650;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .small {
    font-size: var(--fs-sm);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 2px 12px;
    margin: var(--sp-2) 0 0;
    font-size: var(--fs-sm);
  }
  dt {
    text-transform: capitalize;
    opacity: 0.8;
  }
  dd {
    margin: 0;
  }
</style>
