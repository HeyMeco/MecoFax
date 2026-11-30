<script lang="ts">
  import { onMount } from 'svelte';
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Modal from '../../lib/ui/Modal.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import EmptyState from '../../lib/ui/EmptyState.svelte';
  import { api } from '../../lib/api/client';
  import type { ApiToken } from '../../lib/api/types';
  import { t, fmtDate, fmtRelative } from '../../lib/i18n/index.svelte';
  import { errorText } from '../../lib/domain';
  import { toast } from '../../lib/stores/toast.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import { Plus, Trash2, Copy, Check, KeyRound, TriangleAlert } from '@lucide/svelte';

  let tokens = $state<ApiToken[]>([]);
  let loading = $state(true);
  let createOpen = $state(false);
  let name = $state('');
  let expiry = $state<'30' | '90' | '365' | 'never'>('90');
  let creating = $state(false);
  let nameError = $state<string | null>(null);
  let created = $state<ApiToken | null>(null);
  let resultOpen = $state(false);
  let copied = $state<string | null>(null);

  async function load() {
    try {
      tokens = (await api.list<ApiToken>('/tokens')).items;
    } catch (e) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    } finally {
      loading = false;
    }
  }
  onMount(load);

  function openCreate() {
    name = '';
    expiry = '90';
    nameError = null;
    createOpen = true;
  }

  async function create() {
    if (!name.trim()) {
      nameError = t('field.required');
      return;
    }
    creating = true;
    const expires_at = expiry === 'never' ? undefined : new Date(Date.now() + Number(expiry) * 86400000).toISOString();
    try {
      created = await api.post<ApiToken>('/tokens', { name: name.trim(), expires_at });
      createOpen = false;
      resultOpen = true;
      await load();
    } catch (e) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    } finally {
      creating = false;
    }
  }

  async function revoke(tk: ApiToken) {
    if (!(await confirm({ title: t('set.tok.revokeTitle', { name: tk.name }), message: t('set.tok.revokeMsg'), confirmLabel: t('set.tok.revoke'), danger: true }))) return;
    try {
      await api.del(`/tokens/${tk.id}`);
      tokens = tokens.filter((x) => x.id !== tk.id);
      toast({ kind: 'success', title: t('set.tok.revoked') });
    } catch (e) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    }
  }

  async function copy(text: string, key: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = key;
      toast({ kind: 'success', title: t('common.copied') });
      setTimeout(() => (copied = copied === key ? null : copied), 2000);
    } catch {
      /* ignore */
    }
  }

  const example = $derived(
    `curl -H "Authorization: Bearer ${created?.token ?? 'mfx_…'}" \\\n  -F to=+4930123456 \\\n  -F file=@brief.pdf \\\n  ${location.origin}/api/v1/send`,
  );
  const expired = (tk: ApiToken) => !!tk.expires_at && new Date(tk.expires_at).getTime() < Date.now();
</script>

<Section title={t('set.tok.title')} description={t('set.tok.desc')}>
  {#snippet actions()}
    {#if tokens.length}<button class="btn primary sm" onclick={openCreate}><Plus size={15} /> {t('set.tok.create')}</button>{/if}
  {/snippet}
  {#if loading}
    <div class="skeleton" style="height:120px"></div>
  {:else if tokens.length === 0}
    <EmptyState illustration="generic" title={t('set.tok.emptyTitle')} text={t('set.tok.emptyText')} compact>
      <button class="btn primary" onclick={openCreate}><Plus size={16} /> {t('set.tok.create')}</button>
    </EmptyState>
  {:else}
    <ul class="toks">
      {#each tokens as tk (tk.id)}
        <li class="tok" class:expired={expired(tk)}>
          <span class="ic"><KeyRound size={16} /></span>
          <div class="tb">
            <div class="tn">{tk.name} {#if expired(tk)}<span class="badge danger">{t('set.tok.expired')}</span>{/if}</div>
            <div class="small muted meta">
              <code>{tk.prefix}…</code>
              <span>{t('set.tok.createdOn', { d: fmtDate(tk.created_at) })}</span>
              <span>{tk.last_used_at ? t('set.tok.lastUsed', { d: fmtRelative(tk.last_used_at) }) : t('set.tok.neverUsed')}</span>
              <span>{tk.expires_at ? t('set.tok.expires', { d: fmtDate(tk.expires_at) }) : t('set.tok.noExpiry')}</span>
            </div>
          </div>
          <button class="btn sm ghost danger-text" onclick={() => revoke(tk)}><Trash2 size={14} /> {t('set.tok.revoke')}</button>
        </li>
      {/each}
    </ul>
  {/if}
</Section>

<Section title={t('set.tok.usageTitle')} description={t('set.tok.usageDesc')}>
  <div class="code">
    <pre><code>{example}</code></pre>
    <button class="btn sm copybtn" onclick={() => copy(example, 'ex')}>
      {#if copied === 'ex'}<Check size={14} />{:else}<Copy size={14} />{/if}
      {t('common.copy')}
    </button>
  </div>
  <p class="muted small">{t('set.tok.usageMore')} <code>docs/API.md</code></p>
</Section>

<Modal bind:open={createOpen} size="sm" title={t('set.tok.createTitle')} description={t('set.tok.createDesc')} persistent={creating}>
  <form class="stack" onsubmit={(e) => { e.preventDefault(); create(); }}>
    <Field label={t('common.name')} for="tk-name" error={nameError} help={t('set.tok.nameHelp')}>
      <input id="tk-name" class="input" bind:value={name} placeholder={t('set.tok.namePh')} oninput={() => (nameError = null)} />
    </Field>
    <Field label={t('set.tok.validity')}>
      <Segmented
        bind:value={expiry}
        label={t('set.tok.validity')}
        size="sm"
        full
        options={[
          { value: '30' as const, label: t('set.tok.days', { n: 30 }) },
          { value: '90' as const, label: t('set.tok.days', { n: 90 }) },
          { value: '365' as const, label: t('set.tok.year') },
          { value: 'never' as const, label: t('set.tok.never') },
        ]}
      />
    </Field>
    <button type="submit" hidden aria-hidden="true"></button>
  </form>
  {#snippet footer()}
    <button class="btn" onclick={() => (createOpen = false)} disabled={creating}>{t('common.cancel')}</button>
    <button class="btn primary" onclick={create} disabled={creating}>{creating ? t('common.loading') : t('common.create')}</button>
  {/snippet}
</Modal>

<Modal bind:open={resultOpen} size="md" title={t('set.tok.createdTitle')} onclose={() => (created = null)}>
  <div class="stack">
    <div class="warn small"><TriangleAlert size={16} /> <span>{t('set.tok.onceWarning')}</span></div>
    <div class="secret">
      <code>{created?.token}</code>
      <button class="btn sm primary" onclick={() => created?.token && copy(created.token, 'tok')}>
        {#if copied === 'tok'}<Check size={14} />{:else}<Copy size={14} />{/if}
        {t('common.copy')}
      </button>
    </div>
    <div>
      <div class="label">{t('set.tok.tryIt')}</div>
      <div class="code"><pre><code>{example}</code></pre></div>
    </div>
  </div>
  {#snippet footer()}
    <button class="btn primary" onclick={() => { resultOpen = false; created = null; }}>{t('set.tok.storedIt')}</button>
  {/snippet}
</Modal>

<style>
  .toks {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .tok {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    flex-wrap: wrap;
  }
  .tok.expired {
    opacity: 0.65;
  }
  .ic {
    width: 32px;
    height: 32px;
    border-radius: 8px;
    background: var(--bg-sunken);
    color: var(--text-2);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }
  .tb {
    flex: 1;
    min-width: 200px;
  }
  .tn {
    font-weight: 600;
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    margin-top: 2px;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .code {
    position: relative;
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
  }
  .code pre {
    margin: 0;
    padding: var(--sp-4);
    overflow-x: auto;
    font-size: var(--fs-sm);
    line-height: 1.6;
  }
  .copybtn {
    position: absolute;
    top: 8px;
    right: 8px;
  }
  .warn {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    padding: var(--sp-3);
    border-radius: var(--r-md);
    background: var(--warning-soft);
    color: var(--warning-soft-text);
  }
  .warn :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }
  .secret {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-3);
    border: 1.5px dashed var(--accent);
    border-radius: var(--r-md);
    background: var(--accent-soft);
  }
  .secret code {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: var(--fs-md);
    color: var(--text);
  }
</style>
