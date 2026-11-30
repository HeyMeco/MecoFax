<script lang="ts">
  import { Search, Inbox, Send, BookUser, CornerDownLeft } from '@lucide/svelte';
  import { api } from '../api/client';
  import type { Contact, Fax, Job } from '../api/types';
  import { t, fmtSmart } from '../i18n/index.svelte';
  import { callerDisplay, recipientDisplay, jobStatusLabel } from '../domain';
  import { formatNumber } from '../util/phone';
  import { navigate } from '../router.svelte';
  import { debounce } from '../util/keys';

  let q = $state('');
  let open = $state(false);
  let loading = $state(false);
  let active = $state(0);
  let input: HTMLInputElement | undefined = $state();
  let root: HTMLDivElement | undefined = $state();
  let faxes = $state<Fax[]>([]);
  let jobs = $state<Job[]>([]);
  let contacts = $state<Contact[]>([]);
  let seq = 0;

  export function focus() {
    input?.focus();
    input?.select();
  }

  interface Row {
    kind: 'fax' | 'job' | 'contact' | 'all';
    href: string;
    title: string;
    sub: string;
    meta?: string;
  }
  const rows = $derived<Row[]>([
    ...faxes.map((f) => ({
      kind: 'fax' as const,
      href: `/inbox/${f.id}`,
      title: callerDisplay(f),
      sub: [formatNumber(f.caller_number), f.remote_id].filter(Boolean).join(' · '),
      meta: fmtSmart(f.received_at),
    })),
    ...jobs.map((j) => ({
      kind: 'job' as const,
      href: `/outbox?tab=all&highlight=${j.id}`,
      title: recipientDisplay(j.recipient),
      sub: [j.subject, formatNumber(j.recipient.number)].filter(Boolean).join(' · '),
      meta: jobStatusLabel(j.status),
    })),
    ...contacts.map((c) => ({
      kind: 'contact' as const,
      href: `/phonebook?contact=${c.id}`,
      title: c.name,
      sub: [c.company, c.fax_numbers[0] ? formatNumber(c.fax_numbers[0].number) : ''].filter(Boolean).join(' · '),
    })),
    ...(q.trim() ? [{ kind: 'all' as const, href: `/inbox?q=${encodeURIComponent(q.trim())}`, title: t('search.allInInbox', { q: q.trim() }), sub: '' }] : []),
  ]);

  const run = debounce(async (query: string) => {
    const my = ++seq;
    if (!query.trim()) {
      faxes = [];
      jobs = [];
      contacts = [];
      loading = false;
      return;
    }
    loading = true;
    const [f, j, c] = await Promise.all([
      api.list<Fax>('/faxes', { q: query, limit: 4, folder: 'all' }).catch(() => ({ items: [] as Fax[] })),
      api.list<Job>('/jobs', { q: query, limit: 3 }).catch(() => ({ items: [] as Job[] })),
      api.list<Contact>('/contacts', { q: query, limit: 3 }).catch(() => ({ items: [] as Contact[] })),
    ]);
    if (my !== seq) return;
    faxes = f.items;
    jobs = j.items;
    contacts = c.items;
    loading = false;
    active = 0;
  }, 200);

  function onInput() {
    open = true;
    run(q);
  }

  function go(r: Row) {
    open = false;
    navigate(r.href);
    input?.blur();
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      open = true;
      active = Math.min(rows.length - 1, active + 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      active = Math.max(0, active - 1);
    } else if (e.key === 'Enter') {
      const r = rows[active];
      if (r) {
        e.preventDefault();
        go(r);
      }
    } else if (e.key === 'Escape') {
      if (q) q = '';
      open = false;
      input?.blur();
    }
  }

  function onDoc(e: MouseEvent) {
    if (root && !root.contains(e.target as Node)) open = false;
  }

  const groups: { kind: Row['kind']; label: () => string; icon: typeof Inbox }[] = [
    { kind: 'fax', label: () => t('search.faxes'), icon: Inbox },
    { kind: 'job', label: () => t('search.sent'), icon: Send },
    { kind: 'contact', label: () => t('search.contacts'), icon: BookUser },
  ];
</script>

<svelte:document onclick={onDoc} />

<div class="gs" bind:this={root}>
  <Search size={16} class="ico" />
  <input
    bind:this={input}
    bind:value={q}
    type="search"
    class="input"
    placeholder={t('search.placeholder')}
    aria-label={t('search.placeholder')}
    role="combobox"
    aria-expanded={open && !!q}
    aria-controls="gs-list"
    aria-autocomplete="list"
    aria-activedescendant={open && rows[active] ? `gs-${active}` : undefined}
    oninput={onInput}
    onfocus={() => (open = true)}
    onkeydown={onKey}
  />
  <kbd class="hint" aria-hidden="true">/</kbd>
  {#if open && q.trim()}
    <div class="results" id="gs-list" role="listbox">
      {#if loading && !rows.length}
        <div class="state">{t('common.loading')}</div>
      {/if}
      {#each groups as g (g.kind)}
        {@const items = rows.map((r, i) => ({ r, i })).filter((x) => x.r.kind === g.kind)}
        {#if items.length}
          {@const Icon = g.icon}
          <div class="group">{g.label()}</div>
          {#each items as { r, i } (r.href)}
            <button
              id="gs-{i}"
              class="res"
              class:active={i === active}
              role="option"
              aria-selected={i === active}
              onmouseenter={() => (active = i)}
              onclick={() => go(r)}
            >
              <Icon size={16} />
              <span class="txt">
                <span class="tt truncate">{r.title}</span>
                {#if r.sub}<span class="sb truncate">{r.sub}</span>{/if}
              </span>
              {#if r.meta}<span class="meta">{r.meta}</span>{/if}
            </button>
          {/each}
        {/if}
      {/each}
      {#if !loading && rows.length === 1}
        <div class="state">{t('search.noResults')}</div>
      {/if}
      {#each rows as r, i (r.href)}
        {#if r.kind === 'all'}
          <button
            id="gs-{i}"
            class="res all"
            class:active={i === active}
            role="option"
            aria-selected={i === active}
            onmouseenter={() => (active = i)}
            onclick={() => go(r)}
          >
            <Search size={16} />
            <span class="txt"><span class="tt">{r.title}</span></span>
            <CornerDownLeft size={14} />
          </button>
        {/if}
      {/each}
    </div>
  {/if}
</div>

<style>
  .gs {
    position: relative;
    flex: 1;
    max-width: 520px;
    min-width: 0;
  }
  .gs :global(.ico) {
    position: absolute;
    left: 12px;
    top: 50%;
    transform: translateY(-50%);
    color: var(--text-3);
    pointer-events: none;
  }
  .input {
    padding-left: 36px;
    padding-right: 36px;
    background: var(--bg-elev);
    border-color: var(--border);
    height: 38px;
    border-radius: var(--r-lg);
  }
  .input::-webkit-search-cancel-button {
    display: none;
  }
  .hint {
    position: absolute;
    right: 10px;
    top: 50%;
    transform: translateY(-50%);
    pointer-events: none;
  }
  .gs:focus-within .hint {
    display: none;
  }
  .results {
    position: absolute;
    top: calc(100% + 6px);
    left: 0;
    right: 0;
    z-index: 300;
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow-lg);
    padding: var(--sp-1);
    max-height: 70vh;
    overflow: auto;
    min-width: 300px;
  }
  .group {
    padding: 8px 10px 4px;
    font-size: var(--fs-xs);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-3);
    font-weight: 600;
  }
  .res {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    width: 100%;
    padding: 8px 10px;
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    text-align: left;
    border-radius: var(--r-md);
    cursor: pointer;
  }
  .res :global(svg) {
    color: var(--text-3);
    flex-shrink: 0;
  }
  .res.active {
    background: var(--bg-hover);
  }
  .res.all {
    border-top: 1px solid var(--border);
    border-radius: 0 0 var(--r-md) var(--r-md);
    margin-top: 4px;
  }
  .txt {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .tt {
    font-weight: 560;
    font-size: var(--fs-md);
  }
  .sb {
    font-size: var(--fs-sm);
    color: var(--text-3);
  }
  .meta {
    font-size: var(--fs-xs);
    color: var(--text-3);
    white-space: nowrap;
  }
  .state {
    padding: var(--sp-3);
    color: var(--text-3);
    font-size: var(--fs-md);
  }
  @media (max-width: 640px) {
    .hint {
      display: none;
    }
    .results {
      position: fixed;
      top: calc(var(--topbar-h) + 4px);
      left: 8px;
      right: 8px;
      min-width: 0;
    }
  }
</style>
