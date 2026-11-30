<script lang="ts">
  import Popover from '../ui/Popover.svelte';
  import { live } from '../stores/live.svelte';
  import { t } from '../i18n/index.svelte';
  import { jobFraction, phaseText, receptionFailureText, recipientDisplay } from '../domain';
  import type { LiveReceiving } from '../stores/live.svelte';
  import { formatNumber } from '../util/phone';
  import { ArrowUpRight, ArrowDownLeft } from '@lucide/svelte';

  // Running receptions first, then ones that just ended (shown briefly with their result).
  const receptions = $derived([...live.activeReceiving, ...live.receivingList.filter((r) => r.ended)]);
  const count = $derived(live.activeJobs.length + receptions.length);
  const running = $derived(live.activeJobs.length + live.activeReceiving.length > 0);
  const first = $derived(live.activeJobs[0]);
  const firstRecv = $derived(receptions[0]);
  const frac = $derived(first ? (jobFraction(first) ?? 0) : null);
  const failedOnly = $derived(!running && receptions.some((r) => r.ended && r.ended.status !== 'ok'));

  function who(r: LiveReceiving): string {
    return r.caller_name || formatNumber(r.caller_number) || t('inbox.unknownCaller');
  }
  function rxLine(r: LiveReceiving): string {
    if (r.ended) {
      if (r.ended.status === 'ok') return t('rx.result.ok', { pages: r.ended.pages });
      return `${t(`rx.result.${r.ended.status}`)} · ${receptionFailureText(r.ended)}`;
    }
    return r.progress.phase === 'transferring'
      ? t('phase.receivingPage', { page: r.progress.page ?? 1 })
      : t(`phase.${r.progress.phase}`);
  }
</script>

{#if count > 0}
  <Popover label={t('transfer.active', { n: count })} width="360px" buttonClass="btn ghost xfer-btn{failedOnly ? ' xfer-failed' : ''}">
    {#snippet trigger()}
      {#if running}<span class="pulse" aria-hidden="true"></span>{/if}
      <span class="xfer-text">
        {#if first}
          {t('transfer.sendingTo', { who: recipientDisplay(first.recipient) })}
        {:else if firstRecv?.ended}
          {t(firstRecv.ended.status === 'ok' ? 'transfer.receivedFrom' : 'transfer.failedFrom', { who: who(firstRecv) })}
        {:else if firstRecv}
          {t('transfer.receivingFrom', { who: who(firstRecv) })}
        {/if}
      </span>
      {#if frac !== null}
        <span class="mini progress" aria-hidden="true"><span style:width="{Math.round(frac * 100)}%"></span></span>
      {/if}
      {#if count > 1}<span class="badge accent">+{count - 1}</span>{/if}
    {/snippet}
    {#snippet children(close)}
      <div class="list">
        {#each live.activeJobs as j (j.id)}
          {@const f = jobFraction(j)}
          <a class="item" href="/outbox?highlight={j.id}" onclick={close}>
            <span class="dir out"><ArrowUpRight size={14} /></span>
            <div class="body">
              <div class="who">{recipientDisplay(j.recipient)}</div>
              <div class="phase">{phaseText(j)}{j.progress?.info?.bit_rate ? ` · ${j.progress.info.bit_rate} bit/s` : ''}</div>
              <div class="progress" class:indeterminate={f === null}><span style:width="{Math.round((f ?? 0) * 100)}%"></span></div>
            </div>
          </a>
        {/each}
        {#each receptions as r (r.call_id)}
          <a class="item" href={r.ended ? `/inbox/${r.ended.fax_id}` : '/inbox'} onclick={close}>
            <span class="dir in"><ArrowDownLeft size={14} /></span>
            <div class="body">
              <div class="who">{who(r)}</div>
              <div class="phase" class:bad={r.ended?.status === 'failed'} class:warn={r.ended?.status === 'partial'}>{rxLine(r)}</div>
              {#if !r.ended}<div class="progress indeterminate"><span></span></div>{/if}
            </div>
          </a>
        {/each}
      </div>
    {/snippet}
  </Popover>
{/if}

<style>
  :global(.xfer-btn.xfer-failed) {
    background: var(--danger-soft) !important;
    color: var(--danger-soft-text) !important;
  }
  .phase.bad {
    color: var(--danger);
  }
  .phase.warn {
    color: var(--warning);
  }
  :global(.xfer-btn) {
    gap: 8px !important;
    padding: 0 10px !important;
    background: var(--accent-soft) !important;
    color: var(--accent-soft-text) !important;
    max-width: 340px;
  }
  .xfer-text {
    font-size: var(--fs-sm);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .mini {
    width: 48px;
    height: 4px;
    background: color-mix(in srgb, var(--accent) 20%, transparent);
  }
  .pulse {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--accent);
    flex-shrink: 0;
    animation: ring 1.4s ease-out infinite;
  }
  @keyframes ring {
    0% {
      box-shadow: 0 0 0 0 color-mix(in srgb, var(--accent) 60%, transparent);
    }
    100% {
      box-shadow: 0 0 0 8px transparent;
    }
  }
  @media (max-width: 760px) {
    .xfer-text,
    .mini {
      display: none;
    }
  }
  .list {
    padding: var(--sp-2);
  }
  .item {
    display: flex;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border-radius: var(--r-md);
    color: var(--text);
    text-decoration: none !important;
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .dir {
    width: 26px;
    height: 26px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }
  .dir.out {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .dir.in {
    background: var(--info-soft);
    color: var(--info);
  }
  .body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .who {
    font-weight: 600;
  }
  .phase {
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
</style>
