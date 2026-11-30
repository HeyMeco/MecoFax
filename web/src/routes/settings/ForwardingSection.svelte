<script lang="ts">
  import { onMount } from 'svelte';
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import EmptyState from '../../lib/ui/EmptyState.svelte';
  import Menu from '../../lib/ui/Menu.svelte';
  import RuleDialog from './RuleDialog.svelte';
  import { sd, clone } from './draft.svelte';
  import { app, isManaged } from '../../lib/stores/app.svelte';
  import { api } from '../../lib/api/client';
  import type { ForwardRule, OkMessage } from '../../lib/api/types';
  import { t } from '../../lib/i18n/index.svelte';
  import { errorText } from '../../lib/domain';
  import { formatNumber } from '../../lib/util/phone';
  import { toast } from '../../lib/stores/toast.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import { Plus, Pencil, Trash2, FlaskConical, Folder, Mail, Webhook, EllipsisVertical, Send, Eye, EyeOff } from '@lucide/svelte';

  const d = $derived(sd.draft!);
  let rules = $state<ForwardRule[]>([]);
  let loading = $state(true);
  let dlgOpen = $state(false);
  let editing = $state<ForwardRule | null>(null);
  let testing = $state<string | null>(null);
  let testResults = $state<Record<string, OkMessage>>({});

  async function load() {
    try {
      rules = (await api.list<ForwardRule>('/forwarding')).items;
    } catch (e) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    } finally {
      loading = false;
    }
  }
  onMount(load);

  function summary(r: ForwardRule): string {
    const a = r.action;
    if (a.type === 'folder') {
      const fmt = a.format === 'both' ? 'PDF + TIFF' : a.format.toUpperCase();
      return t('set.fwd.sumFolder', { fmt, path: a.path + (a.create_subdirs ? '/' + a.create_subdirs : '') });
    }
    if (a.type === 'email') return t('set.fwd.sumEmail', { to: a.to.join(', ') || '—' });
    return t('set.fwd.sumWebhook', { method: a.method, url: a.url });
  }
  function scope(r: ForwardRule): string {
    if (r.applies_to === 'all') return t('set.fwd.appliesAll');
    const nums = r.number_ids.map((id) => app.numbers.find((n) => n.id === id)).filter(Boolean);
    return nums.map((n) => n!.label || formatNumber(n!.number)).join(', ') || t('set.fwd.appliesNumbers');
  }
  function iconOf(r: ForwardRule) {
    return r.action.type === 'folder' ? Folder : r.action.type === 'email' ? Mail : Webhook;
  }

  async function toggle(r: ForwardRule, v: boolean) {
    const prev = r.enabled;
    r.enabled = v;
    try {
      await api.put(`/forwarding/${r.id}`, clone(r));
    } catch (e) {
      r.enabled = prev;
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    }
  }

  async function test(r: ForwardRule) {
    testing = r.id;
    try {
      const res = await api.post<OkMessage>(`/forwarding/${r.id}/test`);
      testResults = { ...testResults, [r.id]: res };
      toast({ kind: res.ok ? 'success' : 'error', title: res.ok ? t('set.fwd.testOk') : t('set.fwd.testFailed'), message: res.message });
    } catch (e) {
      toast({ kind: 'error', title: t('set.fwd.testFailed'), message: errorText(e) });
    } finally {
      testing = null;
    }
  }

  async function remove(r: ForwardRule) {
    if (!(await confirm({ title: t('set.fwd.deleteTitle', { name: r.name }), message: t('set.fwd.deleteMsg'), confirmLabel: t('common.delete'), danger: true }))) return;
    try {
      await api.del(`/forwarding/${r.id}`);
      rules = rules.filter((x) => x.id !== r.id);
    } catch (e) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    }
  }

  // ---- SMTP ----
  let showPw = $state(false);
  let testTo = $state(app.user?.email ?? app.settings?.general.email ?? '');
  let smtpTesting = $state(false);
  let smtpResult = $state<OkMessage | null>(null);
  $effect(() => {
    if (!d) return;
    sd.setClientError('smtp.port', d.smtp.port < 1 || d.smtp.port > 65535 ? t('set.rangeError', { min: 1, max: 65535 }) : null);
  });

  async function smtpTest() {
    if (sd.dirty && sd.patch?.smtp) {
      const ok = await sd.save();
      if (!ok) return;
    }
    smtpTesting = true;
    smtpResult = null;
    try {
      smtpResult = await api.post<OkMessage>('/settings/smtp/test', { to: testTo.trim() });
    } catch (e) {
      smtpResult = { ok: false, message: errorText(e) };
    } finally {
      smtpTesting = false;
    }
  }
</script>

<Section title={t('set.fwd.title')} description={t('set.fwd.desc')}>
  {#snippet actions()}
    {#if rules.length}<button class="btn primary sm" onclick={() => { editing = null; dlgOpen = true; }}><Plus size={15} /> {t('set.fwd.add')}</button>{/if}
  {/snippet}
  {#if loading}
    <div class="skeleton" style="height:64px"></div>
    <div class="skeleton" style="height:64px"></div>
  {:else if rules.length === 0}
    <EmptyState illustration="generic" title={t('set.fwd.emptyTitle')} text={t('set.fwd.emptyText')} compact>
      <button class="btn primary" onclick={() => { editing = null; dlgOpen = true; }}><Plus size={16} /> {t('set.fwd.add')}</button>
    </EmptyState>
  {:else}
    <ul class="rules">
      {#each rules as r (r.id)}
        {@const Icon = iconOf(r)}
        <li class="rule" class:off={!r.enabled}>
          <span class="ric {r.action.type}"><Icon size={18} /></span>
          <div class="rbody">
            <div class="rname">{r.name}</div>
            <div class="rsum small truncate">{summary(r)}</div>
            <div class="rmeta small">
              <span class="badge">{scope(r)}</span>
              {#if r.only_successful}<span class="badge">{t('set.fwd.onlyOkShort')}</span>{/if}
              {#if r.delete_after_forward}<span class="badge warning">{t('set.fwd.deleteAfterShort')}</span>{/if}
              {#if testResults[r.id]}
                <span class="badge {testResults[r.id].ok ? 'success' : 'danger'}">{testResults[r.id].ok ? t('set.fwd.testOk') : t('set.fwd.testFailed')}</span>
              {/if}
            </div>
          </div>
          <button class="btn sm" onclick={() => test(r)} disabled={testing === r.id}>
            <FlaskConical size={14} />
            {testing === r.id ? t('common.testing') : t('common.test')}
          </button>
          <Switch size="sm" checked={r.enabled} onchange={(v) => toggle(r, v)} label={t('set.fwd.enabled')} />
          <Menu label={t('common.actions')} buttonClass="btn ghost icon sm" width="180px">
            {#snippet trigger()}<EllipsisVertical size={16} />{/snippet}
            {#snippet children(close)}
              <button class="menu-item" role="menuitem" onclick={() => { close(); editing = r; dlgOpen = true; }}><Pencil size={15} /> {t('common.edit')}</button>
              <div class="menu-sep"></div>
              <button class="menu-item danger" role="menuitem" onclick={() => { close(); remove(r); }}><Trash2 size={15} /> {t('common.delete')}</button>
            {/snippet}
          </Menu>
        </li>
      {/each}
    </ul>
  {/if}
</Section>

{#if d}
  <Section id="smtp" title={t('set.smtp.title')} description={t('set.smtp.desc')}>
    <div class="grid-2">
      <Field label={t('set.smtp.host')} for="sm-host" managed={isManaged('smtp.host')} error={sd.error('smtp.host')}>
        <input id="sm-host" class="input mono" bind:value={d.smtp.host} placeholder="smtp.example.de" disabled={isManaged('smtp.host')} />
      </Field>
      <Field label={t('set.smtp.port')} for="sm-port" managed={isManaged('smtp.port')} error={sd.error('smtp.port')}>
        <input id="sm-port" type="number" class="input" bind:value={d.smtp.port} disabled={isManaged('smtp.port')} />
      </Field>
    </div>
    <Field label={t('set.smtp.security')} managed={isManaged('smtp.security')} help={t('set.smtp.securityHelp')}>
      <Segmented
        bind:value={d.smtp.security}
        label={t('set.smtp.security')}
        disabled={isManaged('smtp.security')}
        onchange={(v) => {
          if (v === 'tls' && d.smtp.port === 587) d.smtp.port = 465;
          else if (v === 'starttls' && d.smtp.port === 465) d.smtp.port = 587;
        }}
        options={[
          { value: 'starttls' as const, label: 'STARTTLS' },
          { value: 'tls' as const, label: 'TLS / SSL' },
          { value: 'none' as const, label: t('set.smtp.none') },
        ]}
      />
    </Field>
    <div class="grid-2">
      <Field label={t('set.smtp.username')} for="sm-user" optional managed={isManaged('smtp.username')}>
        <input id="sm-user" class="input" bind:value={d.smtp.username} autocomplete="off" disabled={isManaged('smtp.username')} />
      </Field>
      <Field label={t('set.smtp.password')} for="sm-pw" optional managed={isManaged('smtp.password')}>
        <div class="pw">
          <input
            id="sm-pw"
            class="input"
            type={showPw ? 'text' : 'password'}
            value={d.smtp.password ?? ''}
            oninput={(e) => (d.smtp.password = (e.currentTarget as HTMLInputElement).value || undefined)}
            autocomplete="new-password"
            placeholder={d.smtp.password_set ? t('set.unchanged') : ''}
            disabled={isManaged('smtp.password')}
          />
          <button type="button" class="btn ghost icon sm eye" aria-label={showPw ? t('set.hidePassword') : t('set.showPassword')} onclick={() => (showPw = !showPw)}>
            {#if showPw}<EyeOff size={16} />{:else}<Eye size={16} />{/if}
          </button>
        </div>
      </Field>
    </div>
    <Field label={t('set.smtp.from')} for="sm-from" help={t('set.smtp.fromHelp')} managed={isManaged('smtp.from')} error={sd.error('smtp.from')}>
      <input id="sm-from" class="input" bind:value={d.smtp.from} placeholder="MecoFax <fax@example.de>" disabled={isManaged('smtp.from')} />
    </Field>
    <div class="smtp-test">
      <Field label={t('set.smtp.testTo')} for="sm-to">
        <div class="row">
          <input id="sm-to" type="email" class="input" bind:value={testTo} placeholder="sie@example.de" />
          <button class="btn" onclick={smtpTest} disabled={smtpTesting || !testTo.includes('@') || !d.smtp.host}>
            <Send size={15} />
            {smtpTesting ? t('common.testing') : t('set.smtp.sendTest')}
          </button>
        </div>
      </Field>
      {#if smtpResult}
        <div class="res small" class:ok={smtpResult.ok} class:bad={!smtpResult.ok} role="status">
          <strong>{smtpResult.ok ? t('set.smtp.testOk') : t('set.smtp.testFailed')}</strong>
          {#if smtpResult.message}<span>{smtpResult.message}</span>{/if}
        </div>
      {/if}
    </div>
  </Section>
{/if}

<RuleDialog bind:open={dlgOpen} rule={editing} onsaved={() => load()} />

<style>
  .rules {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .rule {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-elev);
    flex-wrap: wrap;
  }
  .rule.off {
    opacity: 0.65;
  }
  .rule :global(.switch-row .lbl) {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  .ric {
    width: 36px;
    height: 36px;
    border-radius: 10px;
    display: grid;
    place-items: center;
    flex-shrink: 0;
    background: var(--info-soft);
    color: var(--info);
  }
  .ric.email {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .ric.webhook {
    background: var(--warning-soft);
    color: var(--warning);
  }
  .rbody {
    flex: 1;
    min-width: 200px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .rname {
    font-weight: 600;
  }
  .rsum {
    color: var(--text-2);
  }
  .rmeta {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-top: 4px;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .pw {
    position: relative;
  }
  .pw .input {
    padding-right: 40px;
  }
  .eye {
    position: absolute;
    right: 4px;
    top: 4px;
  }
  .smtp-test {
    padding-top: var(--sp-4);
    border-top: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .smtp-test .row {
    flex-wrap: wrap;
  }
  .smtp-test .row .input {
    flex: 1;
    min-width: 200px;
  }
  .res {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-3);
    border-radius: var(--r-md);
  }
  .res.ok {
    background: var(--success-soft);
    color: var(--success-soft-text);
  }
  .res.bad {
    background: var(--danger-soft);
    color: var(--danger-soft-text);
  }
</style>
