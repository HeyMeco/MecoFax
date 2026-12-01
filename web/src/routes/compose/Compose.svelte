<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { api, upload, url, ApiError } from '../../lib/api/client';
  import type { Draft, DraftOptions, DraftRender, Job, Recipient, Upload } from '../../lib/api/types';
  import { app } from '../../lib/stores/app.svelte';
  import { toast } from '../../lib/stores/toast.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import { router, navigate, beforeNavigate } from '../../lib/router.svelte';
  import { t, fmtDateTime, fmtDuration, fmtTime, fmtBytes, fmtSmart } from '../../lib/i18n/index.svelte';
  import { errorText, fieldErrors, estimateSeconds, recipientDisplay, SPEEDS } from '../../lib/domain';
  import { formatNumber, numberProblem } from '../../lib/util/phone';
  import { debounce } from '../../lib/util/keys';
  import Switch from '../../lib/ui/Switch.svelte';
  import Modal from '../../lib/ui/Modal.svelte';
  import PageImage from '../../lib/ui/PageImage.svelte';
  import PageViewer from '../../lib/ui/PageViewer.svelte';
  import RecipientInput from './RecipientInput.svelte';
  import PagesGrid from './PagesGrid.svelte';
  import OptionsPanel from './OptionsPanel.svelte';
  import ContactDialog from '../phonebook/ContactDialog.svelte';
  import type { GridItem, UploadTask } from './types';
  import {
    Upload as UploadIcon,
    FileText,
    Image as ImageIcon,
    FilePlus2,
    Eye,
    Download,
    Send,
    Clock,
    CalendarClock,
    Trash2,
    CircleAlert,
    CircleCheck,
    LoaderCircle,
    Check,
    X,
    ClipboardPaste,
    FileStack,
    PencilLine,
  } from '@lucide/svelte';

  let { draftId }: { draftId?: string } = $props();

  // ---------- state ----------
  let draft = $state<Draft | null>(null);
  let items = $state<GridItem[]>([]);
  let uploads = $state<Record<string, Upload>>({});
  let tasks = $state<UploadTask[]>([]);
  let loading = $state(false);
  let saveState = $state<'idle' | 'pending' | 'saving' | 'saved' | 'error'>('idle');
  let savedAt = $state<Date | null>(null);
  let errors = $state<Record<string, string>>({});
  let others = $state<Draft[]>([]);
  let dragOver = $state(false);
  let previewOpen = $state(false);
  let previewStart = $state(0);
  let render = $state<DraftRender | null>(null);
  let renderLoading = $state(false);
  let sendOpen = $state(false);
  let sending = $state(false);
  let scheduleOn = $state(false);
  let scheduleLocal = $state('');
  let contactOpen = $state(false);
  let contactPrefill = $state<{ name: string; company: string; fax_numbers: { label: string; number: string }[] } | null>(null);
  let fileInput: HTMLInputElement | undefined = $state();
  let rcptInput: RecipientInput | undefined = $state();
  let renderVersion = $state(0);
  // "Write text" editor: typed text becomes a plain text upload.
  let textOpen = $state(false);
  let textBody = $state('');
  let textEditing = $state<string | null>(null); // upload id being edited, null = new text
  let textSaving = $state(false);
  let textError = $state('');
  let keySeq = 0;
  let creating: Promise<Draft> | null = null;

  const s = $derived(app.settings);
  const senders = $derived(app.numbers.filter((n) => n.send));
  const defaultSender = $derived(senders.find((n) => n.default_send) ?? senders[0]);

  function defaultOptions(): DraftOptions {
    return {
      resolution: s?.fax.default_resolution ?? 'fine',
      dither: s?.fax.default_dither ?? 'threshold',
      threshold: s?.fax.default_threshold ?? 160,
      brightness: 0,
      contrast: 0,
      fit: s?.fax.default_fit ?? 'contain',
      auto_rotate: s?.fax.default_auto_rotate ?? true,
      ecm: null,
      max_speed: null,
      header: null,
    };
  }

  // Local editable fields (mirrors the draft)
  let recipients = $state<Recipient[]>([]);
  let subject = $state('');
  let coverOn = $state(false);
  let coverMsg = $state('');
  let fromNumber = $state<string | null>(null);
  let options = $state<DraftOptions>(defaultOptions());
  // debounced copy of options for thumbnails
  let renderOptions = $state<DraftOptions>(defaultOptions());
  const syncRenderOptions = debounce((o: DraftOptions) => (renderOptions = o), 350);

  function withKeys(list: Draft['items']): GridItem[] {
    return list.map((it) => ({ ...it, key: `k${++keySeq}` }));
  }

  function applyDraft(d: Draft) {
    draft = d;
    recipients = d.recipients;
    subject = d.subject;
    coverOn = d.cover.enabled;
    coverMsg = d.cover.message;
    fromNumber = d.from_number_id;
    options = { ...defaultOptions(), ...d.options };
    renderOptions = options;
    items = withKeys(d.items);
    scheduleOn = !!d.schedule_at;
    scheduleLocal = d.schedule_at ? toLocalInput(new Date(d.schedule_at)) : '';
    void loadUploadMeta(d.items.map((i) => i.upload_id));
  }

  async function loadUploadMeta(ids: string[]) {
    const missing = [...new Set(ids)].filter((id) => !uploads[id]);
    const res = await Promise.all(missing.map((id) => api.get<Upload>(`/uploads/${id}`).catch(() => null)));
    const next = { ...uploads };
    for (const u of res) if (u) next[u.id] = u;
    uploads = next;
  }

  function toLocalInput(d: Date): string {
    const p = (n: number) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`;
  }

  // ---------- load / create ----------
  async function loadDraft(id: string) {
    loading = true;
    try {
      const d = await api.get<Draft>(`/drafts/${id}`);
      applyDraft(d);
      saveState = 'saved';
      savedAt = new Date(d.updated_at);
    } catch (e) {
      toast({ kind: 'error', title: t('compose.draftMissing'), message: errorText(e) });
      navigate('/send', { replace: true, force: true });
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    const id = draftId;
    if (id && id !== draft?.id) void loadDraft(id);
    else if (!id && draft && !creating) untrack(() => resetFresh());
  });

  function resetFresh() {
    save.cancel();
    draft = null;
    saveState = 'idle';
    recipients = [];
    subject = '';
    coverMsg = '';
    coverOn = s?.fax.cover_page_default ?? false;
    fromNumber = null;
    items = [];
    tasks = [];
    errors = {};
    options = defaultOptions();
    renderOptions = options;
    scheduleOn = false;
    scheduleLocal = '';
  }

  onMount(() => {
    if (!draftId) {
      // Prefill from query (?to=&name=&contact=)
      const to = router.query.get('to');
      if (to) recipients = [{ number: to, name: router.query.get('name') ?? '', company: '', contact_id: router.query.get('contact') }];
      coverOn = s?.fax.cover_page_default ?? false;
      void api
        .list<Draft>('/drafts')
        .then((r) => (others = r.items.filter((d) => d.id !== draft?.id)))
        .catch(() => {});
      if (!to) setTimeout(() => rcptInput?.focus(), 50);
    }
    const onUnload = (e: BeforeUnloadEvent) => {
      if (saveState === 'pending' || saveState === 'saving' || tasks.some((x) => x.status === 'uploading' || x.status === 'queued')) {
        save.flush();
        e.preventDefault();
      }
    };
    window.addEventListener('beforeunload', onUnload);
    const offGuard = beforeNavigate(async () => {
      if (tasks.some((x) => x.status === 'uploading' || x.status === 'queued')) {
        return confirm({ title: t('compose.leaveUploading'), message: t('common.unsavedLeave'), confirmLabel: t('common.leave'), cancelLabel: t('common.stay'), danger: true });
      }
      if (save.pending()) save.flush();
      if (saveState === 'error') {
        return confirm({ title: t('common.unsavedChanges'), message: t('common.unsavedLeave'), confirmLabel: t('common.leave'), cancelLabel: t('common.stay'), danger: true });
      }
      return true;
    });
    return () => {
      window.removeEventListener('beforeunload', onUnload);
      offGuard();
      if (save.pending()) save.flush();
    };
  });

  function payload(): Omit<Draft, 'id' | 'created_at' | 'updated_at'> {
    return {
      recipients,
      from_number_id: fromNumber,
      subject,
      cover: { enabled: coverOn, message: coverMsg },
      items: items.map(({ upload_id, source_page, rotation }) => ({ upload_id, source_page, rotation })),
      options,
      schedule_at: scheduleOn && scheduleLocal ? new Date(scheduleLocal).toISOString() : null,
    };
  }

  /** Ensures a server-side draft exists (created lazily on first change). */
  async function ensureDraft(): Promise<Draft> {
    if (draft) return draft;
    if (!creating) {
      creating = api.post<Draft>('/drafts', payload()).then((d) => {
        draft = d;
        history.replaceState(null, '', `/send/${d.id}`);
        router.path = `/send/${d.id}`;
        return d;
      });
    }
    try {
      return await creating;
    } finally {
      creating = null;
    }
  }

  const hasContent = $derived(recipients.length > 0 || items.length > 0 || subject.trim() !== '' || coverMsg.trim() !== '');

  let inflight: Promise<void> | null = null;
  async function doSave() {
    if (!draft && !hasContent) return;
    saveState = 'saving';
    try {
      const d = await ensureDraft();
      const r = await api.put<Draft>(`/drafts/${d.id}`, { ...d, ...payload() });
      draft = r;
      if (!save.pending()) saveState = 'saved';
      savedAt = new Date();
      renderVersion++;
    } catch (e) {
      saveState = 'error';
      if (e instanceof ApiError && e.code === 'not_found') {
        draft = null;
      }
    }
  }
  // Saves are serialized so an older PUT never overwrites a newer one.
  const save = debounce(async () => {
    while (inflight) await inflight;
    inflight = doSave().finally(() => (inflight = null));
    await inflight;
  }, 700);

  function changed() {
    saveState = 'pending';
    save();
  }

  // ---------- recipients ----------
  function setRecipients(r: Recipient[]) {
    recipients = r;
    delete errors.recipients;
    errors = { ...errors };
    changed();
  }
  function addContactFor(r: Recipient) {
    contactPrefill = { name: r.name, company: r.company, fax_numbers: [{ label: '', number: r.number }] };
    contactOpen = true;
  }

  // ---------- uploads ----------
  const ACCEPT = '.pdf,.png,.jpg,.jpeg,.gif,.webp,.bmp,.tif,.tiff,.txt,application/pdf,image/*,text/plain';
  let taskSeq = 0;
  let running = false;

  function addFiles(files: File[]) {
    if (!files.length) return;
    const fresh: UploadTask[] = files.map((f) => ({ id: ++taskSeq, name: f.name, size: f.size, progress: 0, status: 'queued', file: f }));
    tasks = [...tasks, ...fresh];
    void runQueue();
  }

  async function runQueue() {
    if (running) return;
    running = true;
    try {
      let next: UploadTask | undefined;
      while ((next = tasks.find((x) => x.status === 'queued'))) {
        const task = next;
        update(task.id, { status: 'uploading' });
        try {
          // Upload standalone (POST /uploads) and append the pages locally; the autosave PUT then
          // persists the order. This avoids races between concurrent uploads and draft saves.
          const h = upload<Upload[]>('/uploads', [task.file], (p) => update(task.id, { progress: p }));
          const ups = await h.promise;
          const added: Draft['items'] = [];
          const meta = { ...uploads };
          for (const u of ups) {
            meta[u.id] = u;
            for (let p = 0; p < Math.max(1, u.source_pages); p++) added.push({ upload_id: u.id, source_page: p, rotation: '0' });
          }
          uploads = meta;
          items = [...items, ...withKeys(added)];
          update(task.id, { status: 'done', progress: 1 });
          delete errors.items;
          changed();
          setTimeout(() => (tasks = tasks.filter((x) => x.id !== task.id)), 2500);
        } catch (e) {
          update(task.id, { status: 'error', error: errorText(e) });
        }
      }
    } finally {
      running = false;
    }
  }

  function update(id: number, p: Partial<UploadTask>) {
    tasks = tasks.map((x) => (x.id === id ? { ...x, ...p } : x));
  }

  function onDrop(e: DragEvent) {
    e.preventDefault();
    dragOver = false;
    const files = Array.from(e.dataTransfer?.files ?? []);
    addFiles(files);
  }
  let dragDepth = 0;
  function onDragEnter(e: DragEvent) {
    if (!e.dataTransfer?.types.includes('Files')) return;
    e.preventDefault();
    dragDepth++;
    dragOver = true;
  }
  function onDragLeave() {
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) dragOver = false;
  }

  function onPaste(e: ClipboardEvent) {
    const target = e.target as HTMLElement;
    const files = Array.from(e.clipboardData?.files ?? []);
    if (!files.length) return;
    if (target.closest('input, textarea') && !files.some((f) => f.type.startsWith('image/'))) return;
    e.preventDefault();
    const named = files.map((f, i) =>
      f.name && f.name !== 'image.png' ? f : new File([f], `${t('compose.pastedImage')} ${new Date().toLocaleTimeString().replace(/:/g, '-')}${i ? `-${i}` : ''}.png`, { type: f.type }),
    );
    addFiles(named);
    toast({ kind: 'info', title: t('compose.pasted', { n: named.length }) });
  }

  async function pasteFromClipboard() {
    try {
      const clip = await navigator.clipboard.read();
      const files: File[] = [];
      for (const item of clip) {
        const type = item.types.find((ty) => ty.startsWith('image/'));
        if (type) {
          const blob = await item.getType(type);
          files.push(new File([blob], `${t('compose.pastedImage')}.png`, { type }));
        }
      }
      if (files.length) addFiles(files);
      else toast({ kind: 'info', title: t('compose.clipboardEmpty') });
    } catch {
      toast({ kind: 'info', title: t('compose.pasteHint') });
    }
  }

  // ---------- write text ----------
  // Mirrors the server's text layout (crates/render/src/textdoc.rs): 80 columns, 60 lines per A4 page.
  const TEXT_COLS = 80;
  const TEXT_LINES = 60;
  const textPages = $derived(
    textBody
      .split('\f')
      .reduce((n, part) => n + Math.max(1, Math.ceil(part.split('\n').reduce((l, line) => l + Math.max(1, Math.ceil(line.length / TEXT_COLS)), 0) / TEXT_LINES)), 0),
  );

  function openText() {
    // A new text keeps an unsent draft from before; switching from editing starts empty.
    if (textEditing) textBody = '';
    textEditing = null;
    textError = '';
    textOpen = true;
  }

  async function editText(uploadId: string) {
    try {
      const res = await fetch(url(`/uploads/${uploadId}/original`), { credentials: 'same-origin' });
      if (!res.ok) throw new Error(res.statusText);
      textBody = await res.text();
      textEditing = uploadId;
      textError = '';
      textOpen = true;
    } catch (e) {
      toast({ kind: 'error', title: t('compose.text.loadFailed'), message: errorText(e) });
    }
  }

  function textFilename(): string {
    const prev = textEditing ? uploads[textEditing]?.filename : null;
    if (prev) return prev;
    const first = textBody.split('\n').find((l) => l.trim())?.trim() ?? '';
    const base = first.replace(/[\\/:*?"<>|\x00-\x1f]+/g, ' ').replace(/\s+/g, ' ').slice(0, 40).trim();
    return `${base || t('compose.text.default')}.txt`;
  }

  async function saveText() {
    if (!textBody.trim()) {
      textError = t('compose.text.empty');
      return;
    }
    const file = new File([textBody], textFilename(), { type: 'text/plain' });
    if (!textEditing) {
      addFiles([file]);
      textBody = '';
      textOpen = false;
      return;
    }
    // Editing: upload the new text, then swap its pages in where the old ones were.
    textSaving = true;
    try {
      const [u] = await upload<Upload[]>('/uploads', [file]).promise;
      uploads = { ...uploads, [u.id]: u };
      const old = textEditing;
      const at = items.findIndex((it) => it.upload_id === old);
      const fresh = withKeys(Array.from({ length: Math.max(1, u.source_pages) }, (_, p) => ({ upload_id: u.id, source_page: p, rotation: '0' as const })));
      const rest = items.filter((it) => it.upload_id !== old);
      const pos = at < 0 ? rest.length : items.slice(0, at).filter((it) => it.upload_id !== old).length;
      setItems([...rest.slice(0, pos), ...fresh, ...rest.slice(pos)]);
      textOpen = false;
      textBody = '';
      textEditing = null;
    } catch (e) {
      textError = errorText(e);
    } finally {
      textSaving = false;
    }
  }

  // ---------- pages ----------
  function previewUrl(it: GridItem): string {
    const o = renderOptions;
    return url(`/uploads/${it.upload_id}/pages/${it.source_page}/preview.png`, {
      resolution: o.resolution,
      dither: o.dither,
      threshold: o.dither === 'threshold' ? o.threshold : undefined,
      brightness: o.brightness || undefined,
      contrast: o.contrast || undefined,
      fit: o.fit,
      auto_rotate: o.auto_rotate ? undefined : 'false',
      rotation: it.rotation === '0' ? undefined : it.rotation,
    });
  }

  function setItems(next: GridItem[]) {
    items = next;
    delete errors.items;
    errors = { ...errors };
    changed();
  }

  function setOptions(o: DraftOptions) {
    options = o;
    syncRenderOptions(o);
    changed();
  }

  const pageCount = $derived(items.length + (coverOn ? 1 : 0));
  const bps = $derived(SPEEDS.find((x) => x.value === (options.max_speed ?? s?.fax.max_speed))?.bps ?? 33600);
  const estSecs = $derived(pageCount ? estimateSeconds(pageCount, options.resolution, bps) : 0);
  const validRecipients = $derived(recipients.filter((r) => !numberProblem(r.number)));
  const uploading = $derived(tasks.some((x) => x.status === 'uploading' || x.status === 'queued'));
  const canSend = $derived(validRecipients.length > 0 && validRecipients.length === recipients.length && pageCount > 0 && !uploading);
  const sendBlocker = $derived(
    recipients.length === 0
      ? t('compose.need.recipient')
      : validRecipients.length !== recipients.length
        ? t('compose.need.validNumbers')
        : pageCount === 0
          ? t('compose.need.pages')
          : uploading
            ? t('compose.need.uploads')
            : null,
  );

  // ---------- preview as sent ----------
  async function openPreview(start = 0) {
    previewStart = start;
    previewOpen = true;
    renderLoading = true;
    render = null;
    try {
      save.flush();
      const d = await ensureDraft();
      await waitSaved();
      render = await api.get<DraftRender>(`/drafts/${d.id}/render`);
    } catch (e) {
      toast({ kind: 'error', title: errorText(e) });
      previewOpen = false;
    } finally {
      renderLoading = false;
    }
  }

  async function waitSaved() {
    for (let i = 0; i < 50 && (saveState === 'saving' || save.pending() || inflight); i++) {
      if (save.pending()) save.flush();
      await new Promise((r) => setTimeout(r, 100));
    }
  }

  // Cover preview (first page of the final document)
  const coverUrl = $derived(
    draft && coverOn ? url(`/drafts/${draft.id}/pages/0/preview.png`, { v: renderVersion }) : null,
  );

  // ---------- schedule ----------
  function preset(kind: 'hour' | 'evening' | 'morning') {
    const d = new Date();
    if (kind === 'hour') d.setHours(d.getHours() + 1, d.getMinutes(), 0, 0);
    else if (kind === 'evening') {
      d.setHours(20, 0, 0, 0);
      if (d.getTime() < Date.now()) d.setDate(d.getDate() + 1);
    } else {
      d.setDate(d.getDate() + 1);
      d.setHours(8, 0, 0, 0);
    }
    scheduleLocal = toLocalInput(d);
    changed();
  }
  const scheduleDate = $derived(scheduleOn && scheduleLocal ? new Date(scheduleLocal) : null);
  const scheduleInPast = $derived(!!scheduleDate && scheduleDate.getTime() < Date.now() - 60000);

  // ---------- send ----------
  async function doSend() {
    sending = true;
    try {
      save.flush();
      const d = await ensureDraft();
      await waitSaved();
      await api.put<Draft>(`/drafts/${d.id}`, { ...d, ...payload() });
      const r = await api.post<{ jobs: Job[] }>(`/drafts/${d.id}/send`);
      saveState = 'idle';
      draft = null;
      sendOpen = false;
      toast({
        kind: 'success',
        title: scheduleOn ? t('compose.scheduledToast', { n: r.jobs.length }) : t('compose.sentToast', { n: r.jobs.length }),
      });
      navigate(`/outbox?highlight=${r.jobs.map((j) => j.id).join(',')}`, { force: true });
    } catch (e) {
      const fe = fieldErrors(e);
      if (Object.keys(fe).length) {
        // Server paths like "recipients.0.number" → show on the recipients field.
        const mapped: Record<string, string> = {};
        for (const [k, v] of Object.entries(fe)) mapped[k.split('.')[0]] = v;
        errors = mapped;
        sendOpen = false;
      }
      toast({ kind: 'error', title: t('compose.sendFailed'), message: errorText(e) });
    } finally {
      sending = false;
    }
  }

  async function discard() {
    const ok = await confirm({ title: t('compose.discardTitle'), message: t('compose.discardText'), confirmLabel: t('compose.discard'), danger: true });
    if (!ok) return;
    save.cancel();
    const id = draft?.id;
    draft = null;
    saveState = 'idle';
    if (id) await api.del(`/drafts/${id}`).catch(() => {});
    resetFresh();
    navigate('/send', { force: true });
  }

  async function deleteOther(d: Draft) {
    others = others.filter((x) => x.id !== d.id);
    await api.del(`/drafts/${d.id}`).catch(() => {});
  }

  function fileIcon(name: string) {
    return /\.(png|jpe?g|gif|webp|bmp|tiff?)$/i.test(name) ? ImageIcon : FileText;
  }
</script>

<svelte:window onpaste={onPaste} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="page compose"
  ondragenter={onDragEnter}
  ondragover={(e) => {
    if (e.dataTransfer?.types.includes('Files')) e.preventDefault();
  }}
  ondragleave={onDragLeave}
  ondrop={onDrop}
>
  <div class="page-head">
    <div>
      <h1>{t('compose.title')}</h1>
      <div class="sub save-state" aria-live="polite">
        {#if saveState === 'saving' || saveState === 'pending'}
          <LoaderCircle size={13} class="spin" /> {t('compose.saving')}
        {:else if saveState === 'saved' && savedAt}
          <Check size={13} /> {t('compose.savedAt', { time: fmtTime(savedAt) })}
        {:else if saveState === 'error'}
          <CircleAlert size={13} /> <span class="err">{t('compose.saveError')}</span>
          <button class="linkish" onclick={() => save()}>{t('common.retry')}</button>
        {:else}
          {t('compose.subtitle')}
        {/if}
      </div>
    </div>
    <div class="spacer"></div>
    {#if draft || hasContent}
      <button class="btn ghost" onclick={discard}><Trash2 size={16} /> {t('compose.discard')}</button>
    {/if}
  </div>

  {#if !draftId && !draft && others.length > 0}
    <div class="card drafts">
      <div class="drafts-head"><FileStack size={16} /> <strong>{t('compose.drafts.title', { n: others.length })}</strong></div>
      <ul>
        {#each others.slice(0, 4) as d (d.id)}
          <li>
            <a href="/send/{d.id}" class="d-main">
              <span class="truncate">{d.recipients.length ? d.recipients.map(recipientDisplay).join(', ') : t('compose.drafts.noRecipient')}</span>
              <span class="muted small">{d.subject ? `${d.subject} · ` : ''}{t('common.pages', { n: d.items.length + (d.cover.enabled ? 1 : 0) })} · {fmtSmart(d.updated_at)}</span>
            </a>
            <a class="btn sm" href="/send/{d.id}">{t('compose.drafts.resume')}</a>
            <button class="btn ghost icon sm" aria-label={t('common.delete')} onclick={() => deleteOther(d)}><X size={14} /></button>
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  {#if loading}
    <div class="layout">
      <div class="main"><div class="card skeleton" style="height:120px"></div><div class="card skeleton" style="height:360px"></div></div>
      <div class="side"><div class="card skeleton" style="height:420px"></div></div>
    </div>
  {:else}
    <div class="layout">
      <div class="main">
        <!-- Recipients -->
        <section class="card sec" aria-labelledby="sec-rcpt">
          <div class="sec-title">
            <span class="step">1</span>
            <h2 id="sec-rcpt">{t('compose.recipients')}</h2>
            {#if recipients.length > 1}<span class="badge">{t('compose.rcpt.count', { n: recipients.length })}</span>{/if}
          </div>
          <RecipientInput bind:this={rcptInput} {recipients} onchange={setRecipients} onaddcontact={addContactFor} error={errors.recipients} />
          <div class="row-2">
            {#if senders.length > 1}
              <div>
                <label class="label" for="c-from">{t('compose.sender')}</label>
                <select
                  id="c-from"
                  class="select"
                  value={fromNumber ?? ''}
                  onchange={(e) => {
                    fromNumber = e.currentTarget.value || null;
                    changed();
                  }}
                >
                  <option value="">{t('common.default')}{defaultSender ? ` · ${defaultSender.label || formatNumber(defaultSender.number)}` : ''}</option>
                  {#each senders as n (n.id)}
                    <option value={n.id}>{n.label ? `${n.label} · ` : ''}{formatNumber(n.number)}</option>
                  {/each}
                </select>
              </div>
            {/if}
            <div class:full={senders.length <= 1}>
              <label class="label" for="c-subj">{t('compose.subject')} <span class="opt">{t('common.optional')}</span></label>
              <input id="c-subj" class="input" bind:value={subject} oninput={changed} placeholder={t('compose.subjectPh')} maxlength="120" />
            </div>
          </div>
        </section>

        <!-- Documents -->
        <section class="card sec" aria-labelledby="sec-docs">
          <div class="sec-title">
            <span class="step">2</span>
            <h2 id="sec-docs">{t('compose.documents')}</h2>
            {#if items.length}<span class="badge">{t('common.pages', { n: items.length })}</span>{/if}
            <div class="spacer"></div>
            {#if items.length}
              <button class="btn sm" onclick={openText} aria-label={t('compose.text.write')}><PencilLine size={15} /> <span class="hide-mobile">{t('compose.text.write')}</span></button>
              <button class="btn sm" onclick={() => fileInput?.click()} aria-label={t('compose.addFiles')}><FilePlus2 size={15} /> <span class="hide-mobile">{t('compose.addFiles')}</span></button>
            {/if}
          </div>
          <input bind:this={fileInput} type="file" multiple accept={ACCEPT} hidden onchange={(e) => { addFiles(Array.from(e.currentTarget.files ?? [])); e.currentTarget.value = ''; }} />

          {#if items.length === 0}
            <button class="drop" class:over={dragOver} onclick={() => fileInput?.click()}>
              <span class="drop-ico"><UploadIcon size={26} /></span>
              <span class="drop-title">{t('compose.drop.title')}</span>
              <span class="drop-sub">{t('compose.drop.sub')}</span>
              <span class="drop-types">PDF · JPG · PNG · TIFF · TXT · {t('compose.drop.max')}</span>
            </button>
            <div class="paste-row">
              <button class="btn sm" onclick={openText}><PencilLine size={15} /> {t('compose.text.write')}</button>
              <button class="btn ghost sm" onclick={pasteFromClipboard}><ClipboardPaste size={15} /> {t('compose.pasteBtn')}</button>
              <span class="muted small">{t('compose.pasteKbd')}</span>
            </div>
          {/if}

          {#if tasks.length}
            <ul class="tasks">
              {#each tasks as task (task.id)}
                {@const Icon = fileIcon(task.name)}
                <li class={task.status}>
                  <Icon size={18} />
                  <div class="t-main">
                    <div class="t-top">
                      <span class="truncate">{task.name}</span>
                      <span class="muted small nowrap">{fmtBytes(task.size)}</span>
                    </div>
                    {#if task.status === 'error'}
                      <div class="t-err">{task.error}</div>
                    {:else}
                      <div class="progress" class:indeterminate={task.status === 'uploading' && task.progress >= 1}>
                        <span style:width="{Math.round(task.progress * 100)}%"></span>
                      </div>
                      <div class="muted small">
                        {task.status === 'queued' ? t('compose.task.queued') : task.status === 'done' ? t('compose.task.done') : task.progress >= 1 ? t('compose.task.converting') : t('compose.task.uploading', { p: Math.round(task.progress * 100) })}
                      </div>
                    {/if}
                  </div>
                  {#if task.status === 'done'}<CircleCheck size={18} class="ok" />{/if}
                  {#if task.status === 'error'}
                    <button class="btn ghost icon sm" aria-label={t('common.dismiss')} onclick={() => (tasks = tasks.filter((x) => x.id !== task.id))}><X size={14} /></button>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}

          {#if items.length}
            <PagesGrid {items} {uploads} {previewUrl} onchange={setItems} onopen={(i) => openPreview(i + (coverOn ? 1 : 0))} onedit={editText} offset={coverOn ? 1 : 0} />
          {/if}
          {#if errors.items}<div class="error-text">{errors.items}</div>{/if}
        </section>

        <!-- Cover page -->
        <section class="card sec" aria-labelledby="sec-cover">
          <div class="sec-title">
            <span class="step">3</span>
            <h2 id="sec-cover">{t('compose.cover')}</h2>
            <div class="spacer"></div>
            <Switch bind:checked={coverOn} label={coverOn ? t('common.on') : t('common.off')} onchange={changed} />
          </div>
          {#if coverOn}
            <div class="cover">
              <div class="cover-form">
                <label class="label" for="c-msg">{t('compose.coverMsg')}</label>
                <textarea id="c-msg" class="textarea" rows="7" bind:value={coverMsg} oninput={changed} placeholder={t('compose.coverMsgPh')}></textarea>
                <p class="help">{t('compose.coverHelp')}</p>
              </div>
              <button class="cover-prev" onclick={() => openPreview(0)} aria-label={t('compose.coverPreview')} title={t('compose.coverPreview')}>
                {#if coverUrl}
                  <PageImage src={coverUrl} width={220} alt={t('compose.coverPreview')} />
                {:else}
                  <div class="cover-ph paper"><span class="muted small">{t('compose.coverPreviewPending')}</span></div>
                {/if}
              </button>
            </div>
          {:else}
            <p class="muted small">{t('compose.coverOffHint')}</p>
          {/if}
        </section>
      </div>

      <!-- Side: options + send -->
      <aside class="side">
        <div class="card sec sticky">
          <h2 class="side-title">{t('compose.summary')}</h2>
          <dl class="sum">
            <dt>{t('compose.recipients')}</dt>
            <dd>{recipients.length || '—'}</dd>
            <dt>{t('compose.pagesLabel')}</dt>
            <dd>{pageCount}{coverOn && pageCount ? ` (${t('compose.inclCover')})` : ''}</dd>
            <dt>{t('compose.estTime')}</dt>
            <dd>{estSecs ? `≈ ${fmtDuration(estSecs)}` : '—'}{recipients.length > 1 && estSecs ? ` × ${recipients.length}` : ''}</dd>
          </dl>
          <div class="prev-btns">
            <button class="btn block" onclick={() => openPreview(0)} disabled={pageCount === 0}><Eye size={16} /> {t('compose.previewAsSent')}</button>
            {#if draft && pageCount > 0}
              <a class="btn ghost block sm" href={url(`/drafts/${draft.id}/pdf`)} data-native target="_blank" rel="noopener" onclick={() => save.flush()}><Download size={15} /> {t('compose.downloadPdf')}</a>
            {/if}
          </div>

          <div class="divider"></div>
          <OptionsPanel {options} onchange={setOptions} />
          <div class="divider"></div>

          <Switch
            bind:checked={scheduleOn}
            label={t('compose.later')}
            description={t('compose.laterHint')}
            onchange={(v) => {
              if (v && !scheduleLocal) preset('hour');
              changed();
            }}
          />
          {#if scheduleOn}
            <div class="sched">
              <input class="input" type="datetime-local" bind:value={scheduleLocal} min={toLocalInput(new Date())} onchange={changed} aria-label={t('compose.laterAt')} aria-invalid={scheduleInPast} />
              <div class="presets">
                <button class="btn subtle sm" onclick={() => preset('hour')}>{t('compose.inOneHour')}</button>
                <button class="btn subtle sm" onclick={() => preset('evening')}>{t('compose.tonight')}</button>
                <button class="btn subtle sm" onclick={() => preset('morning')}>{t('compose.tomorrowMorning')}</button>
              </div>
              {#if scheduleInPast}<div class="error-text">{t('compose.inPast')}</div>{/if}
            </div>
          {/if}

          <button class="btn primary lg block send" disabled={!canSend || scheduleInPast} onclick={() => (sendOpen = true)}>
            {#if scheduleOn}<CalendarClock size={18} /> {t('compose.schedule')}{:else}<Send size={18} /> {t('compose.sendNow')}{/if}
          </button>
          {#if sendBlocker}<p class="blocker">{sendBlocker}</p>{/if}
        </div>
      </aside>
    </div>
  {/if}

  {#if dragOver}
    <div class="drop-overlay" aria-hidden="true">
      <div class="drop-card"><UploadIcon size={34} /><span>{t('compose.drop.release')}</span></div>
    </div>
  {/if}
</div>

<!-- Mobile sticky send bar -->
<div class="mobile-bar">
  <div class="mb-info">
    <strong>{t('common.pages', { n: pageCount })}</strong>
    <span class="muted small">{recipients.length ? t('compose.rcpt.count', { n: recipients.length }) : t('compose.need.recipient')}</span>
  </div>
  <button class="btn" onclick={() => openPreview(0)} disabled={pageCount === 0} aria-label={t('compose.previewAsSent')}><Eye size={18} /></button>
  <button class="btn primary" disabled={!canSend || scheduleInPast} onclick={() => (sendOpen = true)}><Send size={18} /> {scheduleOn ? t('compose.schedule') : t('common.send')}</button>
</div>

<!-- Preview as sent -->
<Modal bind:open={previewOpen} size="full" title={t('compose.previewTitle')} description={t('compose.previewDesc')} bodyClass="preview-body">
  {#if renderLoading || !render}
    <div class="prev-loading"><LoaderCircle size={28} class="spin" /> {t('compose.rendering')}</div>
  {:else if render.page_count === 0}
    <p class="muted">{t('compose.need.pages')}</p>
  {:else}
    <PageViewer
      pages={render.page_count}
      pageUrl={(i) => render!.pages[i].preview_url}
      pageLabel={(i) => (render!.pages[i].kind === 'cover' ? t('compose.coverShort') : null)}
      initial={previewStart}
    />
  {/if}
  {#snippet footer()}
    {#if draft}
      <a class="btn" href={url(`/drafts/${draft.id}/pdf`)} data-native target="_blank" rel="noopener"><Download size={16} /> {t('compose.downloadPdf')}</a>
    {/if}
    <button class="btn primary" onclick={() => { previewOpen = false; }}>{t('common.close')}</button>
  {/snippet}
</Modal>

<!-- Write / edit text -->
<Modal bind:open={textOpen} size="lg" title={textEditing ? t('compose.text.editTitle') : t('compose.text.title')} description={t('compose.text.desc')} persistent={textSaving}>
  <label class="label" for="c-text">{t('compose.text.label')}</label>
  <!-- svelte-ignore a11y_autofocus -->
  <textarea
    id="c-text"
    class="textarea text-body"
    rows="18"
    autofocus
    spellcheck="true"
    bind:value={textBody}
    oninput={() => (textError = '')}
    onkeydown={(e) => {
      if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        void saveText();
      }
    }}
    placeholder={t('compose.text.ph')}
    aria-invalid={!!textError}
  ></textarea>
  <div class="text-meta">
    {#if textError}
      <span class="error-text">{textError}</span>
    {:else}
      <span class="muted small">{t('compose.text.chars', { n: textBody.length })}{textBody.trim() ? ` · ≈ ${t('common.pages', { n: textPages })}` : ''}</span>
    {/if}
    <span class="muted small hide-mobile">{t('compose.text.kbd')}</span>
  </div>
  {#snippet footer()}
    <button class="btn" onclick={() => (textOpen = false)} disabled={textSaving}>{t('common.cancel')}</button>
    <button class="btn primary" onclick={saveText} disabled={textSaving}>
      {#if textSaving}<LoaderCircle size={16} class="spin" />{:else}<Check size={16} />{/if}
      {textEditing ? t('compose.text.update') : t('compose.text.add')}
    </button>
  {/snippet}
</Modal>

<!-- Send confirmation -->
<Modal bind:open={sendOpen} title={scheduleOn ? t('compose.confirmScheduleTitle') : t('compose.confirmTitle')} size="md" persistent={sending}>
  <div class="confirm">
    <ul class="c-rcpts">
      {#each recipients as r (r.number)}
        <li>
          <span class="c-av">{(r.name || '#').slice(0, 1).toUpperCase()}</span>
          <span class="c-txt">
            <span class="c-name">{r.name || formatNumber(r.number)}</span>
            {#if r.name}<span class="muted small mono">{formatNumber(r.number)}</span>{/if}
          </span>
          <span class="muted small">{t('common.pages', { n: pageCount })}</span>
        </li>
      {/each}
    </ul>
    <dl class="sum">
      {#if subject}<dt>{t('compose.subject')}</dt><dd>{subject}</dd>{/if}
      <dt>{t('compose.pagesLabel')}</dt>
      <dd>{pageCount}{coverOn ? ` (${t('compose.inclCover')})` : ''}</dd>
      <dt>{t('compose.opt.resolution')}</dt>
      <dd>{t(`res.${options.resolution}`)}</dd>
      <dt>{t('compose.estTime')}</dt>
      <dd>≈ {fmtDuration(estSecs * recipients.length)}</dd>
      {#if senders.length > 1}
        <dt>{t('compose.sender')}</dt>
        <dd>{(senders.find((n) => n.id === fromNumber) ?? defaultSender)?.label ?? ''}</dd>
      {/if}
      <dt>{t('compose.when')}</dt>
      <dd>{scheduleOn && scheduleDate ? fmtDateTime(scheduleDate) : t('compose.immediately')}</dd>
    </dl>
    {#if scheduleOn}<p class="muted small"><Clock size={13} /> {t('compose.scheduleNote')}</p>{/if}
  </div>
  {#snippet footer()}
    <button class="btn" onclick={() => (sendOpen = false)} disabled={sending}>{t('common.cancel')}</button>
    <button class="btn primary" onclick={doSend} disabled={sending}>
      {#if sending}<LoaderCircle size={16} class="spin" />{:else if scheduleOn}<CalendarClock size={16} />{:else}<Send size={16} />{/if}
      {scheduleOn ? t('compose.schedule') : t('compose.sendN', { n: recipients.length })}
    </button>
  {/snippet}
</Modal>

<ContactDialog
  bind:open={contactOpen}
  contact={contactPrefill}
  onsaved={(c) => {
    recipients = recipients.map((r) =>
      c.fax_numbers.some((n) => formatNumber(n.number) === formatNumber(r.number)) ? { ...r, name: c.name, company: c.company, contact_id: c.id } : r,
    );
    changed();
  }}
/>

<style>
  .compose {
    position: relative;
    max-width: 1320px;
  }
  .save-state {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .save-state .err {
    color: var(--danger);
  }
  .linkish {
    background: none;
    border: 0;
    color: var(--accent);
    cursor: pointer;
    font: inherit;
    padding: 0;
  }
  :global(.spin) {
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .drafts {
    padding: var(--sp-3) var(--sp-4);
    margin-bottom: var(--sp-5);
    border-left: 4px solid var(--info);
  }
  .drafts-head {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin-bottom: var(--sp-2);
    color: var(--text-2);
  }
  .drafts ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .drafts li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 6px 0;
    border-top: 1px solid var(--border);
  }
  .d-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    color: var(--text);
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 360px;
    gap: var(--sp-5);
    align-items: start;
  }
  .main {
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
    min-width: 0;
  }
  .sec {
    padding: var(--sp-5);
  }
  .sec-title {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
    margin-bottom: var(--sp-4);
    min-height: 32px;
  }
  .sec-title h2 {
    font-size: var(--fs-lg);
  }
  .step {
    width: 26px;
    height: 26px;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    font-weight: 700;
    font-size: var(--fs-sm);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }
  .row-2 {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.4fr);
    gap: var(--sp-4);
    margin-top: var(--sp-4);
  }
  .row-2 .full {
    grid-column: 1 / -1;
  }
  .opt {
    font-weight: 400;
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .drop {
    width: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: var(--sp-10) var(--sp-6);
    border: 2px dashed var(--border-strong);
    border-radius: var(--r-xl);
    background: var(--surface-2);
    color: var(--text);
    font: inherit;
    cursor: pointer;
    transition:
      border-color var(--dur),
      background var(--dur);
  }
  .drop:hover,
  .drop.over {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 50%, var(--bg-elev));
  }
  .drop-ico {
    width: 56px;
    height: 56px;
    border-radius: 16px;
    background: var(--accent);
    color: #fff;
    display: grid;
    place-items: center;
    margin-bottom: var(--sp-2);
    box-shadow: 0 6px 18px color-mix(in srgb, var(--accent) 35%, transparent);
  }
  .drop-title {
    font-size: var(--fs-lg);
    font-weight: 650;
  }
  .drop-sub {
    color: var(--text-2);
    font-size: var(--fs-md);
  }
  .drop-types {
    color: var(--text-3);
    font-size: var(--fs-xs);
    margin-top: var(--sp-2);
    letter-spacing: 0.03em;
  }
  .paste-row {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    justify-content: center;
    margin-top: var(--sp-3);
    flex-wrap: wrap;
  }
  .text-body {
    font-family: var(--font-mono, ui-monospace, monospace);
    font-size: var(--fs-md);
    line-height: 1.45;
    resize: vertical;
    min-height: 240px;
  }
  .text-meta {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-3);
    margin-top: var(--sp-2);
  }
  .tasks {
    list-style: none;
    margin: 0 0 var(--sp-4);
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .tasks li {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--surface-2);
  }
  .tasks li:first-child {
    margin-top: var(--sp-4);
  }
  .tasks li.error {
    border-color: color-mix(in srgb, var(--danger) 40%, var(--border));
    background: var(--danger-soft);
  }
  .tasks :global(.ok) {
    color: var(--success);
  }
  .t-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .t-top {
    display: flex;
    gap: var(--sp-2);
    justify-content: space-between;
    font-weight: 550;
    font-size: var(--fs-md);
  }
  .t-err {
    color: var(--danger-soft-text);
    font-size: var(--fs-sm);
  }
  .cover {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 180px;
    gap: var(--sp-5);
    align-items: start;
  }
  .cover-prev {
    border: 0;
    padding: 0;
    background: none;
    cursor: zoom-in;
    border-radius: 2px;
  }
  .cover-ph {
    aspect-ratio: 1728/2339;
    display: grid;
    place-items: center;
    padding: var(--sp-3);
    text-align: center;
  }
  .side {
    min-width: 0;
  }
  .sticky {
    position: sticky;
    top: calc(var(--topbar-h) + var(--sp-5));
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    max-height: calc(100vh - var(--topbar-h) - 2 * var(--sp-5));
    overflow-y: auto;
  }
  .side-title {
    font-size: var(--fs-lg);
  }
  .sum {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px var(--sp-3);
    margin: 0;
    font-size: var(--fs-md);
  }
  .sum dt {
    color: var(--text-3);
  }
  .sum dd {
    margin: 0;
    text-align: right;
    font-weight: 560;
    font-variant-numeric: tabular-nums;
  }
  .prev-btns {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .divider {
    height: 1px;
    background: var(--border);
  }
  .sched {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .presets {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
  }
  .send {
    margin-top: var(--sp-1);
  }
  .blocker {
    font-size: var(--fs-sm);
    color: var(--text-3);
    text-align: center;
    margin-top: -6px;
  }
  .drop-overlay {
    position: fixed;
    inset: 0;
    z-index: 500;
    background: color-mix(in srgb, var(--accent) 12%, var(--overlay));
    display: grid;
    place-items: center;
    pointer-events: none;
    animation: fadein var(--dur) var(--ease);
  }
  .drop-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-8) var(--sp-10);
    background: var(--bg-elev);
    border: 2px dashed var(--accent);
    border-radius: var(--r-xl);
    color: var(--accent);
    font-weight: 650;
    font-size: var(--fs-lg);
    box-shadow: var(--shadow-lg);
  }
  @keyframes fadein {
    from {
      opacity: 0;
    }
  }
  :global(.preview-body) {
    padding: 0 !important;
    display: flex;
    flex-direction: column;
  }
  .prev-loading {
    display: flex;
    gap: var(--sp-3);
    align-items: center;
    justify-content: center;
    height: 100%;
    color: var(--text-2);
  }
  .confirm {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }
  .c-rcpts {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    max-height: 220px;
    overflow: auto;
  }
  .c-rcpts li {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-3);
  }
  .c-rcpts li + li {
    border-top: 1px solid var(--border);
  }
  .c-av {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    display: grid;
    place-items: center;
    font-weight: 700;
  }
  .c-txt {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .c-name {
    font-weight: 600;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .mobile-bar {
    display: none;
  }
  @media (max-width: 1100px) {
    .layout {
      grid-template-columns: minmax(0, 1fr) 320px;
    }
  }
  @media (max-width: 900px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
    }
    .sticky {
      position: static;
      max-height: none;
    }
  }
  @media (max-width: 640px) {
    .compose {
      padding-bottom: 96px;
    }
    .sec {
      padding: var(--sp-4);
    }
    .row-2 {
      grid-template-columns: minmax(0, 1fr);
    }
    .cover {
      grid-template-columns: minmax(0, 1fr);
    }
    .cover-prev {
      width: 160px;
    }
    .mobile-bar {
      display: flex;
      align-items: center;
      gap: var(--sp-2);
      position: fixed;
      left: 0;
      right: 0;
      bottom: 0;
      z-index: 70;
      padding: var(--sp-3) var(--sp-4) calc(var(--sp-3) + env(safe-area-inset-bottom));
      background: var(--bg-elev);
      border-top: 1px solid var(--border);
      box-shadow: 0 -4px 16px rgb(0 0 0 / 0.08);
    }
    .mb-info {
      flex: 1;
      display: flex;
      flex-direction: column;
      min-width: 0;
      font-size: var(--fs-md);
    }
    .drop {
      padding: var(--sp-8) var(--sp-4);
    }
  }
</style>
