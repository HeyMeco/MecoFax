<script lang="ts">
  import { api, url } from '../../lib/api/client';
  import type { Draft, Fax, ForwardRule, OkMessage } from '../../lib/api/types';
  import { app } from '../../lib/stores/app.svelte';
  import { toast } from '../../lib/stores/toast.svelte';
  import { navigate } from '../../lib/router.svelte';
  import { t, fmtDateTime, fmtDuration, fmtBitrate } from '../../lib/i18n/index.svelte';
  import { callerDisplay, errorText, failureText, transportLabel } from '../../lib/domain';
  import { formatNumber } from '../../lib/util/phone';
  import PageViewer from '../../lib/ui/PageViewer.svelte';
  import Menu from '../../lib/ui/Menu.svelte';
  import Modal from '../../lib/ui/Modal.svelte';
  import StatusBadge from '../../lib/ui/StatusBadge.svelte';
  import ContactDialog from '../phonebook/ContactDialog.svelte';
  import {
    ArrowLeft,
    Reply,
    Forward,
    Download,
    Printer,
    Star,
    Archive,
    ArchiveRestore,
    Trash2,
    MailOpen,
    UserPlus,
    Info,
    EllipsisVertical,
    TriangleAlert,
    Mail,
    CircleCheck,
    CircleX,
    Clock,
  } from '@lucide/svelte';

  interface Props {
    id: string;
    onchange: (f: Fax) => void;
    ondelete: (f: Fax) => void;
    onclose: () => void;
    showBack: boolean;
  }
  let { id, onchange, ondelete, onclose, showBack }: Props = $props();

  let fax = $state<Fax | null>(null);
  let loadError = $state<string | null>(null);
  let infoOpen = $state(typeof window !== 'undefined' && window.innerWidth >= 1500);
  let rules = $state<ForwardRule[]>([]);
  let forwardOpen = $state(false);
  let forwardEmail = $state('');
  let forwardBusy = $state(false);
  let contactOpen = $state(false);
  let note = $state('');
  let label = $state('');
  let replyBusy = $state(false);

  $effect(() => {
    const fid = id;
    fax = null;
    loadError = null;
    api
      .get<Fax>(`/faxes/${fid}`)
      .then((f) => {
        if (fid !== id) return;
        fax = f;
        note = f.note;
        label = f.label ?? '';
        onchange(f);
      })
      .catch((e) => (loadError = errorText(e)));
  });

  async function loadRules() {
    if (rules.length || !app.isAdmin) return;
    try {
      rules = (await api.list<ForwardRule>('/forwarding')).items;
    } catch {
      /* ignore */
    }
  }

  /** External updates (SSE) */
  export function update(f: Fax) {
    if (fax && f.id === fax.id) fax = { ...fax, ...f };
  }

  async function patch(p: Partial<Pick<Fax, 'read' | 'archived' | 'starred' | 'label' | 'note'>>) {
    if (!fax) return;
    const prev = fax;
    fax = { ...fax, ...p };
    onchange(fax);
    try {
      const f = await api.patch<Fax>(`/faxes/${prev.id}`, p);
      fax = f;
      onchange(f);
    } catch (e) {
      fax = prev;
      onchange(prev);
      toast({ kind: 'error', title: errorText(e) });
    }
  }

  async function reply() {
    if (!fax) return;
    replyBusy = true;
    try {
      const d = await api.post<Draft>(`/faxes/${fax.id}/reply`);
      navigate(`/send/${d.id}`);
    } catch (e) {
      toast({ kind: 'error', title: errorText(e) });
    } finally {
      replyBusy = false;
    }
  }

  async function forward(body: { rule_id: string } | { email: string }) {
    if (!fax) return;
    forwardBusy = true;
    try {
      const r = await api.post<OkMessage>(`/faxes/${fax.id}/forward`, body);
      toast({ kind: r.ok ? 'success' : 'error', title: r.ok ? t('viewer.forwarded') : t('viewer.forwardFailed'), message: r.message });
      if (r.ok) forwardOpen = false;
    } catch (e) {
      toast({ kind: 'error', title: errorText(e) });
    } finally {
      forwardBusy = false;
    }
  }

  function print() {
    if (!fax) return;
    window.open(url(`/faxes/${fax.id}/pdf`), '_blank', 'noopener');
  }

  const numberInfo = $derived(fax ? app.numbers.find((n) => n.id === fax!.number_id) : undefined);
  function tRes(r: string): string {
    if (r === 'standard' || r === 'fine' || r === 'super_fine') return t(`res.${r}`);
    return r;
  }
  const failure = $derived(fax?.failure ? failureText(fax.failure.code, fax.failure.message) : null);
</script>

<div class="fv">
  <header class="fv-head">
    {#if showBack}
      <button class="btn ghost icon" aria-label={t('common.back')} onclick={onclose}><ArrowLeft size={18} /></button>
    {/if}
    <div class="title">
      {#if fax}
        <h2 class="truncate">{callerDisplay(fax)}</h2>
        <div class="muted small truncate">
          {fmtDateTime(fax.received_at, { dateStyle: 'medium', timeStyle: 'short' })} · {t('common.pages', { n: fax.pages })}
        </div>
      {:else if !loadError}
        <span class="skeleton" style="width:200px;height:20px"></span>
      {/if}
    </div>
    {#if fax}
      <div class="acts">
        <button class="btn sm" onclick={reply} disabled={replyBusy}><Reply size={16} /><span class="hide-sm">{t('viewer.reply')}</span></button>
        <button class="btn sm" onclick={() => { forwardOpen = true; void loadRules(); }}><Forward size={16} /><span class="hide-sm">{t('viewer.forward')}</span></button>
        <a class="btn sm icon" href={url(`/faxes/${fax.id}/pdf`, { download: 1 })} data-native aria-label={t('viewer.downloadPdf')} title={t('viewer.downloadPdf')}><Download size={16} /></a>
        <button class="btn ghost icon sm" class:starred={fax.starred} onclick={() => patch({ starred: !fax!.starred })} aria-label={fax.starred ? t('inbox.unstar') : t('inbox.star')} aria-pressed={fax.starred} title={t('inbox.star')}>
          <Star size={18} />
        </button>
        <button class="btn ghost icon sm" onclick={() => patch({ archived: !fax!.archived })} aria-label={fax.archived ? t('inbox.unarchive') : t('inbox.archive')} title={fax.archived ? t('inbox.unarchive') : t('inbox.archive')}>
          {#if fax.archived}<ArchiveRestore size={18} />{:else}<Archive size={18} />{/if}
        </button>
        <button class="btn ghost icon sm" onclick={() => ondelete(fax!)} aria-label={t('common.delete')} title={t('common.delete')}><Trash2 size={18} /></button>
        <Menu label={t('common.more')} buttonClass="btn ghost icon sm">
          {#snippet trigger()}<EllipsisVertical size={18} />{/snippet}
          {#snippet children(close)}
            <button class="menu-item" role="menuitem" onclick={() => { close(); print(); }}><Printer size={16} /> {t('common.print')}</button>
            <a class="menu-item" role="menuitem" href={url(`/faxes/${fax!.id}/pdf`, { download: 1 })} data-native onclick={close}><Download size={16} /> {t('viewer.downloadPdf')}</a>
            <a class="menu-item" role="menuitem" href={url(`/faxes/${fax!.id}/tiff`)} data-native download onclick={close}><Download size={16} /> {t('viewer.downloadTiff')}</a>
            <div class="menu-sep"></div>
            <button class="menu-item" role="menuitem" onclick={() => { close(); patch({ read: false }); onclose(); }}><MailOpen size={16} /> {t('inbox.markUnread')}</button>
            {#if !fax!.contact}
              <button class="menu-item" role="menuitem" onclick={() => { close(); contactOpen = true; }}><UserPlus size={16} /> {t('viewer.addContact')}</button>
            {/if}
          {/snippet}
        </Menu>
        <button class="btn ghost icon sm" class:on={infoOpen} onclick={() => (infoOpen = !infoOpen)} aria-label={t('viewer.info')} aria-pressed={infoOpen} title={t('viewer.info')}><Info size={18} /></button>
      </div>
    {/if}
  </header>

  {#if loadError}
    <div class="err-box"><TriangleAlert size={18} /> {loadError}</div>
  {:else if fax}
    {#if failure}
      <div class="banner {fax.status}">
        <TriangleAlert size={16} />
        <div><strong>{failure.title}</strong>{#if failure.hint}<span> — {failure.hint}</span>{/if}</div>
      </div>
    {/if}
    <div class="fv-body">
      <div class="pages">
        {#if fax.pages > 0}
          {#key fax.id}
            <PageViewer pages={fax.pages} pageUrl={(i) => url(`/faxes/${fax!.id}/pages/${i}/preview.png`)} />
          {/key}
        {:else}
          <div class="err-box">{t('viewer.noPages')}</div>
        {/if}
      </div>
      {#if infoOpen}
        <aside class="meta" aria-label={t('viewer.info')}>
          <section>
            <h3>{t('viewer.sender')}</h3>
            <div class="who">
              <div class="big">{callerDisplay(fax)}</div>
              {#if fax.contact?.company}<div class="muted">{fax.contact.company}</div>{/if}
              <div class="mono small">{fax.caller_number ? formatNumber(fax.caller_number) : t('viewer.anonymous')}</div>
            </div>
            {#if fax.contact}
              <a class="small" href="/phonebook?contact={fax.contact.id}">{t('viewer.openContact')}</a>
            {:else if fax.caller_number}
              <button class="btn sm" onclick={() => (contactOpen = true)}><UserPlus size={14} /> {t('viewer.addContact')}</button>
            {/if}
          </section>
          <section>
            <h3>{t('viewer.details')}</h3>
            <dl>
              <dt>{t('viewer.status')}</dt>
              <dd><StatusBadge fax={fax.status} /></dd>
              <dt>{t('viewer.calledNumber')}</dt>
              <dd>{formatNumber(fax.called_number)}{numberInfo?.label ? ` · ${numberInfo.label}` : ''}</dd>
              <dt>{t('viewer.remoteId')}</dt>
              <dd class="mono">{fax.remote_id || '—'}</dd>
              <dt>{t('viewer.received')}</dt>
              <dd>{fmtDateTime(fax.received_at)}</dd>
              <dt>{t('viewer.duration')}</dt>
              <dd>{fmtDuration(fax.duration_secs)}</dd>
            </dl>
          </section>
          <section>
            <h3>{t('viewer.transmission')}</h3>
            <dl>
              <dt>{t('viewer.speed')}</dt>
              <dd>{fmtBitrate(fax.info.bit_rate)}</dd>
              <dt>ECM</dt>
              <dd>{fax.info.ecm == null ? '—' : fax.info.ecm ? t('common.on') : t('common.off')}</dd>
              <dt>{t('viewer.resolution')}</dt>
              <dd>{fax.info.resolution ? tRes(fax.info.resolution) : '—'}</dd>
              <dt>{t('viewer.compression')}</dt>
              <dd>{fax.info.compression ?? '—'}</dd>
              <dt>{t('viewer.transport')}</dt>
              <dd>{transportLabel(fax.info.transport)}</dd>
            </dl>
          </section>
          <section>
            <h3><label for="fv-label">{t('viewer.label')}</label></h3>
            <input
              id="fv-label"
              class="input sm"
              bind:value={label}
              placeholder={t('viewer.labelPh')}
              onblur={() => label !== (fax!.label ?? '') && patch({ label: label.trim() || null })}
              onkeydown={(e) => e.key === 'Enter' && (e.currentTarget as HTMLInputElement).blur()}
            />
          </section>
          <section>
            <h3><label for="fv-note">{t('viewer.note')}</label></h3>
            <textarea
              id="fv-note"
              class="textarea"
              rows="3"
              bind:value={note}
              placeholder={t('viewer.notePh')}
              onblur={() => note !== fax!.note && patch({ note })}
            ></textarea>
          </section>
          {#if fax.forwarding.length}
            <section>
              <h3>{t('viewer.forwarding')}</h3>
              <ul class="fwd">
                {#each fax.forwarding as fw (fw.rule_id + fw.at)}
                  <li>
                    {#if fw.status === 'ok'}<CircleCheck size={15} class="ok" />{:else if fw.status === 'failed'}<CircleX size={15} class="bad" />{:else}<Clock size={15} />{/if}
                    <div>
                      <div>{fw.rule_name}</div>
                      <div class="muted small">{fmtDateTime(fw.at)}{fw.message ? ` · ${fw.message}` : ''}</div>
                    </div>
                  </li>
                {/each}
              </ul>
            </section>
          {/if}
        </aside>
      {/if}
    </div>
  {:else}
    <div class="fv-body"><div class="pages loading"><div class="skeleton paperskel"></div></div></div>
  {/if}
</div>

<Modal bind:open={forwardOpen} title={t('viewer.forwardTitle')} description={t('viewer.forwardDesc')}>
  {#if rules.length}
    <div class="label">{t('viewer.forwardRule')}</div>
    <div class="rules">
      {#each rules as r (r.id)}
        <button class="rule" disabled={forwardBusy} onclick={() => forward({ rule_id: r.id })}>
          <Forward size={16} />
          <span class="truncate">{r.name}</span>
          <span class="badge">{t(`viewer.ruleType.${r.action.type}`)}</span>
        </button>
      {/each}
    </div>
    <div class="or"><span>{t('common.or')}</span></div>
  {/if}
  <form
    onsubmit={(e) => {
      e.preventDefault();
      if (forwardEmail.includes('@')) forward({ email: forwardEmail.trim() });
    }}
  >
    <label class="label" for="fw-mail">{t('viewer.forwardEmail')}</label>
    <div class="row">
      <input id="fw-mail" class="input" type="email" bind:value={forwardEmail} placeholder="name@example.de" />
      <button class="btn primary" type="submit" disabled={forwardBusy || !forwardEmail.includes('@')}><Mail size={16} /> {t('common.send')}</button>
    </div>
    {#if !app.settings?.smtp.host}<p class="help">{t('viewer.smtpMissing')}</p>{/if}
  </form>
</Modal>

{#if fax}
  <ContactDialog
    bind:open={contactOpen}
    contact={{ name: fax.caller_name ?? '', company: '', fax_numbers: [{ label: '', number: fax.caller_number }] }}
    onsaved={(c) => {
      if (fax) {
        fax = { ...fax, contact: { id: c.id, name: c.name, company: c.company } };
        onchange(fax);
      }
    }}
  />
{/if}

<style>
  .fv {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    background: var(--bg-elev);
  }
  .fv-head {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border-bottom: 1px solid var(--border);
    min-height: 64px;
  }
  .title {
    flex: 1;
    min-width: 0;
  }
  .title h2 {
    font-size: var(--fs-lg);
  }
  .small {
    font-size: var(--fs-sm);
  }
  .acts {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .starred {
    color: var(--star);
  }
  .starred :global(svg) {
    fill: var(--star);
  }
  .on {
    background: var(--bg-active);
    color: var(--accent);
  }
  .banner {
    display: flex;
    gap: var(--sp-2);
    align-items: flex-start;
    padding: var(--sp-2) var(--sp-4);
    font-size: var(--fs-md);
    background: var(--warning-soft);
    color: var(--warning-soft-text);
  }
  .banner.failed {
    background: var(--danger-soft);
    color: var(--danger-soft-text);
  }
  .banner :global(svg) {
    margin-top: 3px;
    flex-shrink: 0;
  }
  .fv-body {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .pages {
    flex: 1;
    min-width: 0;
    min-height: 0;
  }
  .pages.loading {
    display: grid;
    place-items: center;
    background: var(--bg-sunken);
  }
  .paperskel {
    width: min(520px, 80%);
    aspect-ratio: 1728/2339;
  }
  .meta {
    width: 300px;
    flex-shrink: 0;
    border-left: 1px solid var(--border);
    overflow-y: auto;
    padding: var(--sp-4);
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
  }
  .meta h3 {
    font-size: var(--fs-xs);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-3);
    margin-bottom: var(--sp-2);
  }
  .who {
    margin-bottom: var(--sp-2);
  }
  .big {
    font-weight: 650;
    font-size: var(--fs-lg);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px var(--sp-3);
    margin: 0;
    font-size: var(--fs-md);
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
    text-align: right;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .fwd {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    font-size: var(--fs-md);
  }
  .fwd li {
    display: flex;
    gap: var(--sp-2);
  }
  .fwd :global(.ok) {
    color: var(--success);
    margin-top: 3px;
  }
  .fwd :global(.bad) {
    color: var(--danger);
    margin-top: 3px;
  }
  .err-box {
    margin: var(--sp-6);
    display: flex;
    gap: var(--sp-2);
    align-items: center;
    color: var(--text-2);
  }
  .rules {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .rule {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--bg-elev);
    color: var(--text);
    font: inherit;
    cursor: pointer;
    text-align: left;
  }
  .rule:hover {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .rule span.truncate {
    flex: 1;
  }
  .or {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    color: var(--text-3);
    font-size: var(--fs-sm);
    margin: var(--sp-4) 0;
  }
  .or::before,
  .or::after {
    content: '';
    flex: 1;
    height: 1px;
    background: var(--border);
  }
  @media (max-width: 1280px) {
    .meta {
      position: absolute;
      right: 0;
      top: 64px;
      bottom: 0;
      background: var(--bg-elev);
      box-shadow: var(--shadow-lg);
      z-index: 5;
    }
    .fv {
      position: relative;
    }
  }
  @media (max-width: 640px) {
    .hide-sm {
      display: none;
    }
    .meta {
      width: 100%;
    }
    .fv-head {
      padding: var(--sp-2) var(--sp-2);
      gap: var(--sp-1);
      flex-wrap: wrap;
    }
    .title {
      flex: 1 1 calc(100% - 52px);
    }
    .acts {
      width: 100%;
      justify-content: space-between;
    }
    .meta {
      top: 112px;
    }
  }
</style>
