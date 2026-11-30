<script lang="ts">
  import { api } from '../../lib/api/client';
  import type { Contact, ContactSuggestion, Recipient } from '../../lib/api/types';
  import { t } from '../../lib/i18n/index.svelte';
  import { formatNumber, numberProblem, sameNumber } from '../../lib/util/phone';
  import { debounce } from '../../lib/util/keys';
  import { X, UserPlus, User, Star, CircleAlert } from '@lucide/svelte';

  interface Props {
    recipients: Recipient[];
    onchange: (r: Recipient[]) => void;
    onaddcontact: (r: Recipient) => void;
    error?: string | null;
    id?: string;
  }
  let { recipients, onchange, onaddcontact, error, id = 'rcpt' }: Props = $props();

  let text = $state('');
  let open = $state(false);
  let active = $state(0);
  let suggestions = $state<ContactSuggestion[]>([]);
  let favorites = $state<ContactSuggestion[]>([]);
  let localError = $state<string | null>(null);
  let input: HTMLInputElement | undefined = $state();
  let root: HTMLDivElement | undefined = $state();
  let seq = 0;

  export function focus() {
    input?.focus();
  }

  async function loadFavorites() {
    if (favorites.length) return;
    try {
      const r = await api.list<Contact>('/contacts', { favorite: true, limit: 8 });
      favorites = r.items.flatMap((c) =>
        c.fax_numbers.slice(0, 1).map((n) => ({ contact_id: c.id, name: c.name, company: c.company, label: n.label, number: n.number })),
      );
    } catch {
      /* ignore */
    }
  }

  const search = debounce(async (q: string) => {
    const my = ++seq;
    if (!q.trim()) {
      suggestions = [];
      return;
    }
    try {
      const r = await api.get<ContactSuggestion[] | { items: ContactSuggestion[] }>('/contacts/search', { q });
      if (my === seq) {
        suggestions = Array.isArray(r) ? r : r.items;
        active = 0;
      }
    } catch {
      if (my === seq) suggestions = [];
    }
  }, 150);

  const list = $derived(
    (text.trim() ? suggestions : favorites).filter((s) => !recipients.some((r) => sameNumber(r.number, s.number))),
  );
  const manualProblem = $derived(text.trim() ? numberProblem(text) : null);
  const looksLikeNumber = $derived(/^[\d\s+()\-/.]+$/.test(text.trim()) && text.trim().length > 0);

  function add(r: Recipient) {
    if (recipients.some((x) => sameNumber(x.number, r.number))) {
      localError = t('compose.rcpt.duplicate');
      return;
    }
    onchange([...recipients, r]);
    text = '';
    suggestions = [];
    localError = null;
    active = 0;
    input?.focus();
  }

  function pick(s: ContactSuggestion) {
    add({ number: s.number, name: s.name, company: s.company, contact_id: s.contact_id });
  }

  async function addManual(): Promise<boolean> {
    const v = text.trim();
    if (!v) return false;
    const p = numberProblem(v);
    if (p) {
      localError = t(`compose.rcpt.problem.${p}`);
      return false;
    }
    const r: Recipient = { number: v, name: '', company: '', contact_id: null };
    add(r);
    // Attach a matching contact if one exists.
    try {
      const res = await api.get<{ contact: Contact | null }>('/contacts/lookup', { number: v });
      if (res.contact) {
        const c = res.contact;
        const cur = [...recipients];
        const i = cur.findIndex((x) => x.number === v);
        if (i >= 0) {
          cur[i] = { ...cur[i], name: c.name, company: c.company, contact_id: c.id };
          onchange(cur);
        }
      }
    } catch {
      /* ignore */
    }
    return true;
  }

  function remove(i: number) {
    onchange(recipients.filter((_, j) => j !== i));
    input?.focus();
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      open = true;
      active = Math.min(list.length - 1, active + 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      active = Math.max(0, active - 1);
    } else if (e.key === 'Enter' || e.key === 'Tab' || e.key === ',' || e.key === ';') {
      if (!text.trim()) return;
      if (open && list[active] && !(looksLikeNumber && e.key !== 'Enter')) {
        e.preventDefault();
        pick(list[active]);
      } else if (looksLikeNumber || e.key === 'Enter') {
        e.preventDefault();
        void addManual();
      }
    } else if (e.key === 'Backspace' && !text && recipients.length) {
      remove(recipients.length - 1);
    } else if (e.key === 'Escape') {
      open = false;
    }
  }

  function onPaste(e: ClipboardEvent) {
    const s = e.clipboardData?.getData('text') ?? '';
    const parts = s.split(/[\n,;]+/).map((x) => x.trim()).filter(Boolean);
    if (parts.length > 1) {
      e.preventDefault();
      const next = [...recipients];
      for (const p of parts) if (!numberProblem(p) && !next.some((x) => sameNumber(x.number, p))) next.push({ number: p, name: '', company: '', contact_id: null });
      onchange(next);
    }
  }

  function onDoc(e: MouseEvent) {
    if (root && !root.contains(e.target as Node)) open = false;
  }
</script>

<svelte:document onclick={onDoc} />

<div class="ri" bind:this={root}>
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="box input" aria-invalid={!!(error || localError)} onclick={() => input?.focus()}>
    {#each recipients as r, i (r.number)}
      {@const bad = numberProblem(r.number) !== null}
      <span class="chip" class:bad title={formatNumber(r.number)}>
        <span class="avatar" class:known={!!r.contact_id}>{#if r.contact_id}<User size={12} />{:else}#{/if}</span>
        <span class="chip-txt">
          {#if r.name}<span class="nm">{r.name}</span><span class="num">{formatNumber(r.number)}</span>{:else}<span class="nm">{formatNumber(r.number)}</span>{/if}
        </span>
        {#if bad}<CircleAlert size={14} class="warn" />{/if}
        {#if !r.contact_id && !bad}
          <button type="button" class="chip-btn" title={t('compose.rcpt.addToBook')} aria-label={t('compose.rcpt.addToBook')} onclick={(e) => { e.stopPropagation(); onaddcontact(r); }}><UserPlus size={13} /></button>
        {/if}
        <button type="button" class="chip-btn" aria-label={t('common.removeItem', { item: r.name || r.number })} onclick={(e) => { e.stopPropagation(); remove(i); }}><X size={13} /></button>
      </span>
    {/each}
    <input
      bind:this={input}
      {id}
      bind:value={text}
      placeholder={recipients.length ? t('compose.rcpt.more') : t('compose.rcpt.placeholder')}
      autocomplete="off"
      spellcheck="false"
      role="combobox"
      aria-expanded={open && list.length > 0}
      aria-controls="{id}-list"
      aria-autocomplete="list"
      aria-activedescendant={open && list[active] ? `${id}-opt-${active}` : undefined}
      aria-describedby="{id}-help"
      oninput={() => {
        open = true;
        localError = null;
        search(text);
      }}
      onfocus={() => {
        open = true;
        void loadFavorites();
      }}
      onkeydown={onKey}
      onpaste={onPaste}
      onblur={() => setTimeout(() => {
        if (!root?.contains(document.activeElement) && looksLikeNumber && !manualProblem) void addManual();
      }, 150)}
    />
  </div>
  {#if open && (list.length > 0 || (looksLikeNumber && text.trim()))}
    <ul class="dd" id="{id}-list" role="listbox">
      {#if !text.trim() && list.length}
        <li class="dd-head" role="presentation"><Star size={12} /> {t('compose.rcpt.favorites')}</li>
      {/if}
      {#each list as s, i (s.contact_id + s.number)}
        <li
          id="{id}-opt-{i}"
          role="option"
          aria-selected={i === active}
          class:active={i === active}
          onmousedown={(e) => {
            e.preventDefault();
            pick(s);
          }}
          onmouseenter={() => (active = i)}
        >
          <span class="dd-av">{s.name.slice(0, 1).toUpperCase()}</span>
          <span class="dd-txt">
            <span class="dd-name">{s.name}{#if s.company && s.company !== s.name}<span class="muted"> · {s.company}</span>{/if}</span>
            <span class="dd-num tabular">{formatNumber(s.number)}{#if s.label}<span class="muted"> · {s.label}</span>{/if}</span>
          </span>
        </li>
      {/each}
      {#if looksLikeNumber && text.trim()}
        <li
          class="manual"
          role="option"
          aria-selected={false}
          onmousedown={(e) => {
            e.preventDefault();
            void addManual();
          }}
        >
          {#if manualProblem}
            <CircleAlert size={14} /> {t(`compose.rcpt.problem.${manualProblem}`)}
          {:else}
            {t('compose.rcpt.useNumber', { n: formatNumber(text.trim()) })} <kbd>Enter</kbd>
          {/if}
        </li>
      {/if}
    </ul>
  {/if}
  {#if error || localError}
    <div class="error-text" role="alert">{localError ?? error}</div>
  {:else}
    <div class="help" id="{id}-help">{t('compose.rcpt.help')}</div>
  {/if}
</div>

<style>
  .ri {
    position: relative;
  }
  .box {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    height: auto;
    min-height: 46px;
    padding: 6px 8px;
    cursor: text;
  }
  .box:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 22%, transparent);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 32px;
    padding: 0 4px 0 4px;
    border-radius: var(--r-full);
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    max-width: 100%;
  }
  .chip.bad {
    border-color: var(--danger);
    background: var(--danger-soft);
  }
  .chip :global(.warn) {
    color: var(--danger);
  }
  .avatar {
    width: 24px;
    height: 24px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--bg-active);
    color: var(--text-3);
    font-size: 11px;
    font-weight: 700;
    flex-shrink: 0;
  }
  .avatar.known {
    background: var(--accent);
    color: #fff;
  }
  .chip-txt {
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
    overflow: hidden;
  }
  .nm {
    font-weight: 560;
    font-size: var(--fs-md);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .num {
    font-size: var(--fs-xs);
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .chip-btn {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    border: 0;
    background: none;
    color: var(--text-3);
    display: grid;
    place-items: center;
    cursor: pointer;
    padding: 0;
    flex-shrink: 0;
  }
  .chip-btn:hover {
    background: var(--bg-active);
    color: var(--text);
  }
  input {
    flex: 1;
    min-width: 180px;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
    font: inherit;
    height: 32px;
    padding: 0 6px;
  }
  .dd {
    position: absolute;
    z-index: 60;
    top: 52px;
    left: 0;
    right: 0;
    list-style: none;
    margin: 0;
    padding: 4px;
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow-lg);
    max-height: 320px;
    overflow: auto;
  }
  .dd li {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 8px 10px;
    border-radius: var(--r-md);
    cursor: pointer;
  }
  .dd li.active {
    background: var(--bg-hover);
  }
  .dd .dd-head {
    font-size: var(--fs-xs);
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    font-weight: 600;
    cursor: default;
    gap: 4px;
    padding: 6px 10px 2px;
  }
  .dd-av {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    display: grid;
    place-items: center;
    font-weight: 700;
    flex-shrink: 0;
  }
  .dd-txt {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .dd-name {
    font-weight: 560;
  }
  .dd-num {
    font-size: var(--fs-sm);
  }
  .manual {
    border-top: 1px solid var(--border);
    color: var(--text-2);
    font-size: var(--fs-md);
    justify-content: space-between;
  }
</style>
