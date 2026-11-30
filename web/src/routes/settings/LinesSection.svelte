<script lang="ts">
  import { onMount } from 'svelte';
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import EmptyState from '../../lib/ui/EmptyState.svelte';
  import Menu from '../../lib/ui/Menu.svelte';
  import RegStatus from '../../lib/sip/RegStatus.svelte';
  import AccountDialog from './AccountDialog.svelte';
  import TestCallDialog from './TestCallDialog.svelte';
  import { sd, clone } from './draft.svelte';
  import { isManaged, loadNumbers } from '../../lib/stores/app.svelte';
  import { live } from '../../lib/stores/live.svelte';
  import { api } from '../../lib/api/client';
  import type { ForwardRule, SipAccount, SipPreset } from '../../lib/api/types';
  import { t } from '../../lib/i18n/index.svelte';
  import { errorText, regTone } from '../../lib/domain';
  import { formatNumber } from '../../lib/util/phone';
  import { toast } from '../../lib/stores/toast.svelte';
  import { router, setQuery } from '../../lib/router.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import { Plus, Pencil, Trash2, PhoneCall, Star, Lock, EllipsisVertical, Router } from '@lucide/svelte';

  const d = $derived(sd.draft!);

  let accounts = $state<SipAccount[]>([]);
  let presets = $state<SipPreset[]>([]);
  let rules = $state<ForwardRule[]>([]);
  let loading = $state(true);
  let loadError = $state<string | null>(null);
  let dlgOpen = $state(false);
  let editing = $state<SipAccount | null>(null);
  let testOpen = $state(false);
  let testAccount = $state<string | null>(null);

  async function load() {
    loadError = null;
    try {
      const [a, p, r] = await Promise.all([
        api.list<SipAccount>('/sip/accounts'),
        api.get<SipPreset[]>('/sip/presets').catch(() => [] as SipPreset[]),
        api.list<ForwardRule>('/forwarding').catch(() => ({ items: [] as ForwardRule[] })),
      ]);
      accounts = a.items;
      presets = Array.isArray(p) ? p : [];
      rules = r.items;
    } catch (e) {
      loadError = errorText(e);
    } finally {
      loading = false;
    }
  }
  onMount(async () => {
    await load();
    // Deep link from the dashboard / empty states: /settings/lines?new=fritzbox
    if (router.query.get('new')) {
      setQuery({ new: null });
      openAdd();
    }
  });

  function openAdd() {
    editing = null;
    dlgOpen = true;
  }
  function openEdit(a: SipAccount) {
    editing = a;
    dlgOpen = true;
  }
  function openTest(a?: SipAccount) {
    testAccount = a?.id ?? null;
    testOpen = true;
  }

  async function toggleEnabled(a: SipAccount, v: boolean) {
    const prev = a.enabled;
    a.enabled = v;
    try {
      const body = clone(a) as Partial<SipAccount>;
      delete body.password_set;
      delete body.managed;
      await api.put(`/sip/accounts/${a.id}`, body);
      toast({ kind: 'success', title: v ? t('set.lines.enabledToast', { name: a.name }) : t('set.lines.disabledToast', { name: a.name }) });
    } catch (e) {
      a.enabled = prev;
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    }
  }

  async function remove(a: SipAccount) {
    const ok = await confirm({
      title: t('set.lines.deleteTitle', { name: a.name }),
      message: t('set.lines.deleteMsg'),
      confirmLabel: t('common.delete'),
      danger: true,
    });
    if (!ok) return;
    try {
      await api.del(`/sip/accounts/${a.id}`);
      accounts = accounts.filter((x) => x.id !== a.id);
      await loadNumbers();
      toast({ kind: 'success', title: t('set.lines.deleted') });
    } catch (e) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    }
  }

  function onsaved(a: SipAccount) {
    void load();
    editing = a;
  }

  function stateOf(id: string) {
    return live.registrations.find((r) => r.account_id === id)?.registration.state;
  }

  $effect(() => {
    if (!d) return;
    const bad = d.sip.rtp_port_min < 1024 || d.sip.rtp_port_max > 65535 || d.sip.rtp_port_min >= d.sip.rtp_port_max;
    sd.setClientError('sip.rtp_port_max', bad ? t('set.net.rtpInvalid') : null);
    sd.setClientError('sip.keepalive_secs', d.sip.keepalive_secs < 0 || d.sip.keepalive_secs > 600 ? t('set.rangeError', { min: 0, max: 600 }) : null);
  });
  const rtpCount = $derived(d ? Math.max(0, d.sip.rtp_port_max - d.sip.rtp_port_min + 1) : 0);
</script>

<Section title={t('set.lines.title')} description={t('set.lines.desc')}>
  {#snippet actions()}
    {#if accounts.length}
      <button class="btn primary sm" onclick={openAdd}><Plus size={15} /> {t('set.lines.add')}</button>
      <button class="btn sm" onclick={() => openTest()}><PhoneCall size={15} /> {t('set.test.title')}</button>
    {/if}
  {/snippet}
  {#if loading}
    {#each [0, 1] as i (i)}
      <div class="acc card"><div class="skeleton" style="height:18px;width:40%"></div><div class="skeleton" style="height:14px;width:70%;margin-top:10px"></div></div>
    {/each}
  {:else if loadError}
    <div class="err small">{loadError} <button class="btn sm" onclick={load}>{t('common.retry')}</button></div>
  {:else if accounts.length === 0}
    <EmptyState illustration="line" title={t('set.lines.emptyTitle')} text={t('set.lines.emptyText')} compact>
      <button class="btn primary" onclick={openAdd}><Router size={16} /> {t('set.lines.setupFritz')}</button>
    </EmptyState>
  {:else}
    <div class="accounts">
      {#each accounts as a (a.id)}
        {@const st = stateOf(a.id)}
        <article class="acc card" class:off={!a.enabled}>
          <div class="acc-head">
            <span class="dot {st ? (regTone(st) === 'off' ? '' : regTone(st)) : ''}"></span>
            <div class="acc-title">
              <h3>{a.name}</h3>
              <div class="muted small mono truncate">{a.username}@{a.registrar}{a.transport === 'tcp' ? ' · TCP' : ''}</div>
            </div>
            {#if a.managed}<span class="badge outline" title={t('settings.managedHint')}><Lock size={11} /> {t('settings.managed')}</span>{/if}
            <Switch size="sm" checked={a.enabled} disabled={a.managed} onchange={(v) => toggleEnabled(a, v)} label={t('set.lines.enabledShort')} />
            <Menu label={t('common.actions')} buttonClass="btn ghost icon sm" width="200px">
              {#snippet trigger()}<EllipsisVertical size={16} />{/snippet}
              {#snippet children(close)}
                <button class="menu-item" role="menuitem" onclick={() => { close(); openEdit(a); }}><Pencil size={15} /> {a.managed ? t('common.view') : t('common.edit')}</button>
                <button class="menu-item" role="menuitem" onclick={() => { close(); openTest(a); }}><PhoneCall size={15} /> {t('set.test.title')}</button>
                {#if !a.managed}
                  <div class="menu-sep"></div>
                  <button class="menu-item danger" role="menuitem" onclick={() => { close(); remove(a); }}><Trash2 size={15} /> {t('common.delete')}</button>
                {/if}
              {/snippet}
            </Menu>
          </div>
          <div class="acc-status"><RegStatus accountId={a.id} /></div>
          <div class="acc-nums">
            {#if a.numbers.length === 0}
              <span class="muted small">{t('set.lines.noNumbersShort')}</span>
            {/if}
            {#each a.numbers as n (n.id ?? n.number)}
              <span class="numchip" title={[n.receive ? t('set.lines.receive') : '', n.send ? t('set.lines.send') : ''].filter(Boolean).join(' · ')}>
                {#if n.default_send}<Star size={12} class="star" />{/if}
                <span class="mono">{formatNumber(n.number)}</span>
                {#if n.label}<span class="lbl">{n.label}</span>{/if}
                {#if !n.receive}<span class="tag">{t('set.lines.sendOnly')}</span>{:else if !n.send}<span class="tag">{t('set.lines.receiveOnly')}</span>{/if}
              </span>
            {/each}
          </div>
          <div class="acc-foot">
            <button class="btn sm" onclick={() => openEdit(a)}><Pencil size={14} /> {a.managed ? t('common.view') : t('common.edit')}</button>
          </div>
        </article>
      {/each}
    </div>
  {/if}
</Section>

{#if d}
  <Section title={t('set.net.title')} description={t('set.net.desc')}>
    <div class="grid-2">
      <Field label={t('set.net.bind')} for="n-bind" help={t('set.net.bindHelp')} managed={isManaged('sip.bind')} error={sd.error('sip.bind')}>
        <input id="n-bind" class="input mono" bind:value={d.sip.bind} disabled={isManaged('sip.bind')} />
      </Field>
      <Field label={t('set.net.rtp')} for="n-rtp1" managed={isManaged('sip.rtp_port_min') || isManaged('sip.rtp_port_max')} error={sd.error('sip.rtp_port_max')} help={t('set.net.rtpHelp', { n: rtpCount })}>
        <div class="range">
          <input id="n-rtp1" type="number" min="1024" max="65535" class="input mono" bind:value={d.sip.rtp_port_min} disabled={isManaged('sip.rtp_port_min')} aria-label={t('set.net.rtpMin')} />
          <span class="muted">–</span>
          <input type="number" min="1024" max="65535" class="input mono" bind:value={d.sip.rtp_port_max} disabled={isManaged('sip.rtp_port_max')} aria-label={t('set.net.rtpMax')} />
        </div>
      </Field>
      <Field label={t('set.net.publicIp')} for="n-pip" optional help={t('set.net.publicIpHelp')} managed={isManaged('sip.public_ip')}>
        <input id="n-pip" class="input mono" value={d.sip.public_ip ?? ''} oninput={(e) => (d.sip.public_ip = (e.currentTarget as HTMLInputElement).value.trim() || null)} disabled={isManaged('sip.public_ip')} placeholder="203.0.113.10" />
      </Field>
      <Field label={t('set.net.stun')} for="n-stun" optional help={t('set.net.stunHelp')} managed={isManaged('sip.stun_server')}>
        <input id="n-stun" class="input mono" value={d.sip.stun_server ?? ''} oninput={(e) => (d.sip.stun_server = (e.currentTarget as HTMLInputElement).value.trim() || null)} disabled={isManaged('sip.stun_server')} placeholder="stun.l.google.com:19302" />
      </Field>
      <Field label={t('set.net.keepalive')} for="n-ka" help={t('set.net.keepaliveHelp')} managed={isManaged('sip.keepalive_secs')} error={sd.error('sip.keepalive_secs')}>
        <input id="n-ka" type="number" min="0" max="600" class="input" bind:value={d.sip.keepalive_secs} disabled={isManaged('sip.keepalive_secs')} />
      </Field>
    </div>
    <Switch bind:checked={d.sip.use_rport} label={t('set.net.rport')} description={t('set.net.rportDesc')} disabled={isManaged('sip.use_rport')} />
    <p class="muted small">{t('set.net.restartNote')}</p>
  </Section>
{/if}

<AccountDialog bind:open={dlgOpen} account={editing} {presets} {accounts} {rules} {onsaved} />
<TestCallDialog bind:open={testOpen} {accounts} accountId={testAccount} />

<style>
  .accounts {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 360px), 1fr));
    gap: var(--sp-4);
  }
  .acc {
    padding: var(--sp-4);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    box-shadow: none;
  }
  .acc.off {
    opacity: 0.7;
  }
  .acc-head {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
  }
  .acc-title {
    flex: 1;
    min-width: 0;
  }
  .acc-title h3 {
    font-size: var(--fs-base);
  }
  .acc-head :global(.switch-row) {
    align-items: center;
  }
  .acc-head :global(.switch-row .lbl) {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  .acc-status {
    padding: var(--sp-2) var(--sp-3);
    background: var(--surface-2);
    border-radius: var(--r-md);
  }
  .acc-nums {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .numchip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 26px;
    padding: 0 10px;
    border-radius: var(--r-full);
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    font-size: var(--fs-sm);
  }
  .numchip :global(.star) {
    color: var(--accent);
    fill: var(--accent);
  }
  .numchip .lbl {
    color: var(--text-3);
  }
  .tag {
    font-size: var(--fs-xs);
    color: var(--text-3);
    border-left: 1px solid var(--border-strong);
    padding-left: 6px;
  }
  .acc-foot {
    display: flex;
    gap: var(--sp-2);
  }
  .range {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .small {
    font-size: var(--fs-sm);
  }
  .err {
    color: var(--danger);
    display: flex;
    gap: var(--sp-3);
    align-items: center;
  }
</style>
