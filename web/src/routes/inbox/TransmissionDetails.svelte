<script lang="ts">
  import type { TransmissionInfo } from '../../lib/api/types';
  import { t, fmtBitrate, fmtNumber } from '../../lib/i18n/index.svelte';
  import { transportLabel } from '../../lib/domain';
  import { toast } from '../../lib/stores/toast.svelte';
  import Modal from '../../lib/ui/Modal.svelte';
  import { ScrollText, Copy, CircleCheck, CircleMinus } from '@lucide/svelte';

  interface Props {
    info: TransmissionInfo;
  }
  let { info }: Props = $props();

  let logOpen = $state(false);

  function tRes(r: string): string {
    if (r === 'standard' || r === 'fine' || r === 'super_fine') return t(`res.${r}`);
    return r;
  }

  /** "V.17 14400" → "V.17"; the bit rate is shown separately. */
  const family = $derived(info.modulation?.replace(/\s*\d+$/, '') ?? null);
  const badPages = $derived((info.pages ?? []).filter((p) => p.bad_rows > 0));
  const log = $derived(info.log ?? []);

  function fmtT(ms: number): string {
    const s = ms / 1000;
    const m = Math.floor(s / 60);
    const rest = (s - m * 60).toFixed(3).padStart(6, '0');
    return `${String(m).padStart(2, '0')}:${rest}`;
  }

  function logText(): string {
    return log.map((l) => `${fmtT(l.t_ms)}  ${l.warn ? '! ' : ''}${l.text}`).join('\n');
  }

  async function copyLog() {
    try {
      await navigator.clipboard.writeText(logText());
      toast({ kind: 'success', title: t('viewer.logCopied') });
    } catch {
      /* clipboard unavailable: the text can still be selected */
    }
  }
</script>

<dl>
  <dt>{t('viewer.speed')}</dt>
  <dd>{fmtBitrate(info.bit_rate)}</dd>
  {#if family}
    <dt>{t('viewer.modulation')}</dt>
    <dd>{family}</dd>
  {/if}
  {#if info.v34}
    <dt>{t('viewer.superG3')}</dt>
    <dd>
      {#if info.v34 === 'used'}
        <span class="v34 ok"><CircleCheck size={14} /> {t('viewer.superG3Used')}</span>
      {:else}
        <span class="v34"><CircleMinus size={14} /> {t('viewer.superG3NotUsed')}</span>
      {/if}
    </dd>
    {#if info.v34 !== 'used'}
      <dd class="why">{t(`viewer.v34.${info.v34}`)}</dd>
    {/if}
  {/if}
  {#if info.fallbacks?.length}
    <dt>{t('viewer.fallbacks')}</dt>
    <dd>{info.fallbacks.join(' → ')}</dd>
  {/if}
  <dt>ECM</dt>
  <dd>{info.ecm == null ? '—' : info.ecm ? t('common.on') : t('common.off')}</dd>
  <dt>{t('viewer.resolution')}</dt>
  <dd>{info.resolution ? tRes(info.resolution) : '—'}</dd>
  <dt>{t('viewer.compression')}</dt>
  <dd>{info.compression ?? '—'}</dd>
  <dt>{t('viewer.transport')}</dt>
  <dd>{transportLabel(info.transport)}</dd>
  {#if info.codec}
    <dt>{t('viewer.codec')}</dt>
    <dd>G.711 {info.codec}</dd>
  {/if}
  {#if info.t38}
    <dt>{t('viewer.t38')}</dt>
    <dd>
      {t('viewer.t38Detail', { version: String(info.t38.version), rate: fmtBitrate(info.t38.max_bit_rate) })}
      <div class="sub">{info.t38.remote_initiated ? t('viewer.t38ByRemote') : t('viewer.t38ByUs')}</div>
      <div class="sub">{info.t38.rate_management} · {t('viewer.ecmCorrection')}: {info.t38.error_correction}</div>
    </dd>
  {/if}
  {#if info.pages?.length}
    <dt>{t('viewer.pageQuality')}</dt>
    <dd>
      {#if badPages.length === 0}
        {t('viewer.pagesClean', { n: info.pages.length })}
      {:else}
        {#each badPages as p (p.number)}
          <div class="warn">{t('viewer.pageBadRows', { n: p.number, rows: fmtNumber(p.bad_rows) })}</div>
        {/each}
      {/if}
    </dd>
  {/if}
  {#if info.remote_caps}
    <dt>{t('viewer.remoteCaps')}</dt>
    <dd>
      {[...info.remote_caps.modulations, info.remote_caps.v8 ? 'V.8/V.34' : null, info.remote_caps.ecm ? 'ECM' : null, ...info.remote_caps.compressions]
        .filter(Boolean)
        .join(', ')}
      {#if info.remote_caps.resolutions.length}<div class="sub">{info.remote_caps.resolutions.join(', ')}</div>{/if}
    </dd>
  {/if}
</dl>

<button class="btn sm logbtn" onclick={() => (logOpen = true)} disabled={log.length === 0} title={log.length === 0 ? t('viewer.noLog') : undefined}>
  <ScrollText size={15} />
  {log.length ? t('viewer.protocolLogN', { n: log.length }) : t('viewer.protocolLog')}
</button>

<Modal bind:open={logOpen} title={t('viewer.protocolLog')} description={t('viewer.protocolLogDesc')} size="lg">
  <div class="log" role="log">
    {#each log as l, i (i)}
      <div class="line" class:warn={l.warn}><span class="ts">{fmtT(l.t_ms)}</span><span class="tx">{l.text}</span></div>
    {/each}
  </div>
  {#snippet footer()}
    <button class="btn" onclick={copyLog}><Copy size={15} /> {t('viewer.copyLog')}</button>
    <button class="btn primary" onclick={() => (logOpen = false)}>{t('common.close')}</button>
  {/snippet}
</Modal>

<style>
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px var(--sp-3);
    margin: 0;
    font-size: var(--fs-md);
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
    text-align: right;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  dd.why {
    grid-column: 1 / -1;
    text-align: left;
    font-size: var(--fs-sm);
    color: var(--text-2);
    margin-top: -2px;
  }
  .sub {
    font-size: var(--fs-sm);
    color: var(--text-3);
  }
  .v34 {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-2);
  }
  .v34.ok {
    color: var(--success-soft-text);
  }
  .warn {
    color: var(--warning-soft-text);
  }
  .logbtn {
    margin-top: var(--sp-3);
    width: 100%;
    justify-content: center;
  }
  .log {
    font-family: var(--font-mono);
    font-size: var(--fs-sm);
    line-height: 1.5;
    max-height: 60vh;
    overflow: auto;
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    padding: var(--sp-2) var(--sp-3);
  }
  .line {
    display: flex;
    gap: var(--sp-3);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .line .ts {
    color: var(--text-3);
    flex-shrink: 0;
    user-select: none;
  }
  .line.warn .tx {
    color: var(--warning-soft-text);
  }
</style>
