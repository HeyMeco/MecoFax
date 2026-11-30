<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { api, url } from '../../lib/api/client';
  import type { Draft, Job, JobStatus } from '../../lib/api/types';
  import { router, navigate, setQuery } from '../../lib/router.svelte';
  import { live, onLive } from '../../lib/stores/live.svelte';
  import { app } from '../../lib/stores/app.svelte';
  import { toast, withUndo } from '../../lib/stores/toast.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import { t, fmtDateTime, fmtSmart, fmtDuration, fmtBitrate } from '../../lib/i18n/index.svelte';
  import { attemptText, errorText, jobExplanation, jobFraction, phaseText, recipientDisplay, transportLabel } from '../../lib/domain';
  import { formatNumber } from '../../lib/util/phone';
  import { debounce } from '../../lib/util/keys';
  import EmptyState from '../../lib/ui/EmptyState.svelte';
  import StatusBadge from '../../lib/ui/StatusBadge.svelte';
  import Menu from '../../lib/ui/Menu.svelte';
  import Modal from '../../lib/ui/Modal.svelte';
  import PageViewer from '../../lib/ui/PageViewer.svelte';
  import { Search, X, RotateCw, Copy, FileText, Trash2, EllipsisVertical, Eye, ChevronDown, CircleCheck, CircleX, Clock, PenLine, FileCheck } from '@lucide/svelte';

  type Tab = 'active' | 'sent' | 'failed' | 'all';
  const STATUSES: Record<Tab, JobStatus[] | undefined> = {
    active: ['scheduled', 'queued', 'sending', 'retry_wait'],
    sent: ['sent'],
    failed: ['failed', 'cancelled'],
    all: undefined,
  };

  let jobs = $state<Job[]>([]);
  let total = $state(0);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let expanded = $state<Set<string>>(new Set());
  let hidden = $state<Set<string>>(new Set());
  let viewJob = $state<Job | null>(null);
  let viewOpen = $state(false);
  let busy = $state<Set<string>>(new Set());

  const highlight = $derived(new Set((router.query.get('highlight') ?? '').split(',').filter(Boolean)));
  const tabParam = $derived(router.query.get('tab') as Tab | null);
  const tab = $derived<Tab>(tabParam ?? 'active');
  let q = $state(router.query.get('q') ?? '');
  const qParam = $derived(router.query.get('q') ?? '');

  let seq = 0;
  async function load(append = false) {
    const my = ++seq;
    if (!append) loading = jobs.length === 0;
    try {
      const r = await api.list<Job>('/jobs', { status: STATUSES[tab], q: qParam || undefined, limit: 50, offset: append ? jobs.length : 0 });
      if (my !== seq) return;
      jobs = append ? [...jobs, ...r.items] : r.items;
      total = r.total;
      error = null;
      // When arriving with highlight but no tab, and nothing active, switch to "all".
      if (!tabParam && highlight.size && !r.items.some((j) => highlight.has(j.id))) setQuery({ tab: 'all' });
    } catch (e) {
      if (my === seq) error = errorText(e);
    } finally {
      if (my === seq) loading = false;
    }
  }

  $effect(() => {
    void [tab, qParam];
    untrack(() => {
      jobs = [];
      void load();
    });
  });

  let scrolledFor = '';
  $effect(() => {
    const key = [...highlight].join(',');
    if (highlight.size && jobs.length && key !== scrolledFor) {
      void tick().then(() => {
        const first = [...highlight][0];
        const el = document.getElementById(`job-${first}`);
        if (el && scrolledFor !== key) {
          scrolledFor = key;
          el.scrollIntoView({ block: 'center', behavior: 'smooth' });
        }
      });
      untrack(() => {
        for (const id of highlight) if (jobs.find((j) => j.id === id)?.status === 'failed') expanded = new Set([...expanded, id]);
      });
    }
  });

  const reload = debounce(() => load(), 500);
  onMount(() =>
    onLive((e) => {
      if (e.type === 'job') {
        const j = e.data;
        const inTab = !STATUSES[tab] || STATUSES[tab]!.includes(j.status);
        const idx = jobs.findIndex((x) => x.id === j.id);
        if (idx >= 0) {
          if (inTab) jobs[idx] = j;
          else {
            // keep it visible briefly with its new status, then reload
            jobs[idx] = j;
            reload();
          }
        } else if (inTab) reload();
      } else if (e.type === 'job_deleted') {
        jobs = jobs.filter((x) => x.id !== e.data.id);
      } else if (e.type === 'job_progress') {
        const idx = jobs.findIndex((x) => x.id === e.data.job_id);
        if (idx >= 0) jobs[idx] = { ...jobs[idx], status: 'sending', progress: e.data.progress };
      }
    }),
  );

  const pushQ = debounce((v: string) => setQuery({ q: v || null }), 300);
  const visible = $derived(jobs.filter((j) => !hidden.has(j.id)));

  function setBusy(id: string, on: boolean) {
    const s = new Set(busy);
    if (on) s.add(id);
    else s.delete(id);
    busy = s;
  }

  async function act(j: Job, action: 'cancel' | 'retry') {
    if (action === 'cancel') {
      const ok = await confirm({
        title: t('outbox.cancelTitle'),
        message: j.status === 'sending' ? t('outbox.cancelSending') : t('outbox.cancelText', { who: recipientDisplay(j.recipient) }),
        confirmLabel: t('outbox.cancelJob'),
        cancelLabel: t('outbox.keep'),
        danger: true,
      });
      if (!ok) return;
    }
    setBusy(j.id, true);
    try {
      const r = await api.post<Job>(`/jobs/${j.id}/${action}`);
      const idx = jobs.findIndex((x) => x.id === j.id);
      if (idx >= 0) jobs[idx] = r;
      toast({ kind: 'success', title: action === 'cancel' ? t('outbox.cancelled') : t('outbox.retrying') });
      reload();
    } catch (e) {
      toast({ kind: 'error', title: errorText(e) });
    } finally {
      setBusy(j.id, false);
    }
  }

  async function resend(j: Job) {
    setBusy(j.id, true);
    try {
      const d = await api.post<Draft>(`/jobs/${j.id}/resend`);
      navigate(`/send/${d.id}`);
    } catch (e) {
      toast({ kind: 'error', title: errorText(e) });
    } finally {
      setBusy(j.id, false);
    }
  }

  function remove(j: Job) {
    hidden = new Set([...hidden, j.id]);
    withUndo({
      title: t('outbox.deleted'),
      undoLabel: t('common.undo'),
      onUndo: () => (hidden = new Set([...hidden].filter((x) => x !== j.id))),
      commit: async () => {
        try {
          await api.del(`/jobs/${j.id}`);
          jobs = jobs.filter((x) => x.id !== j.id);
        } catch (e) {
          hidden = new Set([...hidden].filter((x) => x !== j.id));
          toast({ kind: 'error', title: errorText(e) });
        }
      },
    });
  }

  function toggle(id: string) {
    const s = new Set(expanded);
    if (s.has(id)) s.delete(id);
    else s.add(id);
    expanded = s;
  }

  function view(j: Job) {
    viewJob = j;
    viewOpen = true;
  }

  const isActive = (s: JobStatus) => ['scheduled', 'queued', 'sending', 'retry_wait'].includes(s);
  const numberLabel = (id: string | null) => {
    const n = id ? app.numbers.find((x) => x.id === id) : app.numbers.find((x) => x.default_send);
    return n ? n.label || formatNumber(n.number) : '';
  };

  const tabs = $derived<{ v: Tab; label: string; count?: number }[]>([
    { v: 'active', label: t('outbox.tab.active'), count: live.counts.queued + live.counts.active },
    { v: 'sent', label: t('outbox.tab.sent') },
    { v: 'failed', label: t('outbox.tab.failed') },
    { v: 'all', label: t('outbox.tab.all') },
  ]);
</script>

<div class="page">
  <div class="page-head">
    <div>
      <h1>{t('nav.outbox')}</h1>
      <div class="sub">{t('outbox.subtitle')}</div>
    </div>
    <div class="spacer"></div>
    <a class="btn primary hide-mobile" href="/send"><PenLine size={16} /> {t('nav.send')}</a>
  </div>

  <div class="bar">
    <div class="tabs" role="tablist">
      {#each tabs as tb (tb.v)}
        <button role="tab" aria-selected={tab === tb.v} class="tab" onclick={() => setQuery({ tab: tb.v === 'active' ? null : tb.v, highlight: null })}>
          {tb.label}
          {#if tb.count}<span class="tcount">{tb.count}</span>{/if}
        </button>
      {/each}
    </div>
    <div class="search">
      <Search size={15} class="s-ico" />
      <input class="input sm" type="search" placeholder={t('outbox.searchPh')} aria-label={t('outbox.searchPh')} bind:value={q} oninput={() => pushQ(q)} />
    </div>
  </div>

  {#if loading}
    {#each Array(4) as _, i (i)}<div class="card skeleton" style="height:84px;margin-bottom:12px"></div>{/each}
  {:else if error}
    <EmptyState title={t('common.error')} text={error}><button class="btn" onclick={() => load()}>{t('common.retry')}</button></EmptyState>
  {:else if visible.length === 0}
    <div class="card">
      {#if qParam}
        <EmptyState illustration="search" title={t('outbox.noMatch')} text={t('inbox.noMatchText')} />
      {:else if tab === 'active'}
        <EmptyState illustration="outbox" title={t('outbox.emptyActive')} text={t('outbox.emptyActiveText')}>
          <a class="btn primary" href="/send"><PenLine size={16} /> {t('nav.send')}</a>
          <button class="btn" onclick={() => setQuery({ tab: 'sent' })}>{t('outbox.showSent')}</button>
        </EmptyState>
      {:else if tab === 'failed'}
        <EmptyState illustration="outbox" title={t('outbox.emptyFailed')} text={t('outbox.emptyFailedText')} />
      {:else}
        <EmptyState illustration="outbox" title={t('outbox.emptySent')} text={t('outbox.emptySentText')}>
          <a class="btn primary" href="/send"><PenLine size={16} /> {t('nav.send')}</a>
        </EmptyState>
      {/if}
    </div>
  {:else}
    <ul class="jobs">
      {#each visible as j (j.id)}
        {@const f = jobFraction(j)}
        {@const last = j.attempts[j.attempts.length - 1]}
        {@const open = expanded.has(j.id)}
        <li id="job-{j.id}" class="card job {j.status}" class:hl={highlight.has(j.id)}>
          <div class="j-main">
            <button class="thumb" onclick={() => view(j)} aria-label={t('outbox.viewDoc')} title={t('outbox.viewDoc')}>
              <img src={url(`/jobs/${j.id}/pages/0/preview.png`, { w: 90 })} alt="" loading="lazy" />
            </button>
            <div class="j-body">
              <div class="j-top">
                <span class="who truncate">{recipientDisplay(j.recipient)}</span>
                <StatusBadge job={j.status} />
              </div>
              <div class="j-sub muted">
                {#if j.recipient.name || j.recipient.company}<span>{formatNumber(j.recipient.number)}</span> · {/if}
                {#if j.subject}<span>{j.subject}</span> · {/if}
                <span>{t('common.pages', { n: j.pages })}</span>
                · <span title={fmtDateTime(j.created_at)}>{fmtSmart(j.created_at)}</span>
              </div>
              {#if j.status === 'sending'}
                <div class="live-row">
                  <div class="progress grow" class:indeterminate={f === null}><span style:width="{Math.round((f ?? 0) * 100)}%"></span></div>
                  <span class="pct tabular">{f !== null ? `${Math.round(f * 100)}%` : ''}</span>
                </div>
                <div class="phase">
                  {phaseText(j) || t('job.explain.sending')}
                  {#if j.progress?.info?.bit_rate} · {fmtBitrate(j.progress.info.bit_rate)}{/if}
                  {#if j.progress?.info?.remote_id} · <span class="mono">{j.progress.info.remote_id}</span>{/if}
                  {#if j.progress?.info?.transport} · {transportLabel(j.progress.info.transport)}{/if}
                </div>
              {:else}
                <div class="explain {j.status}">
                  {#if j.status === 'failed'}<CircleX size={14} />{:else if j.status === 'sent'}<CircleCheck size={14} />{:else if j.status !== 'cancelled'}<Clock size={14} />{/if}
                  <span>{jobExplanation(j)}</span>
                </div>
                {#if j.status === 'failed' && last}
                  {@const at = attemptText(last)}
                  {#if at.hint}<div class="hint">{at.hint}</div>{/if}
                {/if}
              {/if}
            </div>
            <div class="j-acts">
              {#if isActive(j.status)}
                <button class="btn sm" disabled={busy.has(j.id)} onclick={() => act(j, 'cancel')}><X size={15} /> {t('outbox.cancelJob')}</button>
              {/if}
              {#if j.status === 'retry_wait'}
                <button class="btn sm" disabled={busy.has(j.id)} onclick={() => act(j, 'retry')}><RotateCw size={15} /> {t('outbox.retryNow')}</button>
              {/if}
              {#if j.status === 'failed' || j.status === 'cancelled'}
                <button class="btn sm primary" disabled={busy.has(j.id)} onclick={() => act(j, 'retry')}><RotateCw size={15} /> {t('outbox.retry')}</button>
              {/if}
              {#if j.status === 'sent'}
                <a class="btn sm" href={url(`/jobs/${j.id}/report.pdf`)} data-native target="_blank" rel="noopener"><FileCheck size={15} /> <span class="hide-sm">{t('outbox.report')}</span></a>
              {/if}
              <Menu label={t('common.more')} buttonClass="btn ghost icon sm">
                {#snippet trigger()}<EllipsisVertical size={18} />{/snippet}
                {#snippet children(close)}
                  <button class="menu-item" role="menuitem" onclick={() => { close(); view(j); }}><Eye size={16} /> {t('outbox.viewDoc')}</button>
                  <a class="menu-item" role="menuitem" href={url(`/jobs/${j.id}/pdf`)} data-native target="_blank" rel="noopener" onclick={close}><FileText size={16} /> {t('outbox.pdf')}</a>
                  {#if j.status === 'sent' || j.status === 'failed'}
                    <a class="menu-item" role="menuitem" href={url(`/jobs/${j.id}/report.pdf`)} data-native target="_blank" rel="noopener" onclick={close}><FileCheck size={16} /> {t('outbox.reportLong')}</a>
                  {/if}
                  <button class="menu-item" role="menuitem" onclick={() => { close(); resend(j); }}><Copy size={16} /> {t('outbox.resend')}</button>
                  {#if !isActive(j.status)}
                    <div class="menu-sep"></div>
                    <button class="menu-item danger" role="menuitem" onclick={() => { close(); remove(j); }}><Trash2 size={16} /> {t('common.delete')}</button>
                  {/if}
                {/snippet}
              </Menu>
            </div>
          </div>
          {#if j.attempts.length > 0}
            <button class="att-toggle" aria-expanded={open} onclick={() => toggle(j.id)}>
              <ChevronDown size={14} class="chev {open ? 'open' : ''}" />
              {t('outbox.attempts', { n: j.attempts.length })}
              {#if j.status !== 'sent' && j.attempts.length > 0 && app.settings}
                <span class="muted">· {t('outbox.maxAttempts', { n: app.settings.fax.retries + 1 })}</span>
              {/if}
            </button>
            {#if open}
              <ol class="attempts">
                {#each j.attempts as a (a.number)}
                  {@const at = attemptText(a)}
                  <li class={a.result === 'success' ? 'ok' : a.result ? 'bad' : 'run'}>
                    <span class="a-n">#{a.number}</span>
                    <div class="a-body">
                      <div class="a-top">
                        <strong>{at.title}</strong>
                        <span class="muted small">{fmtDateTime(a.started_at)}</span>
                      </div>
                      {#if at.hint}<div class="small text-2">{at.hint}</div>{/if}
                      <div class="a-meta muted small">
                        {t('outbox.pagesSent', { n: a.pages_sent, total: j.pages })} · {fmtDuration(a.duration_secs)}
                        {#if a.info.remote_id} · <span class="mono">{a.info.remote_id}</span>{/if}
                        {#if a.info.bit_rate} · {fmtBitrate(a.info.bit_rate)}{/if}
                        {#if a.info.ecm != null} · ECM {a.info.ecm ? t('common.on') : t('common.off')}{/if}
                        {#if a.info.transport} · {transportLabel(a.info.transport)}{/if}
                        {#if a.detail.sip_code} · SIP {a.detail.sip_code}{/if}
                      </div>
                    </div>
                  </li>
                {/each}
              </ol>
              <div class="muted small from">{t('outbox.sentFrom', { n: numberLabel(j.from_number_id) || '—' })}</div>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>
    {#if visible.length < total}
      <div class="more"><button class="btn sm" onclick={() => load(true)}>{t('inbox.loadMore', { n: total - visible.length })}</button></div>
    {/if}
  {/if}
</div>

<Modal bind:open={viewOpen} size="full" title={viewJob ? recipientDisplay(viewJob.recipient) : ''} description={viewJob ? `${viewJob.subject || ''} · ${t('common.pages', { n: viewJob.pages })}` : ''} bodyClass="preview-body">
  {#if viewJob}
    <PageViewer pages={viewJob.pages} pageUrl={(i) => url(`/jobs/${viewJob!.id}/pages/${i}/preview.png`)} />
  {/if}
  {#snippet footer()}
    {#if viewJob}
      <a class="btn" href={url(`/jobs/${viewJob.id}/pdf`)} data-native target="_blank" rel="noopener"><FileText size={16} /> {t('outbox.pdf')}</a>
      <button class="btn" onclick={() => { viewOpen = false; resend(viewJob!); }}><Copy size={16} /> {t('outbox.resend')}</button>
    {/if}
    <button class="btn primary" onclick={() => (viewOpen = false)}>{t('common.close')}</button>
  {/snippet}
</Modal>

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    flex-wrap: wrap;
    margin-bottom: var(--sp-4);
  }
  .tabs {
    display: flex;
    gap: 2px;
    border-bottom: 1px solid var(--border);
    flex: 1;
    min-width: 0;
    overflow-x: auto;
  }
  .tab {
    position: relative;
    border: 0;
    background: none;
    padding: 10px 14px;
    font: inherit;
    font-weight: 560;
    color: var(--text-3);
    cursor: pointer;
    white-space: nowrap;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .tab:hover {
    color: var(--text);
  }
  .tab[aria-selected='true'] {
    color: var(--text);
  }
  .tab[aria-selected='true']::after {
    content: '';
    position: absolute;
    left: 8px;
    right: 8px;
    bottom: -1px;
    height: 2px;
    background: var(--accent);
    border-radius: 2px;
  }
  .tcount {
    min-width: 20px;
    height: 18px;
    border-radius: 9px;
    background: var(--accent);
    color: #fff;
    font-size: 11px;
    font-weight: 700;
    display: inline-grid;
    place-items: center;
    padding: 0 6px;
  }
  .search {
    position: relative;
    width: 260px;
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
  .jobs {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .job {
    padding: var(--sp-4);
    transition:
      box-shadow var(--dur),
      border-color var(--dur);
  }
  .job.sending {
    border-color: color-mix(in srgb, var(--accent) 40%, var(--border));
  }
  .job.hl {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 18%, transparent), var(--shadow-md);
    animation: hl 2.4s var(--ease);
  }
  @keyframes hl {
    0%,
    40% {
      background: var(--accent-soft);
    }
  }
  .j-main {
    display: flex;
    gap: var(--sp-4);
    align-items: flex-start;
  }
  .thumb {
    width: 46px;
    height: 62px;
    flex-shrink: 0;
    border: 1px solid var(--border);
    border-radius: 3px;
    background: #fff;
    overflow: hidden;
    padding: 0;
    cursor: zoom-in;
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: top;
    display: block;
  }
  .j-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .j-top {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .who {
    font-weight: 650;
    font-size: var(--fs-base);
  }
  .j-sub {
    font-size: var(--fs-sm);
  }
  .live-row {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    margin-top: 6px;
  }
  .grow {
    flex: 1;
  }
  .pct {
    font-size: var(--fs-sm);
    font-weight: 600;
    color: var(--accent);
    width: 40px;
    text-align: right;
  }
  .phase {
    font-size: var(--fs-sm);
    color: var(--text-2);
  }
  .explain {
    display: flex;
    gap: 6px;
    align-items: center;
    font-size: var(--fs-md);
    color: var(--text-2);
  }
  .explain.failed {
    color: var(--danger);
    font-weight: 560;
  }
  .explain.sent :global(svg) {
    color: var(--success);
  }
  .explain.retry_wait {
    color: var(--warning-soft-text);
  }
  .hint {
    font-size: var(--fs-sm);
    color: var(--text-2);
    background: var(--surface-2);
    border-radius: var(--r-sm);
    padding: 6px 10px;
    border-left: 3px solid var(--danger);
  }
  .j-acts {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
  .att-toggle {
    margin: var(--sp-3) 0 0 62px;
    border: 0;
    background: none;
    color: var(--text-3);
    font: inherit;
    font-size: var(--fs-sm);
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 4px;
    border-radius: var(--r-sm);
  }
  .att-toggle:hover {
    color: var(--text);
  }
  .att-toggle :global(.chev) {
    transition: transform var(--dur);
    transform: rotate(-90deg);
  }
  .att-toggle :global(.chev.open) {
    transform: none;
  }
  .attempts {
    list-style: none;
    margin: var(--sp-2) 0 0 62px;
    padding: 0 0 0 var(--sp-4);
    border-left: 2px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .attempts li {
    display: flex;
    gap: var(--sp-3);
    position: relative;
  }
  .attempts li::before {
    content: '';
    position: absolute;
    left: calc(-1 * var(--sp-4) - 6px);
    top: 5px;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--dot-off);
    border: 2px solid var(--bg-elev);
  }
  .attempts li.ok::before {
    background: var(--dot-ok);
  }
  .attempts li.bad::before {
    background: var(--dot-bad);
  }
  .attempts li.run::before {
    background: var(--accent);
  }
  .a-n {
    font-size: var(--fs-xs);
    color: var(--text-3);
    font-weight: 700;
    width: 22px;
    padding-top: 2px;
  }
  .a-body {
    flex: 1;
    min-width: 0;
  }
  .a-top {
    display: flex;
    gap: var(--sp-2);
    justify-content: space-between;
    flex-wrap: wrap;
    font-size: var(--fs-md);
  }
  .small {
    font-size: var(--fs-sm);
  }
  .from {
    margin: var(--sp-2) 0 0 62px;
  }
  .more {
    display: flex;
    justify-content: center;
    padding: var(--sp-4);
  }
  @media (max-width: 760px) {
    .j-main {
      flex-wrap: wrap;
    }
    .j-body {
      flex-basis: calc(100% - 62px);
    }
    .j-acts {
      width: 100%;
      justify-content: flex-end;
    }
    .att-toggle,
    .attempts,
    .from {
      margin-left: 0;
    }
    .search {
      width: 100%;
    }
    .hide-sm {
      display: none;
    }
  }
</style>
