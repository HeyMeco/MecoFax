<script lang="ts">
  import Modal from '../../lib/ui/Modal.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import ChipInput from '../../lib/ui/ChipInput.svelte';
  import TemplateInput from './TemplateInput.svelte';
  import type { ForwardAction, ForwardFolder, ForwardRule } from '../../lib/api/types';
  import { api } from '../../lib/api/client';
  import { app } from '../../lib/stores/app.svelte';
  import { t, i18n, fmtBytes } from '../../lib/i18n/index.svelte';
  import { errorText, fieldErrors } from '../../lib/domain';
  import { formatNumber } from '../../lib/util/phone';
  import { renderForwardTemplate, sanitizeFilename } from '../../lib/util/template';
  import { toast } from '../../lib/stores/toast.svelte';
  import { clone } from './draft.svelte';
  import { Folder, Mail, Webhook, Plus, Trash2, FolderOpen, Lock } from '@lucide/svelte';

  interface Props {
    open: boolean;
    rule: ForwardRule | null;
    onsaved: (r: ForwardRule) => void;
  }
  let { open = $bindable(), rule, onsaved }: Props = $props();

  type FolderA = Extract<ForwardAction, { type: 'folder' }>;
  type EmailA = Extract<ForwardAction, { type: 'email' }>;
  type HookA = Extract<ForwardAction, { type: 'webhook' }>;

  const defFolder = (): FolderA => ({ type: 'folder', path: '', filename_template: '{date:yyyy-MM-dd_HH-mm}_{caller_display}_{pages}p', format: 'pdf', create_subdirs: '' });
  const defEmail = (): EmailA => ({
    type: 'email',
    to: [],
    subject_template: (app.settings?.general.language ?? i18n.lang) === 'de' ? 'Fax von {caller_display} ({pages} Seiten)' : 'Fax from {caller_display} ({pages} pages)',
    attach: 'pdf',
    include_preview: true,
  });
  const defHook = (): HookA => ({ type: 'webhook', url: '', method: 'POST', include_document: 'none', headers: {} });

  let name = $state('');
  let enabled = $state(true);
  let appliesTo = $state<'all' | 'numbers'>('all');
  let numberIds = $state<string[]>([]);
  let onlyOk = $state(false);
  let deleteAfter = $state(false);
  let markRead = $state(false);
  let type = $state<'folder' | 'email' | 'webhook'>('folder');
  let folder = $state<FolderA>(defFolder());
  let email = $state<EmailA>(defEmail());
  let hook = $state<HookA>(defHook());
  let headers = $state<{ k: string; v: string }[]>([]);
  let subdirMode = $state<'none' | 'month' | 'custom'>('none');
  let folders = $state<ForwardFolder[]>([]);
  let foldersLoading = $state(false);
  let errors = $state<Record<string, string>>({});
  let saving = $state(false);

  $effect(() => {
    if (!open) return;
    const r = rule ? clone(rule) : null;
    name = r?.name ?? '';
    enabled = r?.enabled ?? true;
    appliesTo = r?.applies_to ?? 'all';
    numberIds = r?.number_ids ?? [];
    onlyOk = r?.only_successful ?? false;
    deleteAfter = r?.delete_after_forward ?? false;
    markRead = r?.mark_read ?? false;
    type = r?.action.type ?? 'folder';
    folder = r?.action.type === 'folder' ? r.action : defFolder();
    email = r?.action.type === 'email' ? r.action : defEmail();
    hook = r?.action.type === 'webhook' ? r.action : defHook();
    headers = Object.entries(hook.headers ?? {}).map(([k, v]) => ({ k, v }));
    subdirMode = !folder.create_subdirs ? 'none' : folder.create_subdirs === '{date:yyyy}/{date:MM}' ? 'month' : 'custom';
    errors = {};
    void loadFolders();
  });

  async function loadFolders() {
    foldersLoading = true;
    try {
      const f = await api.get<ForwardFolder[]>('/forwarding/folders');
      folders = Array.isArray(f) ? f : [];
    } catch {
      folders = [];
    } finally {
      foldersLoading = false;
    }
  }

  const sample = $derived({
    caller: '+49341987650',
    caller_name: 'Müller & Söhne GmbH',
    caller_display: 'Müller & Söhne GmbH',
    called: '0305557788',
    number_label: (app.settings?.general.language ?? i18n.lang) === 'de' ? 'Büro' : 'Office',
    remote_id: '+49 341 987650',
    pages: 3,
    id: '7f3a9c2e',
  });
  const now = new Date();
  const tz = $derived(app.settings?.general.time_zone);
  const exampleFile = $derived.by(() => {
    const base = sanitizeFilename(renderForwardTemplate(folder.filename_template || '{id}', sample, now, tz));
    const sub = folder.create_subdirs ? renderForwardTemplate(folder.create_subdirs, sample, now, tz).split('/').map(sanitizeFilename).join('/') + '/' : '';
    const ext = folder.format === 'tiff' ? '.tif' : '.pdf';
    return `${folder.path || '/mnt/…'}/${sub}${base}${ext}`.replace(/\/+/g, '/');
  });
  const exampleSubject = $derived(renderForwardTemplate(email.subject_template, sample, now, tz));

  const fileChips = $derived([
    { token: '{date:yyyy-MM-dd_HH-mm}', label: t('set.tpl.date') },
    { token: '{caller_display}', label: t('set.fwd.ph.callerDisplay') },
    { token: '{caller}', label: t('set.fwd.ph.caller') },
    { token: '{caller_name}', label: t('set.fwd.ph.callerName') },
    { token: '{called}', label: t('set.fwd.ph.called') },
    { token: '{number_label}', label: t('set.fwd.ph.numberLabel') },
    { token: '{remote_id}', label: t('set.fwd.ph.remoteId') },
    { token: '{pages}', label: t('set.fwd.ph.pages') },
    { token: '{id}', label: t('set.fwd.ph.id') },
  ]);

  const emailRe = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
  const sendNumbers = $derived(app.numbers.filter((n) => n.receive));

  function toggleNumber(id: string, on: boolean) {
    const s = new Set(numberIds);
    if (on) s.add(id);
    else s.delete(id);
    numberIds = [...s];
  }

  function setSubdir(m: 'none' | 'month' | 'custom') {
    subdirMode = m;
    folder.create_subdirs = m === 'none' ? '' : m === 'month' ? '{date:yyyy}/{date:MM}' : folder.create_subdirs || '{date:yyyy}';
  }

  function validate(): boolean {
    const e: Record<string, string> = {};
    if (!name.trim()) e.name = t('field.required');
    if (type === 'folder') {
      if (!folder.path) e.path = t('set.fwd.pickFolder');
      if (!folder.filename_template.trim()) e.filename_template = t('field.required');
    } else if (type === 'email') {
      if (!email.to.length) e.to = t('field.required');
    } else {
      try {
        const u = new URL(hook.url);
        if (!/^https?:$/.test(u.protocol)) throw new Error();
      } catch {
        e.url = t('set.fwd.urlInvalid');
      }
    }
    if (appliesTo === 'numbers' && !numberIds.length) e.number_ids = t('set.fwd.pickNumbers');
    errors = e;
    return !Object.keys(e).length;
  }

  async function save() {
    if (!validate()) return;
    saving = true;
    const action: ForwardAction =
      type === 'folder'
        ? clone(folder)
        : type === 'email'
          ? clone(email)
          : { ...clone(hook), headers: Object.fromEntries(headers.filter((h) => h.k.trim()).map((h) => [h.k.trim(), h.v])) };
    const body = {
      name: name.trim(),
      enabled,
      applies_to: appliesTo,
      number_ids: appliesTo === 'numbers' ? numberIds : [],
      only_successful: onlyOk,
      action,
      delete_after_forward: deleteAfter,
      mark_read: markRead,
    };
    try {
      const saved = rule ? await api.put<ForwardRule>(`/forwarding/${rule.id}`, { ...body, id: rule.id }) : await api.post<ForwardRule>('/forwarding', body);
      toast({ kind: 'success', title: t('set.fwd.saved') });
      onsaved(saved);
      open = false;
    } catch (err) {
      errors = fieldErrors(err);
      toast({ kind: 'error', title: t('set.saveFailed'), message: errorText(err) });
    } finally {
      saving = false;
    }
  }

  const types = [
    { v: 'folder' as const, icon: Folder, label: 'set.fwd.typeFolder' as const, desc: 'set.fwd.typeFolderDesc' as const },
    { v: 'email' as const, icon: Mail, label: 'set.fwd.typeEmail' as const, desc: 'set.fwd.typeEmailDesc' as const },
    { v: 'webhook' as const, icon: Webhook, label: 'set.fwd.typeWebhook' as const, desc: 'set.fwd.typeWebhookDesc' as const },
  ];
</script>

<Modal bind:open size="lg" title={rule ? t('set.fwd.editTitle') : t('set.fwd.addTitle')} persistent={saving}>
  <div class="stack">
    <Field label={t('common.name')} for="fr-name" error={errors.name}>
      <input id="fr-name" class="input" bind:value={name} placeholder={t('set.fwd.namePh')} />
    </Field>

    <div>
      <div class="label" id="fr-type">{t('set.fwd.what')}</div>
      <div class="types" role="radiogroup" aria-labelledby="fr-type">
        {#each types as tp (tp.v)}
          {@const Icon = tp.icon}
          <button type="button" class="type" role="radio" aria-checked={type === tp.v} onclick={() => (type = tp.v)}>
            <Icon size={20} />
            <span class="tt">{t(tp.label)}</span>
            <span class="ds">{t(tp.desc)}</span>
          </button>
        {/each}
      </div>
    </div>

    {#if type === 'folder'}
      <div>
        <div class="label">{t('set.fwd.folder')}</div>
        {#if foldersLoading}
          <div class="skeleton" style="height:54px"></div>
        {:else if folders.length === 0}
          <div class="note small">{t('set.fwd.noFolders')}</div>
        {:else}
          <div class="folders" role="radiogroup" aria-label={t('set.fwd.folder')}>
            {#each folders as f (f.path)}
              <button type="button" class="folder" role="radio" aria-checked={folder.path === f.path} disabled={!f.writable} onclick={() => (folder.path = f.path)}>
                {#if f.writable}<FolderOpen size={18} />{:else}<Lock size={18} />{/if}
                <span class="fp mono">{f.path}</span>
                <span class="fs small">{f.writable ? t('set.fwd.free', { size: fmtBytes(f.free_bytes) }) : t('set.fwd.readOnly')}</span>
              </button>
            {/each}
          </div>
          {#if folders.some((f) => !f.writable)}<div class="help">{t('set.fwd.readOnlyHelp')}</div>{/if}
        {/if}
        {#if errors.path}<div class="error-text">{errors.path}</div>{/if}
      </div>
      <Field label={t('set.fwd.filename')} for="fr-fn" error={errors.filename_template}>
        <TemplateInput id="fr-fn" bind:value={folder.filename_template} chips={fileChips} ariaLabel={t('set.fwd.filename')} />
      </Field>
      <div class="example small"><span class="muted">{t('set.fwd.example')}</span> <code>{exampleFile}</code></div>
      <div class="grid-2">
        <Field label={t('set.fwd.format')}>
          <Segmented
            bind:value={folder.format}
            label={t('set.fwd.format')}
            options={[
              { value: 'pdf' as const, label: 'PDF' },
              { value: 'tiff' as const, label: 'TIFF' },
              { value: 'both' as const, label: t('set.fwd.both') },
            ]}
          />
        </Field>
        <Field label={t('set.fwd.subdirs')}>
          <Segmented
            value={subdirMode}
            label={t('set.fwd.subdirs')}
            onchange={setSubdir}
            options={[
              { value: 'none' as const, label: t('common.none') },
              { value: 'month' as const, label: t('set.fwd.perMonth') },
              { value: 'custom' as const, label: t('set.fwd.custom') },
            ]}
          />
          {#if subdirMode === 'custom'}
            <input class="input mono sm" style="margin-top:8px" bind:value={folder.create_subdirs} aria-label={t('set.fwd.subdirs')} />
          {/if}
        </Field>
      </div>
    {:else if type === 'email'}
      {#if !app.settings?.smtp.host}
        <div class="note warn small">{t('set.fwd.smtpMissing')}</div>
      {/if}
      <Field label={t('set.fwd.recipients')} for="fr-to" error={errors.to} help={t('set.fwd.recipientsHelp')}>
        <ChipInput id="fr-to" bind:values={email.to} placeholder="buchhaltung@example.de" validate={(v) => (emailRe.test(v) ? null : t('field.invalid_email'))} ariaLabel={t('set.fwd.recipients')} />
      </Field>
      <Field label={t('set.fwd.subject')} for="fr-subj">
        <TemplateInput id="fr-subj" bind:value={email.subject_template} chips={fileChips.filter((c) => c.token !== '{id}')} ariaLabel={t('set.fwd.subject')} />
      </Field>
      <div class="example small"><span class="muted">{t('set.fwd.example')}</span> <strong>{exampleSubject}</strong></div>
      <Field label={t('set.fwd.attach')}>
        <Segmented
          bind:value={email.attach}
          label={t('set.fwd.attach')}
          options={[
            { value: 'pdf' as const, label: 'PDF' },
            { value: 'tiff' as const, label: 'TIFF' },
            { value: 'none' as const, label: t('set.fwd.noAttachment') },
          ]}
        />
      </Field>
      <Switch bind:checked={email.include_preview} label={t('set.fwd.includePreview')} description={t('set.fwd.includePreviewDesc')} />
    {:else}
      <div class="hook-row">
        <Field label={t('set.fwd.method')}>
          <select class="select" bind:value={hook.method} aria-label={t('set.fwd.method')}>
            <option>POST</option>
            <option>PUT</option>
          </select>
        </Field>
        <Field label="URL" for="fr-url" error={errors.url}>
          <input id="fr-url" class="input mono" bind:value={hook.url} placeholder="https://example.de/hooks/fax" spellcheck="false" />
        </Field>
      </div>
      <Field label={t('set.fwd.document')}>
        <Segmented
          bind:value={hook.include_document}
          label={t('set.fwd.document')}
          options={[
            { value: 'none' as const, label: t('set.fwd.docNone') },
            { value: 'base64' as const, label: 'Base64 (JSON)' },
            { value: 'multipart' as const, label: 'Multipart' },
          ]}
        />
      </Field>
      <div>
        <div class="label">{t('set.fwd.headers')}</div>
        <div class="headers">
          {#each headers as h, i (i)}
            <div class="hdr">
              <input class="input mono sm" bind:value={h.k} placeholder="X-Api-Key" aria-label={t('set.fwd.headerName')} />
              <input class="input mono sm" bind:value={h.v} placeholder="…" aria-label={t('set.fwd.headerValue')} />
              <button type="button" class="btn ghost icon sm" aria-label={t('common.remove')} onclick={() => (headers = headers.filter((_, j) => j !== i))}><Trash2 size={15} /></button>
            </div>
          {/each}
          <button type="button" class="btn sm subtle add" onclick={() => (headers = [...headers, { k: '', v: '' }])}><Plus size={14} /> {t('set.fwd.addHeader')}</button>
        </div>
      </div>
    {/if}

    <hr />
    <div>
      <div class="label">{t('set.fwd.appliesTo')}</div>
      <Segmented
        bind:value={appliesTo}
        label={t('set.fwd.appliesTo')}
        options={[
          { value: 'all' as const, label: t('set.fwd.appliesAll') },
          { value: 'numbers' as const, label: t('set.fwd.appliesNumbers') },
        ]}
      />
      {#if appliesTo === 'numbers'}
        <div class="nums">
          {#each sendNumbers as n (n.id)}
            <label class="check">
              <input type="checkbox" checked={numberIds.includes(n.id)} onchange={(e) => toggleNumber(n.id, (e.currentTarget as HTMLInputElement).checked)} />
              <span class="mono">{formatNumber(n.number)}</span>
              {#if n.label}<span class="muted">{n.label}</span>{/if}
            </label>
          {:else}
            <span class="muted small">{t('set.fwd.noNumbers')}</span>
          {/each}
        </div>
        {#if errors.number_ids}<div class="error-text">{errors.number_ids}</div>{/if}
      {/if}
    </div>
    <Switch bind:checked={onlyOk} label={t('set.fwd.onlyOk')} description={t('set.fwd.onlyOkDesc')} />
    <Switch bind:checked={markRead} label={t('set.fwd.markRead')} />
    <Switch bind:checked={deleteAfter} label={t('set.fwd.deleteAfter')} description={t('set.fwd.deleteAfterDesc')} />
    <Switch bind:checked={enabled} label={t('set.fwd.enabled')} />
  </div>
  {#snippet footer()}
    <button class="btn" onclick={() => (open = false)} disabled={saving}>{t('common.cancel')}</button>
    <button class="btn primary" onclick={save} disabled={saving}>{saving ? t('common.saving') : t('common.save')}</button>
  {/snippet}
</Modal>

<style>
  .types {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--sp-2);
  }
  @media (max-width: 560px) {
    .types {
      grid-template-columns: 1fr;
    }
  }
  .type {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 4px;
    padding: var(--sp-3);
    border: 1.5px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-elev);
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .type :global(svg) {
    color: var(--text-3);
  }
  .type[aria-checked='true'] {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 55%, var(--bg-elev));
  }
  .type[aria-checked='true'] :global(svg) {
    color: var(--accent);
  }
  .type .tt {
    font-weight: 600;
    font-size: var(--fs-md);
  }
  .type .ds {
    font-size: var(--fs-xs);
    color: var(--text-3);
  }
  .folders {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .folder {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 10px 12px;
    border: 1.5px solid var(--border);
    border-radius: var(--r-md);
    background: var(--bg-elev);
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .folder:disabled {
    cursor: not-allowed;
    opacity: 0.55;
  }
  .folder[aria-checked='true'] {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 55%, var(--bg-elev));
  }
  .folder :global(svg) {
    color: var(--text-3);
    flex-shrink: 0;
  }
  .fp {
    flex: 1;
    font-size: var(--fs-md);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .fs {
    color: var(--text-3);
    white-space: nowrap;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .example {
    margin-top: calc(-1 * var(--sp-2));
    padding: var(--sp-2) var(--sp-3);
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    overflow-wrap: anywhere;
  }
  .example code {
    font-size: var(--fs-sm);
  }
  .note {
    padding: var(--sp-3);
    border-radius: var(--r-md);
    background: var(--bg-sunken);
    color: var(--text-2);
  }
  .note.warn {
    background: var(--warning-soft);
    color: var(--warning-soft-text);
  }
  .hook-row {
    display: grid;
    grid-template-columns: 110px minmax(0, 1fr);
    gap: var(--sp-3);
  }
  .headers {
    display: flex;
    flex-direction: column;
    gap: 6px;
    align-items: stretch;
  }
  .hdr {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.5fr) auto;
    gap: 6px;
  }
  .add {
    align-self: flex-start;
  }
  .nums {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-top: var(--sp-3);
  }
  .check {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-md);
    cursor: pointer;
  }
  hr {
    margin: 0;
  }
</style>
