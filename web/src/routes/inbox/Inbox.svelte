<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { api, url } from '../../lib/api/client';
  import type { Fax, FaxList } from '../../lib/api/types';
  import { router, navigate, setQuery } from '../../lib/router.svelte';
  import { app } from '../../lib/stores/app.svelte';
  import { live, onLive } from '../../lib/stores/live.svelte';
  import { prefs } from '../../lib/stores/prefs.svelte';
  import { toast, withUndo } from '../../lib/stores/toast.svelte';
  import { t, fmtSmart, fmtDateTime } from '../../lib/i18n/index.svelte';
  import { callerDisplay, errorText } from '../../lib/domain';
  import { formatNumber, sameNumber } from '../../lib/util/phone';
  import { debounce, isTypingTarget } from '../../lib/util/keys';
  import EmptyState from '../../lib/ui/EmptyState.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import Popover from '../../lib/ui/Popover.svelte';
  import StatusBadge from '../../lib/ui/StatusBadge.svelte';
  import FaxViewer from './FaxViewer.svelte';
  import { Search, Star, Archive, ArchiveRestore, Trash2, MailOpen, Mail, ListFilter, X, Columns2, RefreshCw, Paperclip } from '@lucide/svelte';

  let { id }: { id?: string } = $props();

  type Folder = 'inbox' | 'archive' | 'all';
  const PAGE = 50;

  let items = $state<Fax[]>([]);
  let total = $state(0);
  let loading = $state(true);
  let loadingMore = $state(false);
  let error = $state<string | null>(null);
  let selected = $state<Set<string>>(new Set());
  let cursor = $state(0);
  let kbd = $state(false);
  let hidden = $state<Set<string>>(new Set()); // pending deletes (undo)
  let listEl: HTMLDivElement | undefined = $state();
  let viewer: FaxViewer | undefined = $state();

  // Filters are kept in the URL.
  const folder = $derived((router.query.get('folder') as Folder) || 'inbox');
  const unread = $derived(router.query.get('unread') === '1');
  const starred = $derived(router.query.get('starred') === '1');
  const numberId = $derived(router.query.get('number') ?? '');
  const from = $derived(router.query.get('from') ?? '');
  const to = $derived(router.query.get('to') ?? '');
  let q = $state(router.query.get('q') ?? '');
  const qParam = $derived(router.query.get('q') ?? '');
  const filterCount = $derived([unread, starred, !!numberId, !!from, !!to].filter(Boolean).length);

  const visible = $derived(items.filter((f) => !hidden.has(f.id)));
  const split = $derived(prefs.inboxSplit);
  const receiveNumbers = $derived(app.numbers.filter((n) => n.receive));

  function dayStart(d: string) {
    return d ? new Date(`${d}T00:00:00`).toISOString() : undefined;
  }
  function dayEnd(d: string) {
    return d ? new Date(`${d}T23:59:59.999`).toISOString() : undefined;
  }

  let seq = 0;
  async function load(append = false) {
    const my = ++seq;
    if (append) loadingMore = true;
    else loading = true;
    try {
      const r = (await api.list<Fax>('/faxes', {
        folder,
        unread: unread || undefined,
        starred: starred || undefined,
        number_id: numberId || undefined,
        q: qParam || undefined,
        from: dayStart(from),
        to: dayEnd(to),
        limit: PAGE,
        offset: append ? items.length : 0,
      })) as unknown as FaxList;
      if (my !== seq) return;
      items = append ? [...items, ...r.items] : r.items;
      total = r.total;
      if (typeof r.unread_count === 'number') live.counts = { ...live.counts, unread: r.unread_count };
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
    // re-run when filters change
    void [folder, unread, starred, numberId, from, to, qParam];
    untrack(() => {
      selected = new Set();
      void load();
    });
  });

  const pushQ = debounce((v: string) => setQuery({ q: v || null }), 300);

  onMount(() =>
    onLive((e) => {
      if (e.type === 'fax_received') {
        if (folder !== 'archive' && !qParam && !numberId && !from && !to && !starred) {
          if (!items.some((f) => f.id === e.data.id)) {
            items = [e.data, ...items];
            total += 1;
          }
        }
      } else if (e.type === 'fax_deleted') {
        if (items.some((f) => f.id === e.data.id)) {
          items = items.filter((f) => f.id !== e.data.id);
          total = Math.max(0, total - 1);
          if (id === e.data.id) closeViewer();
        }
      } else if (e.type === 'fax_updated') {
        items = items.map((f) => (f.id === e.data.id ? { ...f, ...e.data } : f));
        viewer?.update(e.data);
      }
    }),
  );

  function open(f: Fax) {
    navigate(`/inbox/${f.id}${router.search}`);
  }
  function closeViewer() {
    navigate(`/inbox${router.search}`);
  }

  function onViewerChange(f: Fax) {
    const before = items.find((x) => x.id === f.id);
    if (before && before.read !== f.read) {
      live.counts = { ...live.counts, unread: Math.max(0, live.counts.unread + (f.read ? -1 : 1)) };
    }
    items = items.map((x) => (x.id === f.id ? f : x));
    // archived in inbox view → disappears
    if ((folder === 'inbox' && f.archived) || (folder === 'archive' && !f.archived)) {
      items = items.filter((x) => x.id !== f.id);
      if (id === f.id) closeViewer();
    }
  }

  async function patchOne(f: Fax, p: Partial<Fax>) {
    const prev = f;
    onViewerChange({ ...f, ...p });
    try {
      const r = await api.patch<Fax>(`/faxes/${f.id}`, p);
      items = items.map((x) => (x.id === r.id ? r : x));
    } catch (e) {
      items = items.map((x) => (x.id === prev.id ? prev : x));
      toast({ kind: 'error', title: errorText(e) });
    }
  }

  function deleteFaxes(ids: string[]) {
    if (!ids.length) return;
    hidden = new Set([...hidden, ...ids]);
    if (id && ids.includes(id)) closeViewer();
    selected = new Set();
    withUndo({
      title: ids.length === 1 ? t('inbox.deletedOne') : t('inbox.deletedMany', { n: ids.length }),
      undoLabel: t('common.undo'),
      onUndo: () => {
        hidden = new Set([...hidden].filter((x) => !ids.includes(x)));
      },
      commit: async () => {
        try {
          if (ids.length === 1) await api.del(`/faxes/${ids[0]}`);
          else await api.post('/faxes/bulk', { ids, action: 'delete' });
          items = items.filter((f) => !ids.includes(f.id));
          total = Math.max(0, total - ids.length);
        } catch (e) {
          hidden = new Set([...hidden].filter((x) => !ids.includes(x)));
          toast({ kind: 'error', title: errorText(e) });
        }
      },
    });
  }

  async function bulk(action: 'read' | 'unread' | 'archive' | 'unarchive' | 'star') {
    const ids = [...selected];
    if (!ids.length) return;
    const prev = items;
    items = items.map((f) =>
      ids.includes(f.id)
        ? {
            ...f,
            read: action === 'read' ? true : action === 'unread' ? false : f.read,
            archived: action === 'archive' ? true : action === 'unarchive' ? false : f.archived,
            starred: action === 'star' ? true : f.starred,
          }
        : f,
    );
    if (action === 'archive' && folder === 'inbox') items = items.filter((f) => !ids.includes(f.id));
    if (action === 'unarchive' && folder === 'archive') items = items.filter((f) => !ids.includes(f.id));
    selected = new Set();
    try {
      await api.post('/faxes/bulk', { ids, action });
      if (action === 'archive' || action === 'unarchive') {
        toast({
          kind: 'success',
          title: action === 'archive' ? t('inbox.archivedN', { n: ids.length }) : t('inbox.unarchivedN', { n: ids.length }),
          action: {
            label: t('common.undo'),
            run: async () => {
              await api.post('/faxes/bulk', { ids, action: action === 'archive' ? 'unarchive' : 'archive' });
              void load();
            },
          },
        });
      }
    } catch (e) {
      items = prev;
      toast({ kind: 'error', title: errorText(e) });
    }
  }

  function toggleSel(fid: string) {
    const s = new Set(selected);
    if (s.has(fid)) s.delete(fid);
    else s.add(fid);
    selected = s;
  }
  const allSelected = $derived(visible.length > 0 && visible.every((f) => selected.has(f.id)));
  function toggleAll() {
    selected = allSelected ? new Set() : new Set(visible.map((f) => f.id));
  }

  // keyboard
  $effect(() => {
    if (id) {
      const i = visible.findIndex((f) => f.id === id);
      if (i >= 0) cursor = i;
    }
  });

  async function focusRow(i: number) {
    cursor = Math.max(0, Math.min(visible.length - 1, i));
    await tick();
    listEl?.querySelector<HTMLElement>(`[data-row="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  function onKey(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey || isTypingTarget(e.target)) return;
    if (document.querySelector('dialog[open]')) return;
    const f = visible[cursor];
    if (['j', 'k'].includes(e.key)) kbd = true;
    switch (e.key) {
      case 'j':
        e.preventDefault();
        void focusRow(cursor + 1).then(() => id && visible[cursor] && open(visible[cursor]));
        break;
      case 'k':
        e.preventDefault();
        void focusRow(cursor - 1).then(() => id && visible[cursor] && open(visible[cursor]));
        break;
      case 'Enter':
        if (f && !id) {
          e.preventDefault();
          open(f);
        }
        break;
      case 'Escape':
        if (id) {
          e.preventDefault();
          closeViewer();
        } else if (selected.size) selected = new Set();
        break;
      case 'x':
        if (f) toggleSel(f.id);
        break;
      case 'e':
        if (f) void patchOne(f, { archived: !f.archived });
        break;
      case 's':
        if (f) void patchOne(f, { starred: !f.starred });
        break;
      case 'u':
        if (f) {
          void patchOne(f, { read: !f.read });
          if (id === f.id) closeViewer();
        }
        break;
      case '#':
      case 'Delete':
        if (selected.size) deleteFaxes([...selected]);
        else if (f) deleteFaxes([f.id]);
        break;
    }
  }

  function setFilter(k: string, v: string | null) {
    setQuery({ [k]: v });
  }
  function clearFilters() {
    setQuery({ unread: null, starred: null, number: null, from: null, to: null });
  }

  const numberLabel = (nid: string | null) => app.numbers.find((n) => n.id === nid)?.label;
  function subLine(f: Fax): string {
    const parts: string[] = [];
    const named = !!(f.contact || f.caller_name);
    if (named && f.caller_number) parts.push(formatNumber(f.caller_number));
    if (f.remote_id && !sameNumber(f.remote_id, f.caller_number) && f.remote_id !== callerDisplay(f)) parts.push(f.remote_id.trim().replace(/\s+/g, ' '));
    if (!parts.length) parts.push(numberLabel(f.number_id) ?? formatNumber(f.called_number));
    return parts.join(' · ');
  }
  const showList = $derived(!id || split);
</script>

<svelte:window onkeydown={onKey} />

<div class="inbox" class:split={split && !!id} class:has-viewer={!!id}>
  {#if showList}
    <section class="list-col" aria-label={t('nav.inbox')}>
      <div class="list-head">
        <div class="row head-row">
          <h1>{t('nav.inbox')}</h1>
          <div class="spacer"></div>
          <button class="btn ghost icon sm" onclick={() => load()} aria-label={t('common.refresh')} title={t('common.refresh')}><RefreshCw size={16} /></button>
          <button
            class="btn ghost icon sm split-toggle"
            class:on={split}
            aria-pressed={split}
            onclick={() => (prefs.inboxSplit = !prefs.inboxSplit)}
            aria-label={t('inbox.splitView')}
            title={t('inbox.splitView')}><Columns2 size={16} /></button
          >
        </div>
        <div class="row tools">
          <Segmented
            size="sm"
            value={folder}
            label={t('inbox.folder')}
            options={[
              { value: 'inbox', label: t('inbox.folder.inbox') },
              { value: 'archive', label: t('inbox.folder.archive') },
              { value: 'all', label: t('inbox.folder.all') },
            ]}
            onchange={(v) => setFilter('folder', v === 'inbox' ? null : v)}
          />
          <div class="spacer"></div>
          <Popover label={t('common.filter')} width="300px" buttonClass="btn sm {filterCount ? 'active-filter' : ''}">
            {#snippet trigger()}
              <ListFilter size={15} />
              <span>{t('common.filter')}</span>
              {#if filterCount}<span class="fcount">{filterCount}</span>{/if}
            {/snippet}
            {#snippet children()}
              <div class="filters">
                <label class="chk"><input type="checkbox" checked={unread} onchange={(e) => setFilter('unread', e.currentTarget.checked ? '1' : null)} /> {t('inbox.onlyUnread')}</label>
                <label class="chk"><input type="checkbox" checked={starred} onchange={(e) => setFilter('starred', e.currentTarget.checked ? '1' : null)} /> {t('inbox.onlyStarred')}</label>
                {#if receiveNumbers.length > 1}
                  <label class="label" for="f-num">{t('inbox.receivedOn')}</label>
                  <select id="f-num" class="select sm" value={numberId} onchange={(e) => setFilter('number', e.currentTarget.value || null)}>
                    <option value="">{t('inbox.anyNumber')}</option>
                    {#each receiveNumbers as n (n.id)}
                      <option value={n.id}>{n.label ? `${n.label} · ` : ''}{formatNumber(n.number)}</option>
                    {/each}
                  </select>
                {/if}
                <div class="dates">
                  <div>
                    <label class="label" for="f-from">{t('common.from')}</label>
                    <input id="f-from" class="input sm" type="date" value={from} onchange={(e) => setFilter('from', e.currentTarget.value || null)} />
                  </div>
                  <div>
                    <label class="label" for="f-to">{t('common.to')}</label>
                    <input id="f-to" class="input sm" type="date" value={to} onchange={(e) => setFilter('to', e.currentTarget.value || null)} />
                  </div>
                </div>
                {#if filterCount}
                  <button class="btn ghost sm" onclick={clearFilters}><X size={14} /> {t('common.clearFilters')}</button>
                {/if}
              </div>
            {/snippet}
          </Popover>
        </div>
        <div class="search">
          <Search size={15} class="s-ico" />
          <input
            class="input sm"
            type="search"
            placeholder={t('inbox.searchPh')}
            aria-label={t('inbox.searchPh')}
            bind:value={q}
            oninput={() => pushQ(q)}
            onkeydown={(e) => e.key === 'Escape' && ((q = ''), pushQ(''))}
          />
        </div>
        {#if selected.size > 0}
          <div class="bulk" role="toolbar" aria-label={t('common.actions')}>
            <input type="checkbox" checked={allSelected} onchange={toggleAll} aria-label={t('common.selectAll')} />
            <span class="bulk-n">{t('common.selected', { n: selected.size })}</span>
            <div class="spacer"></div>
            <button class="btn ghost icon sm" onclick={() => bulk('read')} title={t('inbox.markRead')} aria-label={t('inbox.markRead')}><MailOpen size={16} /></button>
            <button class="btn ghost icon sm" onclick={() => bulk('unread')} title={t('inbox.markUnread')} aria-label={t('inbox.markUnread')}><Mail size={16} /></button>
            <button class="btn ghost icon sm" onclick={() => bulk('star')} title={t('inbox.star')} aria-label={t('inbox.star')}><Star size={16} /></button>
            {#if folder === 'archive'}
              <button class="btn ghost icon sm" onclick={() => bulk('unarchive')} title={t('inbox.unarchive')} aria-label={t('inbox.unarchive')}><ArchiveRestore size={16} /></button>
            {:else}
              <button class="btn ghost icon sm" onclick={() => bulk('archive')} title={t('inbox.archive')} aria-label={t('inbox.archive')}><Archive size={16} /></button>
            {/if}
            <button class="btn ghost icon sm danger-text" onclick={() => deleteFaxes([...selected])} title={t('common.delete')} aria-label={t('common.delete')}><Trash2 size={16} /></button>
          </div>
        {/if}
      </div>

      <div class="list" bind:this={listEl} role="list">
        {#if loading && !items.length}
          {#each Array(8) as _, i (i)}
            <div class="row-skel"><span class="skeleton" style="width:32px;height:42px"></span><span class="grow"><span class="skeleton" style="width:60%;height:14px"></span><span class="skeleton" style="width:40%;height:12px;margin-top:8px"></span></span></div>
          {/each}
        {:else if error}
          <EmptyState compact title={t('common.error')} text={error}>
            <button class="btn" onclick={() => load()}>{t('common.retry')}</button>
          </EmptyState>
        {:else if visible.length === 0}
          {#if qParam || filterCount}
            <EmptyState compact illustration="search" title={t('inbox.noMatch')} text={t('inbox.noMatchText')}>
              <button class="btn" onclick={() => { q = ''; setQuery({ q: null, unread: null, starred: null, number: null, from: null, to: null }); }}>{t('common.clearFilters')}</button>
            </EmptyState>
          {:else if folder === 'archive'}
            <EmptyState compact illustration="inbox" title={t('inbox.emptyArchive')} text={t('inbox.emptyArchiveText')} />
          {:else}
            <EmptyState illustration="inbox" title={t('inbox.empty.title')} text={t('inbox.empty.text')}>
              {#if live.regSummary !== 'ok' && app.isAdmin}
                <a class="btn" href="/settings/lines">{t('reg.setup')}</a>
              {/if}
            </EmptyState>
          {/if}
        {:else}
          {#each visible as f, i (f.id)}
            <div
              class="item"
              class:unread={!f.read}
              class:active={f.id === id}
              class:cursor={kbd && i === cursor && !id}
              class:checked={selected.has(f.id)}
              data-row={i}
              role="listitem"
            >
              <input type="checkbox" class="sel" checked={selected.has(f.id)} onchange={() => toggleSel(f.id)} aria-label={t('inbox.selectFax', { who: callerDisplay(f) })} />
              <button class="star" class:on={f.starred} onclick={() => patchOne(f, { starred: !f.starred })} aria-label={f.starred ? t('inbox.unstar') : t('inbox.star')} aria-pressed={f.starred}>
                <Star size={16} />
              </button>
              <a class="main" href="/inbox/{f.id}{router.search}" onclick={() => (cursor = i)}>
                <span class="thumb" aria-hidden="true"><img src={url(`/faxes/${f.id}/pages/0/preview.png`, { w: 80 })} alt="" loading="lazy" /></span>
                <span class="txt">
                  <span class="l1">
                    <span class="who truncate">{callerDisplay(f)}</span>
                    <time class="when" datetime={f.received_at} title={fmtDateTime(f.received_at)}>{fmtSmart(f.received_at)}</time>
                  </span>
                  <span class="l2">
                    <span class="sub truncate">{subLine(f)}</span>
                    <span class="meta">
                      {#if f.label}<span class="badge accent lbl">{f.label}</span>{/if}
                      {#if f.status !== 'ok'}<StatusBadge fax={f.status} />{/if}
                      {#if f.note}<span title={f.note}><Paperclip size={12} /></span>{/if}
                      <span class="pages tabular">{t('common.pagesShort', { n: f.pages })}</span>
                    </span>
                  </span>
                </span>
              </a>
            </div>
          {/each}
          {#if visible.length < total}
            <div class="more">
              <button class="btn sm" onclick={() => load(true)} disabled={loadingMore}>{loadingMore ? t('common.loading') : t('inbox.loadMore', { n: total - visible.length })}</button>
            </div>
          {/if}
        {/if}
      </div>
      <div class="list-foot muted">
        {t('inbox.count', { n: total })} · <kbd>j</kbd>/<kbd>k</kbd> {t('inbox.kbdHint')} <kbd>?</kbd>
      </div>
    </section>
  {/if}

  {#if id}
    <section class="viewer-col">
      {#key id}
        <FaxViewer
          bind:this={viewer}
          {id}
          showBack={!split || true}
          onchange={onViewerChange}
          ondelete={(f) => deleteFaxes([f.id])}
          onclose={closeViewer}
        />
      {/key}
    </section>
  {:else if split}
    <section class="viewer-col placeholder">
      <EmptyState illustration="inbox" title={t('inbox.pick')} text={t('inbox.pickText')} />
    </section>
  {/if}
</div>

<style>
  .inbox {
    display: flex;
    height: calc(100vh - var(--topbar-h));
    min-height: 0;
  }
  .list-col {
    display: flex;
    flex-direction: column;
    width: 100%;
    min-width: 0;
    background: var(--bg-elev);
  }
  .inbox:not(.has-viewer) .list-col {
    max-width: none;
  }
  .split .list-col,
  .inbox:has(.placeholder) .list-col {
    width: 420px;
    flex-shrink: 0;
    border-right: 1px solid var(--border);
  }
  .list-head {
    padding: var(--sp-4) var(--sp-4) var(--sp-3);
    border-bottom: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  h1 {
    font-size: var(--fs-xl);
  }
  .on {
    color: var(--accent);
    background: var(--bg-active);
  }
  .tools {
    flex-wrap: wrap;
  }
  :global(.active-filter) {
    border-color: var(--accent) !important;
    color: var(--accent-soft-text) !important;
    background: var(--accent-soft) !important;
  }
  .fcount {
    min-width: 18px;
    height: 18px;
    border-radius: 9px;
    background: var(--accent);
    color: #fff;
    font-size: 11px;
    display: inline-grid;
    place-items: center;
    padding: 0 5px;
  }
  .filters {
    padding: var(--sp-4);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .chk {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-md);
    cursor: pointer;
  }
  .dates {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-2);
  }
  .search {
    position: relative;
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
  .bulk {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 4px 8px;
    background: var(--accent-soft);
    border-radius: var(--r-md);
    color: var(--accent-soft-text);
  }
  .bulk-n {
    font-weight: 600;
    font-size: var(--fs-sm);
  }
  .list {
    flex: 1;
    overflow-y: auto;
    min-height: 0;
  }
  .row-skel {
    display: flex;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border-bottom: 1px solid var(--border);
  }
  .grow {
    flex: 1;
    display: flex;
    flex-direction: column;
  }
  .item {
    position: relative;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 0 var(--sp-3) 0 var(--sp-2);
    border-bottom: 1px solid var(--border);
    transition: background var(--dur-fast);
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .item.active {
    background: var(--accent-soft);
  }
  .item.checked {
    background: color-mix(in srgb, var(--accent-soft) 60%, transparent);
  }
  .item.cursor {
    box-shadow: inset 3px 0 0 var(--accent);
  }
  .item.unread::before {
    content: '';
    position: absolute;
    left: 3px;
    top: 50%;
    width: 6px;
    height: 6px;
    margin-top: -3px;
    border-radius: 50%;
    background: var(--accent);
  }
  .sel {
    margin: 0 6px 0 8px;
    flex-shrink: 0;
  }
  .star {
    background: none;
    border: 0;
    padding: 6px;
    color: var(--border-strong);
    cursor: pointer;
    border-radius: var(--r-sm);
    display: flex;
    flex-shrink: 0;
  }
  .star:hover {
    color: var(--star);
  }
  .star.on {
    color: var(--star);
  }
  .star.on :global(svg) {
    fill: var(--star);
  }
  .main {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 10px 0;
    color: var(--text);
    text-decoration: none !important;
  }
  .thumb {
    width: 32px;
    height: 43px;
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
  .txt {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .l1,
  .l2 {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
  }
  .who {
    flex: 1;
    font-weight: 500;
  }
  .unread .who {
    font-weight: 700;
  }
  .when {
    font-size: var(--fs-sm);
    color: var(--text-3);
    white-space: nowrap;
  }
  .unread .when {
    color: var(--accent);
    font-weight: 600;
  }
  .sub {
    flex: 1;
    font-size: var(--fs-sm);
    color: var(--text-3);
  }
  .meta {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-3);
    font-size: var(--fs-xs);
    flex-shrink: 0;
  }
  .lbl {
    max-width: 110px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .more {
    display: flex;
    justify-content: center;
    padding: var(--sp-4);
  }
  .list-foot {
    padding: 8px var(--sp-4);
    border-top: 1px solid var(--border);
    font-size: var(--fs-xs);
  }
  .viewer-col {
    flex: 1;
    min-width: 0;
    min-height: 0;
  }
  .placeholder {
    display: grid;
    place-items: center;
    background: var(--bg);
  }
  @media (max-width: 1100px) {
    .split .list-col {
      width: 340px;
    }
  }
  @media (max-width: 860px) {
    .split .list-col {
      display: none;
    }
    .inbox:has(.placeholder) .list-col {
      width: 100%;
      border-right: 0;
    }
    .placeholder,
    .split-toggle {
      display: none;
    }
    .list-foot {
      display: none;
    }
  }
</style>
