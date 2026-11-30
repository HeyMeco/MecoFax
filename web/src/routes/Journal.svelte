<script lang="ts">
  import { untrack } from 'svelte';
  import { api, url, download } from '../lib/api/client';
  import type { JournalEntry } from '../lib/api/types';
  import { t, tx, fmtDateTime, fmtDuration, fmtBitrate } from '../lib/i18n/index.svelte';
  import { errorText, failureText, transportLabel } from '../lib/domain';
  import { formatNumber } from '../lib/util/phone';
  import { debounce } from '../lib/util/keys';
  import { app } from '../lib/stores/app.svelte';
  import EmptyState from '../lib/ui/EmptyState.svelte';
  import Segmented from '../lib/ui/Segmented.svelte';
  import { ArrowDownLeft, ArrowUpRight, Search, Download, Info, ExternalLink, Ban } from '@lucide/svelte';

  const PAGE = 50;
  let entries = $state<JournalEntry[]>([]);
  let total = $state(0);
  let loading = $state(true);
  let loadingMore = $state(false);
  let error = $state<string | null>(null);
  let direction = $state<'all' | 'in' | 'out'>('all');
  let result = $state<'' | 'ok' | 'failed'>('');
  let from = $state('');
  let to = $state('');
  let q = $state('');
  let qApplied = $state('');

  function query(offset = 0) {
    return {
      direction: direction === 'all' ? undefined : direction,
      result: result || undefined,
      from: from ? new Date(`${from}T00:00:00`).toISOString() : undefined,
      to: to ? new Date(`${to}T23:59:59.999`).toISOString() : undefined,
      q: qApplied || undefined,
      limit: PAGE,
      offset,
    };
  }

  let seq = 0;
  async function load(append = false) {
    const my = ++seq;
    if (append) loadingMore = true;
    else loading = entries.length === 0;
    try {
      const r = await api.list<JournalEntry>('/journal', query(append ? entries.length : 0));
      if (my !== seq) return;
      entries = append ? [...entries, ...r.items] : r.items;
      total = r.total;
      error = null;
    } catch (e) {
      if (my === seq) error = errorText(e);
    } finally {
      if (my === seq) {
        loading = false;
        loadingMore = false;
      }
    }
  }

  $effect(() => {
    void [direction, result, from, to, qApplied];
    untrack(() => void load());
  });
  const applyQ = debounce(() => (qApplied = q.trim()), 300);

  function exportCsv() {
    const { limit: _l, offset: _o, ...f } = query();
    download(url('/journal/export.csv', f));
  }

  function resultTone(r: JournalEntry['result']) {
    return r === 'ok' ? 'success' : r === 'partial' ? 'warning' : r === 'failed' ? 'danger' : '';
  }
  function detailText(e: JournalEntry): string {
    if (!e.detail || e.detail === 'success') return '';
    return tx(`jr.detail.${e.detail}`, failureText(e.detail).title);
  }
  function infoText(e: JournalEntry): string {
    const parts: string[] = [];
    if (e.info.remote_id) parts.push(`${t('viewer.remoteId')}: ${e.info.remote_id}`);
    if (e.info.bit_rate) parts.push(fmtBitrate(e.info.bit_rate));
    if (e.info.ecm != null) parts.push(`ECM ${e.info.ecm ? t('common.on') : t('common.off')}`);
    if (e.info.transport) parts.push(transportLabel(e.info.transport));
    return parts.join(' · ');
  }
  const localLabel = (n: string | null) => {
    if (!n) return '—';
    const m = app.numbers.find((x) => x.number === n || formatNumber(x.number) === formatNumber(n));
    return m?.label ? `${m.label} · ${formatNumber(n)}` : formatNumber(n);
  };
  const filtered = $derived(direction !== 'all' || !!result || !!from || !!to || !!qApplied);
</script>

<div class="page">
  <div class="page-head">
    <div>
      <h1>{t('nav.journal')}</h1>
      <div class="sub">{t('jr.subtitle')}</div>
    </div>
    <div class="spacer"></div>
    <button class="btn" onclick={exportCsv}><Download size={16} /> {t('jr.export')}</button>
  </div>

  <div class="filters card">
    <Segmented
      value={direction}
      label={t('jr.direction')}
      options={[
        { value: 'all', label: t('common.all') },
        { value: 'in', label: t('jr.in') },
        { value: 'out', label: t('jr.out') },
      ]}
      onchange={(v) => (direction = v)}
    />
    <select class="select sm res" bind:value={result} aria-label={t('jr.result')}>
      <option value="">{t('jr.anyResult')}</option>
      <option value="ok">{t('jr.result.ok')}</option>
      <option value="failed">{t('jr.result.failed')}</option>
    </select>
    <div class="dates">
      <input class="input sm" type="date" bind:value={from} aria-label={t('common.from')} title={t('common.from')} />
      <span class="muted">–</span>
      <input class="input sm" type="date" bind:value={to} aria-label={t('common.to')} title={t('common.to')} />
    </div>
    <div class="search">
      <Search size={15} class="s-ico" />
      <input class="input sm" type="search" placeholder={t('jr.searchPh')} aria-label={t('jr.searchPh')} bind:value={q} oninput={applyQ} />
    </div>
    {#if filtered}
      <button class="btn ghost sm" onclick={() => { direction = 'all'; result = ''; from = ''; to = ''; q = ''; qApplied = ''; }}>{t('common.clearFilters')}</button>
    {/if}
  </div>

  {#if loading}
    <div class="card">{#each Array(8) as _, i (i)}<div class="skel-row"><span class="skeleton" style="height:16px"></span></div>{/each}</div>
  {:else if error}
    <EmptyState title={t('common.error')} text={error}><button class="btn" onclick={() => load()}>{t('common.retry')}</button></EmptyState>
  {:else if entries.length === 0}
    <div class="card">
      <EmptyState illustration={filtered ? 'search' : 'journal'} title={filtered ? t('jr.noMatch') : t('jr.empty')} text={filtered ? t('inbox.noMatchText') : t('jr.emptyText')} />
    </div>
  {:else}
    <div class="card table-wrap">
      <table class="table jt">
        <thead>
          <tr>
            <th class="c-dir"><span class="sr-only">{t('jr.direction')}</span></th>
            <th>{t('common.date')}</th>
            <th>{t('jr.party')}</th>
            <th class="hide-md">{t('jr.local')}</th>
            <th class="num">{t('jr.pages')}</th>
            <th class="num hide-sm">{t('jr.duration')}</th>
            <th>{t('jr.result')}</th>
            <th class="c-link"><span class="sr-only">{t('common.open')}</span></th>
          </tr>
        </thead>
        <tbody>
          {#each entries as e (e.id)}
            {@const info = infoText(e)}
            <tr>
              <td class="c-dir">
                <span class="dir {e.direction}" title={e.direction === 'in' ? t('jr.in') : t('jr.out')}>
                  {#if e.direction === 'in'}<ArrowDownLeft size={14} />{:else}<ArrowUpRight size={14} />{/if}
                </span>
              </td>
              <td class="nowrap tabular">{fmtDateTime(e.at, { dateStyle: 'short', timeStyle: 'short' })}</td>
              <td><div class="party">
                {#if e.contact_id}
                  <a href="/phonebook?contact={e.contact_id}" class="pname">{e.name ?? formatNumber(e.number)}</a>
                {:else if e.name}
                  <span class="pname">{e.name}</span>
                {/if}
                <span class="tabular small" class:muted={!!(e.name || e.contact_id)}>{e.number ? formatNumber(e.number) : t('viewer.anonymous')}</span>
              </div></td>
              <td class="hide-md small nowrap">{localLabel(e.local_number)}</td>
              <td class="num tabular">{e.pages || '—'}</td>
              <td class="num tabular hide-sm nowrap">{e.duration_secs ? fmtDuration(e.duration_secs) : '—'}</td>
              <td>
                <div class="res-cell">
                  <span class="badge {resultTone(e.result)}">
                    {#if e.result === 'blocked'}<Ban size={11} />{/if}
                    {t(`jr.result.${e.result}`)}
                  </span>
                  {#if detailText(e)}<span class="small muted det">{detailText(e)}</span>{/if}
                  {#if info}<button type="button" class="info" title={info} aria-label={info}><Info size={13} /></button>{/if}
                </div>
              </td>
              <td class="c-link">
                {#if e.fax_id}
                  <a class="btn ghost icon sm" href="/inbox/{e.fax_id}" title={t('jr.openFax')} aria-label={t('jr.openFax')}><ExternalLink size={14} /></a>
                {:else if e.job_id}
                  <a class="btn ghost icon sm" href="/outbox?tab=all&highlight={e.job_id}" title={t('jr.openJob')} aria-label={t('jr.openJob')}><ExternalLink size={14} /></a>
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <div class="foot">
      <span class="muted small">{t('jr.showing', { n: entries.length, total })}</span>
      {#if entries.length < total}
        <button class="btn sm" disabled={loadingMore} onclick={() => load(true)}>{loadingMore ? t('common.loading') : t('common.showMore')}</button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .filters {
    display: flex;
    gap: var(--sp-3);
    align-items: center;
    flex-wrap: wrap;
    padding: var(--sp-3);
    margin-bottom: var(--sp-4);
  }
  .res {
    width: auto;
    min-width: 150px;
  }
  .dates {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .dates .input {
    width: 150px;
  }
  .search {
    position: relative;
    flex: 1;
    min-width: 180px;
  }
  .search :global(.s-ico) {
    position: absolute;
    left: 10px;
    top: 50%;
    transform: translateY(-50%);
    color: var(--text-3);
  }
  .search .input {
    padding-left: 32px;
  }
  .skel-row {
    padding: var(--sp-3) var(--sp-4);
    border-bottom: 1px solid var(--border);
  }
  .table-wrap {
    overflow-x: auto;
  }
  .jt th:first-child {
    border-top-left-radius: var(--r-lg);
  }
  .jt th:last-child {
    border-top-right-radius: var(--r-lg);
  }
  .c-dir {
    width: 40px;
    padding-right: 0 !important;
  }
  .c-link {
    width: 44px;
    text-align: right;
  }
  .dir {
    width: 26px;
    height: 26px;
    border-radius: 50%;
    display: grid;
    place-items: center;
  }
  .dir.in {
    background: var(--info-soft);
    color: var(--info);
  }
  .dir.out {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .party {
    display: flex;
    flex-direction: column;
    min-width: 160px;
  }
  .pname {
    font-weight: 560;
    color: var(--text);
  }
  .small {
    font-size: var(--fs-sm);
  }
  .num {
    text-align: right;
  }
  .res-cell {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .det {
    max-width: 240px;
  }
  .info {
    border: 0;
    background: none;
    padding: 2px;
    color: var(--text-3);
    display: inline-flex;
    cursor: help;
  }
  .foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--sp-3) var(--sp-1);
  }
  @media (max-width: 1000px) {
    .hide-md {
      display: none;
    }
  }
  @media (max-width: 640px) {
    .hide-sm {
      display: none;
    }
    .dates .input {
      width: 132px;
    }
    .party {
      min-width: 120px;
    }
    .det {
      display: none;
    }
  }
</style>
