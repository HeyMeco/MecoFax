<script lang="ts">
  import { untrack } from 'svelte';
  import { api, upload, url, download } from '../../lib/api/client';
  import type { Contact } from '../../lib/api/types';
  import { router, navigate, setQuery } from '../../lib/router.svelte';
  import { toast, withUndo } from '../../lib/stores/toast.svelte';
  import { t, fmtRelative, i18n } from '../../lib/i18n/index.svelte';
  import { errorText } from '../../lib/domain';
  import { formatNumber } from '../../lib/util/phone';
  import { debounce } from '../../lib/util/keys';
  import EmptyState from '../../lib/ui/EmptyState.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import Menu from '../../lib/ui/Menu.svelte';
  import Modal from '../../lib/ui/Modal.svelte';
  import ContactDialog from './ContactDialog.svelte';
  import { Search, UserPlus, Upload as UploadIcon, Download, Star, Send, EllipsisVertical, Pencil, Trash2, Mail, Phone, FileUp, CircleCheck, RefreshCw, CircleMinus, TriangleAlert } from '@lucide/svelte';

  let contacts = $state<Contact[]>([]);
  let total = $state(0);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let q = $state('');
  let filter = $state<'all' | 'fav'>('all');
  let hidden = $state<Set<string>>(new Set());
  let dialogOpen = $state(false);
  let dialogContact = $state<Partial<Contact> | null>(null);

  let importOpen = $state(false);
  let importFile = $state<File | null>(null);
  let importMode = $state<'merge' | 'replace'>('merge');
  let importing = $state(false);
  let importProgress = $state(0);
  let importResult = $state<{ imported: number; updated: number; skipped: number } | null>(null);
  let importError = $state<string | null>(null);
  let importDrag = $state(false);
  let fileEl: HTMLInputElement | undefined = $state();

  let seq = 0;
  async function load() {
    const my = ++seq;
    try {
      const r = await api.list<Contact>('/contacts', { q: q.trim() || undefined, favorite: filter === 'fav' || undefined, limit: 500 });
      if (my !== seq) return;
      contacts = r.items;
      total = r.total;
      error = null;
    } catch (e) {
      if (my === seq) error = errorText(e);
    } finally {
      if (my === seq) loading = false;
    }
  }
  const reload = debounce(load, 200);
  $effect(() => {
    void filter;
    untrack(() => void load());
  });

  // Deep links: ?contact=id  |  ?new=1&number=&name=
  $effect(() => {
    const cid = router.query.get('contact');
    const isNew = router.query.get('new');
    if (cid) {
      const c = contacts.find((x) => x.id === cid);
      if (c) {
        dialogContact = c;
        dialogOpen = true;
        setQuery({ contact: null });
      } else if (!loading) {
        api.get<Contact>(`/contacts/${cid}`).then((c2) => {
          dialogContact = c2;
          dialogOpen = true;
        }).catch(() => {});
        setQuery({ contact: null });
      }
    } else if (isNew) {
      dialogContact = { name: router.query.get('name') ?? '', fax_numbers: [{ label: '', number: router.query.get('number') ?? '' }] };
      dialogOpen = true;
      setQuery({ new: null, number: null, name: null });
    }
  });

  const visible = $derived(contacts.filter((c) => !hidden.has(c.id)));
  const groups = $derived.by(() => {
    if (q.trim() || filter === 'fav') return [{ key: '', items: visible }];
    const favs = visible.filter((c) => c.favorite);
    const rest = visible.filter((c) => !c.favorite);
    const out: { key: string; items: Contact[] }[] = [];
    if (favs.length) out.push({ key: '★', items: favs });
    const map = new Map<string, Contact[]>();
    for (const c of [...rest].sort((a, b) => a.name.localeCompare(b.name, i18n.locale))) {
      let k = (c.name || c.company || '#').slice(0, 1).toLocaleUpperCase(i18n.locale);
      k = k.normalize('NFD').replace(/[\u0300-\u036f]/g, '');
      if (!/[A-Z]/.test(k)) k = '#';
      if (!map.has(k)) map.set(k, []);
      map.get(k)!.push(c);
    }
    for (const [key, items] of map) out.push({ key, items });
    return out;
  });

  function hue(s: string) {
    let h = 0;
    for (const ch of s) h = (h * 31 + ch.charCodeAt(0)) % 360;
    return h;
  }
  function initials(c: Contact) {
    const n = (c.name || c.company || '?').replace(/^(Dr\.|Prof\.)\s+/i, '');
    return n
      .split(/[\s&-]+/)
      .filter(Boolean)
      .slice(0, 2)
      .map((p) => p[0])
      .join('')
      .toUpperCase();
  }

  async function toggleFav(c: Contact) {
    const prev = c.favorite;
    contacts = contacts.map((x) => (x.id === c.id ? { ...x, favorite: !prev } : x));
    try {
      await api.put<Contact>(`/contacts/${c.id}`, { ...c, favorite: !prev });
    } catch (e) {
      contacts = contacts.map((x) => (x.id === c.id ? { ...x, favorite: prev } : x));
      toast({ kind: 'error', title: errorText(e) });
    }
  }

  function remove(c: Contact) {
    hidden = new Set([...hidden, c.id]);
    withUndo({
      title: t('pb.deletedName', { name: c.name }),
      undoLabel: t('common.undo'),
      onUndo: () => (hidden = new Set([...hidden].filter((x) => x !== c.id))),
      commit: async () => {
        try {
          await api.del(`/contacts/${c.id}`);
          contacts = contacts.filter((x) => x.id !== c.id);
          total--;
        } catch (e) {
          hidden = new Set([...hidden].filter((x) => x !== c.id));
          toast({ kind: 'error', title: errorText(e) });
        }
      },
    });
  }

  function sendTo(c: Contact, number: string) {
    navigate(`/send?to=${encodeURIComponent(number)}&name=${encodeURIComponent(c.name)}&contact=${c.id}`);
  }

  function edit(c: Contact | null) {
    dialogContact = c;
    dialogOpen = true;
  }

  function onSaved(c: Contact) {
    const i = contacts.findIndex((x) => x.id === c.id);
    if (i >= 0) contacts[i] = c;
    else {
      contacts = [...contacts, c];
      total++;
    }
  }

  // ---------- import ----------
  function openImport() {
    importFile = null;
    importResult = null;
    importError = null;
    importProgress = 0;
    importMode = 'merge';
    importOpen = true;
  }
  function pickFile(f: File | undefined | null) {
    if (!f) return;
    importFile = f;
    importError = null;
    importResult = null;
  }
  async function doImport() {
    if (!importFile) return;
    importing = true;
    importError = null;
    try {
      const h = upload<{ imported: number; updated: number; skipped: number }>('/contacts/import', [importFile], (p) => (importProgress = p), { mode: importMode });
      importResult = await h.promise;
      void load();
    } catch (e) {
      importError = errorText(e);
    } finally {
      importing = false;
    }
  }
</script>

<div class="page">
  <div class="page-head">
    <div>
      <h1>{t('pb.title')}</h1>
      <div class="sub">{loading ? '…' : t('pb.count', { n: total })}</div>
    </div>
    <div class="spacer"></div>
    <button class="btn" onclick={openImport}><UploadIcon size={16} /> <span class="hide-sm">{t('common.import')}</span></button>
    <Menu label={t('common.export')} buttonClass="btn">
      {#snippet trigger()}<Download size={16} /> <span class="hide-sm">{t('common.export')}</span>{/snippet}
      {#snippet children(close)}
        <button class="menu-item" role="menuitem" onclick={() => { close(); download(url('/contacts/export', { format: 'vcf' })); }}>vCard (.vcf)</button>
        <button class="menu-item" role="menuitem" onclick={() => { close(); download(url('/contacts/export', { format: 'csv' })); }}>CSV (Excel)</button>
      {/snippet}
    </Menu>
    <button class="btn primary" onclick={() => edit(null)}><UserPlus size={16} /> {t('pb.new')}</button>
  </div>

  <div class="bar">
    <div class="search">
      <Search size={15} class="s-ico" />
      <input class="input" type="search" placeholder={t('pb.searchPh')} aria-label={t('pb.searchPh')} bind:value={q} oninput={reload} />
    </div>
    <Segmented
      value={filter}
      label={t('common.filter')}
      options={[
        { value: 'all', label: t('common.all') },
        { value: 'fav', label: t('pb.favorites') },
      ]}
      onchange={(v) => (filter = v)}
    />
  </div>

  {#if loading}
    <div class="card">
      {#each Array(6) as _, i (i)}
        <div class="c-row"><span class="skeleton" style="width:40px;height:40px;border-radius:50%"></span><span class="skeleton" style="width:40%;height:14px"></span></div>
      {/each}
    </div>
  {:else if error}
    <EmptyState title={t('common.error')} text={error}><button class="btn" onclick={load}>{t('common.retry')}</button></EmptyState>
  {:else if visible.length === 0}
    <div class="card">
      {#if q.trim() || filter === 'fav'}
        <EmptyState illustration="search" title={t('pb.noMatch')} text={filter === 'fav' && !q.trim() ? t('pb.noFavs') : t('inbox.noMatchText')} />
      {:else}
        <EmptyState illustration="phonebook" title={t('pb.empty')} text={t('pb.emptyText')}>
          <button class="btn primary" onclick={() => edit(null)}><UserPlus size={16} /> {t('pb.new')}</button>
          <button class="btn" onclick={openImport}><UploadIcon size={16} /> {t('pb.importFritz')}</button>
        </EmptyState>
      {/if}
    </div>
  {:else}
    <div class="card list">
      {#each groups as g (g.key)}
        {#if g.key}<div class="letter" class:fav={g.key === '★'}>{g.key === '★' ? t('pb.favorites') : g.key}</div>{/if}
        {#each g.items as c (c.id)}
          <div class="c-row">
            <button class="av" style:--h={hue(c.name)} onclick={() => edit(c)} aria-label={t('common.edit')}>{initials(c)}</button>
            <div class="c-main">
              <button class="c-name linkish" onclick={() => edit(c)}>{c.name}</button>
              {#if c.company && c.company !== c.name}<span class="muted small truncate">{c.company}</span>{/if}
              <span class="c-extra muted small">
                {#if c.email}<span><Mail size={12} /> {c.email}</span>{/if}
                {#if c.phone}<span><Phone size={12} /> {c.phone}</span>{/if}
                {#if c.last_used_at}<span>{t('pb.lastUsed', { when: fmtRelative(c.last_used_at) })}</span>{/if}
              </span>
            </div>
            <div class="nums">
              {#each c.fax_numbers as n (n.number)}
                <div class="num">
                  <span class="num-txt">
                    <span class="tabular pnum">{formatNumber(n.number)}</span>
                    {#if n.label}<span class="muted small">{n.label}</span>{/if}
                  </span>
                  <button class="btn sm send" onclick={() => sendTo(c, n.number)} title={t('pb.sendFax')} aria-label={t('pb.sendFaxTo', { n: formatNumber(n.number) })}><Send size={14} /><span class="hide-md">{t('pb.fax')}</span></button>
                </div>
              {/each}
            </div>
            <button class="btn ghost icon sm star" class:on={c.favorite} aria-pressed={c.favorite} onclick={() => toggleFav(c)} aria-label={t('pb.favorite')} title={t('pb.favorite')}><Star size={17} /></button>
            <Menu label={t('common.more')} buttonClass="btn ghost icon sm">
              {#snippet trigger()}<EllipsisVertical size={17} />{/snippet}
              {#snippet children(close)}
                <button class="menu-item" role="menuitem" onclick={() => { close(); edit(c); }}><Pencil size={16} /> {t('common.edit')}</button>
                {#if c.fax_numbers[0]}<button class="menu-item" role="menuitem" onclick={() => { close(); sendTo(c, c.fax_numbers[0].number); }}><Send size={16} /> {t('pb.sendFax')}</button>{/if}
                <div class="menu-sep"></div>
                <button class="menu-item danger" role="menuitem" onclick={() => { close(); remove(c); }}><Trash2 size={16} /> {t('common.delete')}</button>
              {/snippet}
            </Menu>
          </div>
        {/each}
      {/each}
    </div>
  {/if}
</div>

<ContactDialog bind:open={dialogOpen} contact={dialogContact} onsaved={onSaved} ondeleted={(id) => { contacts = contacts.filter((c) => c.id !== id); total--; }} />

<Modal bind:open={importOpen} title={t('pb.importTitle')} description={t('pb.importDesc')} size="lg" persistent={importing}>
  {#if importResult}
    <div class="result">
      <CircleCheck size={40} class="ok-big" />
      <h3>{t('pb.importDone')}</h3>
      <div class="res-grid">
        <div><strong>{importResult.imported}</strong><span><UserPlus size={14} /> {t('pb.imported')}</span></div>
        <div><strong>{importResult.updated}</strong><span><RefreshCw size={14} /> {t('pb.updated')}</span></div>
        <div><strong>{importResult.skipped}</strong><span><CircleMinus size={14} /> {t('pb.skipped')}</span></div>
      </div>
      {#if importResult.skipped > 0}<p class="muted small">{t('pb.skippedHint')}</p>{/if}
    </div>
  {:else}
    <div class="formats">
      <div class="fmt"><strong>FRITZ!Box (XML)</strong><span class="muted small">{t('pb.fmtFritz')}</span></div>
      <div class="fmt"><strong>vCard (.vcf)</strong><span class="muted small">{t('pb.fmtVcard')}</span></div>
      <div class="fmt"><strong>CSV</strong><span class="muted small">{t('pb.fmtCsv')}</span></div>
    </div>
    <input bind:this={fileEl} type="file" accept=".vcf,.csv,.xml,text/vcard,text/csv,text/xml" hidden onchange={(e) => pickFile(e.currentTarget.files?.[0])} />
    <button
      class="dz"
      class:over={importDrag}
      class:has={!!importFile}
      onclick={() => fileEl?.click()}
      ondragover={(e) => { e.preventDefault(); importDrag = true; }}
      ondragleave={() => (importDrag = false)}
      ondrop={(e) => { e.preventDefault(); importDrag = false; pickFile(e.dataTransfer?.files[0]); }}
    >
      <FileUp size={26} />
      {#if importFile}
        <strong>{importFile.name}</strong>
        <span class="muted small">{t('pb.otherFile')}</span>
      {:else}
        <strong>{t('pb.dropFile')}</strong>
        <span class="muted small">{t('pb.orPick')}</span>
      {/if}
    </button>
    <div class="modes" role="radiogroup" aria-label={t('pb.importMode')}>
      <label class="mode" class:sel={importMode === 'merge'}>
        <input type="radio" name="imode" value="merge" bind:group={importMode} />
        <span><strong>{t('pb.merge')}</strong><span class="muted small">{t('pb.mergeHint')}</span></span>
      </label>
      <label class="mode" class:sel={importMode === 'replace'}>
        <input type="radio" name="imode" value="replace" bind:group={importMode} />
        <span><strong>{t('pb.replace')}</strong><span class="muted small">{t('pb.replaceHint')}</span></span>
      </label>
    </div>
    {#if importMode === 'replace'}
      <div class="warn"><TriangleAlert size={16} /> {t('pb.replaceWarn', { n: total })}</div>
    {/if}
    {#if importing}<div class="progress"><span style:width="{Math.round(importProgress * 100)}%"></span></div>{/if}
    {#if importError}<div class="error-text">{importError}</div>{/if}
  {/if}
  {#snippet footer()}
    {#if importResult}
      <button class="btn primary" onclick={() => (importOpen = false)}>{t('common.done')}</button>
    {:else}
      <button class="btn" onclick={() => (importOpen = false)} disabled={importing}>{t('common.cancel')}</button>
      <button class="btn {importMode === 'replace' ? 'danger' : 'primary'}" disabled={!importFile || importing} onclick={doImport}>
        <UploadIcon size={16} /> {importing ? t('pb.importing') : t('common.import')}
      </button>
    {/if}
  {/snippet}
</Modal>

<style>
  .bar {
    display: flex;
    gap: var(--sp-3);
    align-items: center;
    margin-bottom: var(--sp-4);
    flex-wrap: wrap;
  }
  .search {
    position: relative;
    flex: 1;
    min-width: 220px;
    max-width: 440px;
  }
  .search :global(.s-ico) {
    position: absolute;
    left: 12px;
    top: 50%;
    transform: translateY(-50%);
    color: var(--text-3);
  }
  .search .input {
    padding-left: 36px;
  }
  .list {
    overflow: clip;
  }
  .pnum {
    font-weight: 560;
  }
  .letter {
    position: sticky;
    top: var(--topbar-h);
    z-index: 2;
    padding: 6px var(--sp-5);
    font-size: var(--fs-xs);
    font-weight: 700;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-3);
    background: var(--surface-2);
    border-bottom: 1px solid var(--border);
  }
  .letter.fav {
    color: var(--warning-soft-text);
  }
  .c-row {
    display: flex;
    align-items: center;
    gap: var(--sp-4);
    padding: var(--sp-3) var(--sp-5);
    border-bottom: 1px solid var(--border);
  }
  .c-row:last-child {
    border-bottom: 0;
  }
  .c-row:hover {
    background: var(--bg-hover);
  }
  .av {
    width: 40px;
    height: 40px;
    border-radius: 50%;
    border: 0;
    flex-shrink: 0;
    display: grid;
    place-items: center;
    font-weight: 700;
    font-size: var(--fs-sm);
    background: hsl(var(--h) 70% 92%);
    color: hsl(var(--h) 55% 30%);
    cursor: pointer;
  }
  :global([data-theme='dark']) .av {
    background: hsl(var(--h) 35% 22%);
    color: hsl(var(--h) 70% 82%);
  }
  @media (prefers-color-scheme: dark) {
    :global(:root:not([data-theme='light'])) .av {
      background: hsl(var(--h) 35% 22%);
      color: hsl(var(--h) 70% 82%);
    }
  }
  .c-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .linkish {
    background: none;
    border: 0;
    padding: 0;
    font: inherit;
    color: var(--text);
    cursor: pointer;
    text-align: left;
  }
  .c-name {
    font-weight: 600;
  }
  .c-name:hover {
    text-decoration: underline;
  }
  .c-extra {
    display: flex;
    gap: var(--sp-3);
    flex-wrap: wrap;
  }
  .c-extra span {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .nums {
    display: flex;
    flex-direction: column;
    gap: 4px;
    align-items: flex-end;
  }
  .num {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
  }
  .num-txt {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    line-height: 1.25;
  }
  .send {
    color: var(--accent);
  }
  .star {
    color: var(--border-strong);
  }
  .star.on {
    color: var(--star);
  }
  .star.on :global(svg) {
    fill: var(--star);
  }
  .formats {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--sp-2);
    margin-bottom: var(--sp-4);
  }
  .fmt {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-3);
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
  }
  .dz {
    width: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: var(--sp-6);
    border: 2px dashed var(--border-strong);
    border-radius: var(--r-lg);
    background: none;
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }
  .dz:hover,
  .dz.over {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .dz.has {
    border-style: solid;
    border-color: var(--accent);
  }
  .dz :global(svg) {
    color: var(--accent);
  }
  .modes {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-2);
    margin: var(--sp-4) 0 var(--sp-3);
  }
  .mode {
    display: flex;
    gap: var(--sp-3);
    align-items: flex-start;
    padding: var(--sp-3);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    cursor: pointer;
  }
  .mode.sel {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .mode input {
    margin-top: 3px;
  }
  .mode > span {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .warn {
    display: flex;
    gap: var(--sp-2);
    align-items: center;
    padding: var(--sp-2) var(--sp-3);
    background: var(--danger-soft);
    color: var(--danger-soft-text);
    border-radius: var(--r-md);
    font-size: var(--fs-md);
    margin-bottom: var(--sp-3);
  }
  .result {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: var(--sp-3);
    padding: var(--sp-4) 0;
  }
  .result :global(.ok-big) {
    color: var(--success);
  }
  .res-grid {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--sp-3);
    width: 100%;
    max-width: 420px;
  }
  .res-grid div {
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: var(--sp-3);
    background: var(--surface-2);
    border-radius: var(--r-md);
    border: 1px solid var(--border);
  }
  .res-grid strong {
    font-size: var(--fs-2xl);
  }
  .res-grid span {
    display: inline-flex;
    gap: 4px;
    align-items: center;
    font-size: var(--fs-sm);
    color: var(--text-2);
  }
  @media (max-width: 1100px) {
    .hide-md {
      display: none;
    }
  }
  @media (max-width: 700px) {
    .c-row {
      flex-wrap: wrap;
      padding: var(--sp-3) var(--sp-4);
      gap: var(--sp-3);
    }
    .c-main {
      flex-basis: calc(100% - 140px);
    }
    .nums {
      order: 5;
      width: 100%;
      align-items: stretch;
      padding-left: 52px;
    }
    .num {
      justify-content: space-between;
    }
    .num-txt {
      align-items: flex-start;
    }
    .hide-sm {
      display: none;
    }
    .formats,
    .modes {
      grid-template-columns: 1fr;
    }
  }
</style>
