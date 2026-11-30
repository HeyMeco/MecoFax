<script lang="ts">
  import { onMount } from 'svelte';
  import { api, url } from '../lib/api/client';
  import type { Dashboard } from '../lib/api/types';
  import { live, onLive } from '../lib/stores/live.svelte';
  import { app } from '../lib/stores/app.svelte';
  import { notificationPermission, requestNotifications } from '../lib/stores/notifier.svelte';
  import { t, fmtSmart, fmtDate } from '../lib/i18n/index.svelte';
  import { callerDisplay, recipientDisplay, jobFraction, phaseText, jobExplanation, regTone, receptionFailureText } from '../lib/domain';
  import { formatNumber } from '../lib/util/phone';
  import { debounce } from '../lib/util/keys';
  import StatusBadge from '../lib/ui/StatusBadge.svelte';
  import BarChart from '../lib/ui/BarChart.svelte';
  import EmptyState from '../lib/ui/EmptyState.svelte';
  import { Inbox, Send, CircleAlert, Clock, PenLine, Bell, X, ArrowRight, ArrowUpRight, ArrowDownLeft, Phone, Star } from '@lucide/svelte';

  let data = $state<Dashboard | null>(null);
  let error = $state(false);
  let notifDismissed = $state(localStorage.getItem('mecofax.notifAsked') === '1');

  async function load() {
    try {
      data = await api.get<Dashboard>('/dashboard');
      error = false;
    } catch {
      error = true;
    }
  }
  const reload = debounce(load, 400);

  onMount(() => {
    void load();
    return onLive((e) => {
      if (e.type === 'fax_received' || e.type === 'fax_updated' || e.type === 'registration') reload();
      if (e.type === 'job' && !['sending'].includes(e.data.status)) reload();
    });
  });

  const hour = new Date().getHours();
  const greeting = $derived(hour < 11 ? t('dash.morning') : hour < 18 ? t('dash.day') : t('dash.evening'));
  const name = $derived(app.user?.display_name?.split(' ')[0] ?? '');
  const active = $derived(Object.values(live.jobs).sort((a, b) => (a.status === 'sending' ? -1 : 1) - (b.status === 'sending' ? -1 : 1)));
  const noLine = $derived(data !== null && data.registrations.length === 0 && live.registrations.length === 0);
  const regs = $derived(live.registrations.length ? live.registrations : (data?.registrations ?? []));
  const showNotifAsk = $derived(
    !notifDismissed && notificationPermission() === 'default' && (app.settings?.notifications.browser_notifications ?? true),
  );

  function dismissNotif() {
    notifDismissed = true;
    localStorage.setItem('mecofax.notifAsked', '1');
  }
  async function enableNotif() {
    await requestNotifications();
    dismissNotif();
  }

  const tiles = $derived([
    { key: 'unread', label: t('dash.unread'), value: live.counts.unread || data?.unread || 0, icon: Inbox, href: '/inbox?unread=1', tone: 'accent' },
    { key: 'in', label: t('dash.receivedToday'), value: data?.inbox_today ?? 0, icon: ArrowDownLeft, href: '/inbox', tone: '' },
    { key: 'out', label: t('dash.sentToday'), value: data?.sent_today ?? 0, icon: ArrowUpRight, href: '/outbox?tab=sent', tone: '' },
    {
      key: 'fail',
      label: t('dash.failedToday'),
      value: data?.failed_today ?? 0,
      icon: CircleAlert,
      href: '/outbox?tab=failed',
      tone: (data?.failed_today ?? 0) > 0 ? 'danger' : '',
    },
    { key: 'queue', label: t('dash.queued'), value: live.counts.queued || data?.queued || 0, icon: Clock, href: '/outbox', tone: '' },
  ]);
</script>

<div class="page">
  <div class="page-head">
    <div>
      <h1>{greeting}{name ? `, ${name}` : ''}</h1>
      <div class="sub">{fmtDate(new Date(), { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' })}</div>
    </div>
    <div class="spacer"></div>
    <a class="btn primary hide-mobile" href="/send"><PenLine size={16} /> {t('nav.send')}</a>
  </div>

  {#if noLine && app.isAdmin}
    <div class="card cta-line">
      <EmptyState compact illustration="line" title={t('dash.noLineTitle')} text={t('dash.noLineText')}>
        <a class="btn primary" href="/settings/lines?new=fritzbox"><Phone size={16} /> {t('dash.setupFritz')}</a>
        <a class="btn" href="/settings/lines?new=generic">{t('dash.setupOther')}</a>
      </EmptyState>
    </div>
  {/if}

  {#if showNotifAsk}
    <div class="card notif">
      <span class="notif-ico"><Bell size={18} /></span>
      <div class="notif-text">
        <strong>{t('dash.notifTitle')}</strong>
        <span class="muted">{t('dash.notifText')}</span>
      </div>
      <button class="btn primary sm" onclick={enableNotif}>{t('dash.notifEnable')}</button>
      <button class="btn ghost icon sm" aria-label={t('common.dismiss')} onclick={dismissNotif}><X size={16} /></button>
    </div>
  {/if}

  <div class="tiles">
    {#each tiles as tile (tile.key)}
      {@const Icon = tile.icon}
      <a class="card tile {tile.tone}" href={tile.href}>
        <span class="tile-ico"><Icon size={18} /></span>
        <span class="tile-val tabular">{#if data}{tile.value}{:else}<span class="skeleton" style="width:36px;height:28px"></span>{/if}</span>
        <span class="tile-lbl">{tile.label}</span>
      </a>
    {/each}
  </div>

  <div class="grid">
    <section class="card col-main">
      <header class="sec-head">
        <h2>{t('dash.active')}</h2>
        <a href="/outbox" class="more">{t('dash.toOutbox')} <ArrowRight size={14} /></a>
      </header>
      {#if active.length === 0 && live.receivingList.length === 0}
        <p class="muted quiet">{t('dash.noActive')}</p>
      {:else}
        <ul class="active">
          {#each live.receivingList as r (r.call_id)}
            <li>
              <span class="dir in"><ArrowDownLeft size={14} /></span>
              <div class="a-body">
                <div class="a-top">
                  <strong>{r.caller_name || formatNumber(r.caller_number) || t('inbox.unknownCaller')}</strong>
                  {#if r.ended}
                    <span class="badge {r.ended.status === 'ok' ? 'success' : r.ended.status === 'partial' ? 'warning' : 'danger'}">{t(`rx.result.${r.ended.status}`, { pages: r.ended.pages })}</span>
                  {:else}
                    <span class="badge info">{t('dash.receiving')}</span>
                  {/if}
                </div>
                <div class="muted small">
                  {#if r.ended}
                    {#if r.ended.status !== 'ok'}{receptionFailureText(r.ended)} · {/if}<a href="/inbox/{r.ended.fax_id}">{t('rx.open')}</a>
                  {:else}
                    {r.progress.phase === 'transferring' ? t('phase.receivingPage', { page: r.progress.page ?? 1 }) : t(`phase.${r.progress.phase}`)}
                  {/if}
                </div>
                {#if !r.ended}<div class="progress indeterminate"><span></span></div>{/if}
              </div>
            </li>
          {/each}
          {#each active as j (j.id)}
            {@const f = jobFraction(j)}
            <li>
              <span class="dir out"><ArrowUpRight size={14} /></span>
              <div class="a-body">
                <div class="a-top">
                  <a href="/outbox?highlight={j.id}" class="who">{recipientDisplay(j.recipient)}</a>
                  <StatusBadge job={j.status} />
                </div>
                <div class="muted small">
                  {j.status === 'sending' ? phaseText(j) || t('job.explain.sending') : jobExplanation(j)}
                  {#if j.progress?.info?.remote_id} · {j.progress.info.remote_id}{/if}
                </div>
                {#if j.status === 'sending'}
                  <div class="progress" class:indeterminate={f === null}><span style:width="{Math.round((f ?? 0) * 100)}%"></span></div>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="card col-side">
      <header class="sec-head">
        <h2>{t('reg.title')}</h2>
        {#if app.isAdmin}<a href="/settings/lines" class="more">{t('common.edit')} <ArrowRight size={14} /></a>{/if}
      </header>
      {#if !data}
        <div class="skeleton" style="height:44px"></div>
      {:else if regs.length === 0}
        <p class="muted quiet">{t('reg.noneText')}</p>
      {:else}
        <ul class="regs">
          {#each regs as r (r.account_id)}
            {@const tone = regTone(r.registration.state)}
            <li>
              <span class="dot {tone === 'off' ? '' : tone}"></span>
              <div>
                <div class="reg-state">{t(`reg.state.${r.registration.state}`)}</div>
                <div class="muted small">{r.contact ?? r.account_id}</div>
                {#if r.registration.reason}<div class="small err">{r.registration.reason}</div>{/if}
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="card col-main">
      <header class="sec-head">
        <h2>{t('dash.recentReceived')}</h2>
        <a href="/inbox" class="more">{t('dash.toInbox')} <ArrowRight size={14} /></a>
      </header>
      {#if !data}
        {#each [1, 2, 3] as i (i)}<div class="skeleton" style="height:52px;margin-bottom:8px"></div>{/each}
      {:else if data.recent_faxes.length === 0}
        <EmptyState compact illustration="inbox" title={t('inbox.empty.title')} text={t('inbox.empty.text')} />
      {:else}
        <ul class="recent">
          {#each data.recent_faxes as f (f.id)}
            <li>
              <a href="/inbox/{f.id}" class:unread={!f.read}>
                <span class="thumb"><img src={url(`/faxes/${f.id}/pages/0/preview.png`, { w: 80 })} alt="" loading="lazy" /></span>
                <span class="r-main">
                  <span class="r-who truncate">{callerDisplay(f)}</span>
                  <span class="muted small truncate">{[f.contact || f.caller_name ? formatNumber(f.caller_number) : '', t('common.pages', { n: f.pages })].filter(Boolean).join(' · ')}</span>
                </span>
                {#if f.starred}<Star size={14} class="star" />{/if}
                {#if f.status !== 'ok'}<StatusBadge fax={f.status} />{/if}
                <span class="muted small nowrap">{fmtSmart(f.received_at)}</span>
              </a>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="card col-side">
      <header class="sec-head">
        <h2>{t('dash.recentSent')}</h2>
        <a href="/outbox?tab=all" class="more">{t('dash.all')} <ArrowRight size={14} /></a>
      </header>
      {#if !data}
        {#each [1, 2, 3] as i (i)}<div class="skeleton" style="height:40px;margin-bottom:8px"></div>{/each}
      {:else if data.recent_jobs.length === 0}
        <p class="muted quiet">{t('dash.noSent')}</p>
      {:else}
        <ul class="recent compact">
          {#each data.recent_jobs as j (j.id)}
            <li>
              <a href="/outbox?tab=all&highlight={j.id}">
                <span class="r-main">
                  <span class="r-who truncate">{recipientDisplay(j.recipient)}</span>
                  <span class="muted small truncate">{j.subject || (j.recipient.name || j.recipient.company ? formatNumber(j.recipient.number) : t('common.pages', { n: j.pages }))}</span>
                </span>
                <StatusBadge job={j.status} />
              </a>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="card full">
      <header class="sec-head">
        <h2>{t('dash.last30')}</h2>
      </header>
      {#if data}
        <BarChart data={data.stats_30d} />
      {:else}
        <div class="skeleton" style="height:150px"></div>
      {/if}
    </section>
  </div>
  {#if error}<p class="muted small">{t('common.error')}</p>{/if}
</div>

<style>
  .cta-line {
    margin-bottom: var(--sp-5);
    border: 1px dashed var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 40%, var(--bg-elev));
  }
  .notif {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    margin-bottom: var(--sp-5);
    flex-wrap: wrap;
  }
  .notif-ico {
    width: 34px;
    height: 34px;
    border-radius: 10px;
    background: var(--accent-soft);
    color: var(--accent);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }
  .notif-text {
    flex: 1;
    min-width: 200px;
    display: flex;
    flex-direction: column;
    font-size: var(--fs-md);
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(5, minmax(0, 1fr));
    gap: var(--sp-4);
    margin-bottom: var(--sp-5);
  }
  .tile {
    display: grid;
    grid-template-columns: auto 1fr;
    grid-template-rows: auto auto;
    column-gap: var(--sp-3);
    align-items: center;
    padding: var(--sp-4) var(--sp-5);
    color: var(--text);
    text-decoration: none !important;
    transition:
      border-color var(--dur-fast),
      transform var(--dur-fast),
      box-shadow var(--dur-fast);
  }
  .tile:hover {
    border-color: var(--border-strong);
    box-shadow: var(--shadow-md);
  }
  .tile-ico {
    grid-row: span 2;
    width: 38px;
    height: 38px;
    border-radius: 11px;
    display: grid;
    place-items: center;
    background: var(--bg-sunken);
    color: var(--text-2);
  }
  .tile.accent .tile-ico {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .tile.danger .tile-ico {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .tile-val {
    font-size: var(--fs-2xl);
    font-weight: 700;
    line-height: 1.1;
    letter-spacing: -0.02em;
  }
  .tile.danger .tile-val {
    color: var(--danger);
  }
  .tile-lbl {
    font-size: var(--fs-sm);
    color: var(--text-3);
    line-height: 1.3;
  }
  .grid {
    display: grid;
    grid-template-columns: minmax(0, 1.65fr) minmax(0, 1fr);
    gap: var(--sp-5);
  }
  .grid > section {
    padding: var(--sp-5);
    min-width: 0;
  }
  .full {
    grid-column: 1 / -1;
  }
  .sec-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--sp-4);
  }
  .sec-head h2 {
    font-size: var(--fs-lg);
  }
  .more {
    font-size: var(--fs-sm);
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-weight: 550;
  }
  .quiet {
    font-size: var(--fs-md);
    padding: var(--sp-2) 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .active {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }
  .active li {
    display: flex;
    gap: var(--sp-3);
  }
  .dir {
    width: 28px;
    height: 28px;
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
  .a-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .a-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }
  .who {
    font-weight: 600;
    color: var(--text);
  }
  .small {
    font-size: var(--fs-sm);
  }
  .regs {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .regs li {
    display: flex;
    gap: var(--sp-3);
    align-items: flex-start;
  }
  .regs .dot {
    margin-top: 7px;
  }
  .reg-state {
    font-weight: 560;
  }
  .err {
    color: var(--danger);
  }
  .recent li + li {
    border-top: 1px solid var(--border);
  }
  .recent a {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 10px 4px;
    color: var(--text);
    text-decoration: none !important;
    border-radius: var(--r-sm);
  }
  .recent a:hover {
    background: var(--bg-hover);
  }
  .thumb {
    width: 34px;
    height: 46px;
    flex-shrink: 0;
    background: #fff;
    border: 1px solid var(--border);
    border-radius: 3px;
    overflow: hidden;
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: top;
    display: block;
  }
  .r-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .r-who {
    font-weight: 500;
  }
  .unread .r-who {
    font-weight: 700;
  }
  .recent :global(.star) {
    color: var(--star);
    fill: var(--star);
  }
  @media (max-width: 1180px) {
    .tiles {
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }
  }
  @media (max-width: 900px) {
    .grid {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  @media (max-width: 560px) {
    .tiles {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: var(--sp-3);
    }
    .tile {
      padding: var(--sp-3);
    }
    .tile:last-child:nth-child(odd) {
      grid-column: 1 / -1;
    }
    .tile-ico {
      width: 32px;
      height: 32px;
    }
    .tile-val {
      font-size: var(--fs-xl);
    }
    .grid > section {
      padding: var(--sp-4);
    }
  }
</style>
