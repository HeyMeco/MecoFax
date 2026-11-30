<script lang="ts">
  import Popover from '../ui/Popover.svelte';
  import { live } from '../stores/live.svelte';
  import { t } from '../i18n/index.svelte';
  import { jobFraction, phaseText, recipientDisplay } from '../domain';
  import { formatNumber } from '../util/phone';
  import { ArrowUpRight, ArrowDownLeft } from '@lucide/svelte';

  const count = $derived(live.activeJobs.length + live.activeReceiving.length);
  const first = $derived(live.activeJobs[0]);
  const firstRecv = $derived(live.activeReceiving[0]);
  const frac = $derived(first ? (jobFraction(first) ?? 0) : null);
</script>

{#if count > 0}
  <Popover label={t('transfer.active', { n: count })} width="360px" buttonClass="btn ghost xfer-btn">
    {#snippet trigger()}
      <span class="pulse" aria-hidden="true"></span>
      <span class="xfer-text">
        {#if first}
          {t('transfer.sendingTo', { who: recipientDisplay(first.recipient) })}
        {:else if firstRecv}
          {t('transfer.receivingFrom', { who: firstRecv.caller_name || formatNumber(firstRecv.caller_number) })}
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
        {#each live.activeReceiving as r (r.call_id)}
          <a class="item" href="/inbox" onclick={close}>
            <span class="dir in"><ArrowDownLeft size={14} /></span>
            <div class="body">
              <div class="who">{r.caller_name || formatNumber(r.caller_number) || t('inbox.unknownCaller')}</div>
              <div class="phase">
                {r.progress.phase === 'transferring'
                  ? t('phase.receivingPage', { page: r.progress.page ?? 1 })
                  : t(`phase.${r.progress.phase}`)}
              </div>
              <div class="progress indeterminate"><span></span></div>
            </div>
          </a>
        {/each}
      </div>
    {/snippet}
  </Popover>
{/if}

<style>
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
