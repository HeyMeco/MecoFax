<script lang="ts">
  import Modal from '../../lib/ui/Modal.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import SipAccountFields from '../../lib/sip/SipAccountFields.svelte';
  import { newAccount, newNumber } from '../../lib/sip/newAccount';
  import type { ForwardRule, SipAccount, SipPreset } from '../../lib/api/types';
  import { api } from '../../lib/api/client';
  import { t } from '../../lib/i18n/index.svelte';
  import { errorText, fieldErrors } from '../../lib/domain';
  import { isValidNumber, stationIdProblem } from '../../lib/util/phone';
  import { toast } from '../../lib/stores/toast.svelte';
  import { loadNumbers } from '../../lib/stores/app.svelte';
  import { Plus, Trash2, Star, ChevronDown, Lock } from '@lucide/svelte';
  import { clone } from './draft.svelte';

  interface Props {
    open: boolean;
    account: SipAccount | null;
    presets: SipPreset[];
    accounts: SipAccount[];
    rules: ForwardRule[];
    onsaved: (a: SipAccount) => void;
  }
  let { open = $bindable(), account, presets, accounts, rules, onsaved }: Props = $props();

  let acc = $state<SipAccount>(newAccount());
  let errors = $state<Record<string, string>>({});
  let numErrors = $state<Record<number, string>>({});
  let saving = $state(false);
  let expanded = $state<Record<number, boolean>>({});

  $effect(() => {
    if (open) {
      acc = account ? { ...clone(account), password: '' } : newAccount(presets.find((p) => p.id === 'fritzbox'));
      errors = {};
      numErrors = {};
      expanded = {};
    }
  });

  const otherHasDefault = $derived(accounts.some((a) => a.id !== acc.id && a.numbers.some((n) => n.default_send)));
  const ro = $derived(acc.managed);

  function addNumber() {
    const first = !otherHasDefault && !acc.numbers.some((n) => n.default_send);
    acc.numbers = [...acc.numbers, newNumber(first)];
  }
  function removeNumber(i: number) {
    const wasDefault = acc.numbers[i].default_send;
    acc.numbers = acc.numbers.filter((_, j) => j !== i);
    if (wasDefault) {
      const next = acc.numbers.find((n) => n.send);
      if (next) next.default_send = true;
    }
  }
  function setDefault(i: number) {
    acc.numbers.forEach((n, j) => (n.default_send = j === i));
    acc.numbers[i].send = true;
  }
  function toggleRule(i: number, id: string, on: boolean) {
    const s = new Set(acc.numbers[i].forward_rule_ids);
    if (on) s.add(id);
    else s.delete(id);
    acc.numbers[i].forward_rule_ids = [...s];
  }
  function nv(v: string): string | null {
    return v.trim() ? v.trim() : null;
  }

  function validate(): boolean {
    const e: Record<string, string> = {};
    if (!acc.name.trim()) e.name = t('field.required');
    if (!acc.registrar.trim()) e.registrar = t('field.required');
    if (!acc.username.trim()) e.username = t('field.required');
    if (!acc.id && acc.register && !acc.password) e.password = t('field.required');
    const ne: Record<number, string> = {};
    acc.numbers.forEach((n, i) => {
      if (!n.number.trim()) ne[i] = t('field.required');
      else if (!isValidNumber(n.number)) ne[i] = t('field.invalid_number');
      else if (n.station_id && stationIdProblem(n.station_id)) ne[i] = t('set.gen.stationIdChars');
    });
    errors = e;
    numErrors = ne;
    return !Object.keys(e).length && !Object.keys(ne).length;
  }

  async function save() {
    if (ro || !validate()) return;
    saving = true;
    const body: Partial<SipAccount> = clone(acc);
    if (!body.password) delete body.password;
    delete body.password_set;
    delete body.managed;
    try {
      const saved = acc.id ? await api.put<SipAccount>(`/sip/accounts/${acc.id}`, body) : await api.post<SipAccount>('/sip/accounts', { ...body, id: undefined });
      // Keep exactly one default sender across all accounts.
      if (saved.numbers.some((n) => n.default_send)) {
        for (const other of accounts) {
          if (other.id === saved.id || other.managed || !other.numbers.some((n) => n.default_send)) continue;
          const o = clone(other);
          o.numbers.forEach((n) => (n.default_send = false));
          const { password_set: _p, managed: _m, ...rest } = o;
          await api.put(`/sip/accounts/${o.id}`, rest).catch(() => {});
        }
      }
      await loadNumbers();
      toast({ kind: 'success', title: t('set.lines.saved') });
      onsaved(saved);
      open = false;
    } catch (err) {
      errors = fieldErrors(err);
      toast({ kind: 'error', title: t('set.saveFailed'), message: errorText(err) });
    } finally {
      saving = false;
    }
  }
</script>

<Modal bind:open size="xl" title={account ? t('set.lines.editTitle', { name: account.name }) : t('set.lines.addTitle')} description={t('set.lines.dialogDesc')} persistent={saving}>
  {#if ro}
    <div class="managed-note small"><Lock size={14} /> {t('set.lines.managedNote')}</div>
  {/if}
  <div class="cols">
    <section>
      <h3>{t('set.lines.connection')}</h3>
      <SipAccountFields bind:account={acc} {presets} {errors} showAdvanced />
      <div class="enable">
        <Switch bind:checked={acc.enabled} label={t('set.lines.enabled')} description={t('set.lines.enabledDesc')} disabled={ro} />
      </div>
    </section>

    <section>
      <div class="num-head">
        <div>
          <h3>{t('set.lines.numbers')}</h3>
          <p class="muted small">{t('set.lines.numbersDesc')}</p>
        </div>
        {#if !ro}
          <button type="button" class="btn sm" onclick={addNumber}><Plus size={15} /> {t('set.lines.addNumber')}</button>
        {/if}
      </div>
      {#if acc.numbers.length === 0}
        <div class="no-nums">
          <p class="muted small">{t('set.lines.noNumbers')}</p>
          {#if !ro}<button type="button" class="btn primary sm" onclick={addNumber}><Plus size={15} /> {t('set.lines.addNumber')}</button>{/if}
        </div>
      {/if}
      <div class="nums">
        {#each acc.numbers as n, i (i)}
          <div class="num card" class:def={n.default_send}>
            <div class="num-main">
              <Field label={t('common.number')} for="nn-{i}" error={numErrors[i]}>
                <input id="nn-{i}" class="input mono sm" bind:value={n.number} disabled={ro} placeholder="030 5557788" inputmode="tel" aria-invalid={!!numErrors[i]} />
              </Field>
              <Field label={t('common.label')} for="nl-{i}">
                <input id="nl-{i}" class="input sm" bind:value={n.label} disabled={ro} placeholder={t('set.lines.labelPh')} />
              </Field>
              {#if !ro}
                <button type="button" class="btn ghost icon sm del" aria-label={t('common.remove')} onclick={() => removeNumber(i)}><Trash2 size={15} /></button>
              {/if}
            </div>
            <div class="num-flags">
              <Switch size="sm" bind:checked={n.receive} label={t('set.lines.receive')} disabled={ro} />
              <Switch
                size="sm"
                bind:checked={n.send}
                label={t('set.lines.send')}
                disabled={ro}
                onchange={(v) => {
                  if (!v && n.default_send) n.default_send = false;
                }}
              />
              <label class="radio" class:on={n.default_send}>
                <input type="radio" name="default-send" checked={n.default_send} disabled={ro || !n.send} onchange={() => setDefault(i)} />
                <Star size={14} />
                {t('set.lines.defaultSender')}
              </label>
              <button type="button" class="more" aria-expanded={!!expanded[i]} onclick={() => (expanded[i] = !expanded[i])}>
                <ChevronDown size={14} class={expanded[i] ? 'rot' : ''} />
                {t('set.lines.moreOptions')}
              </button>
            </div>
            {#if expanded[i]}
              <div class="num-more">
                <div class="grid-2">
                  <Field label={t('set.lines.callerId')} for="nc-{i}" optional help={t('set.lines.callerIdHelp')}>
                    <input id="nc-{i}" class="input mono sm" value={n.outgoing_caller_id ?? ''} oninput={(e) => (n.outgoing_caller_id = nv((e.currentTarget as HTMLInputElement).value))} disabled={ro} />
                  </Field>
                  <Field label={t('set.lines.dialPrefix')} for="np-{i}" optional help={t('set.lines.dialPrefixHelp')}>
                    <input id="np-{i}" class="input mono sm" value={n.dial_prefix ?? ''} oninput={(e) => (n.dial_prefix = nv((e.currentTarget as HTMLInputElement).value))} disabled={ro} />
                  </Field>
                  <Field label={t('set.lines.stationId')} for="ns-{i}" optional help={t('set.lines.stationIdHelp')}>
                    <input id="ns-{i}" class="input mono sm" value={n.station_id ?? ''} maxlength="20" oninput={(e) => (n.station_id = nv((e.currentTarget as HTMLInputElement).value))} disabled={ro} />
                  </Field>
                  <Field label={t('set.lines.inboxLabel')} for="ni-{i}" optional help={t('set.lines.inboxLabelHelp')}>
                    <input id="ni-{i}" class="input sm" value={n.inbox_label ?? ''} oninput={(e) => (n.inbox_label = nv((e.currentTarget as HTMLInputElement).value))} disabled={ro} />
                  </Field>
                </div>
                <div class="rules">
                  <div class="label">{t('set.lines.forwardRules')}</div>
                  {#if rules.length === 0}
                    <p class="muted small">{t('set.lines.noRules')} <a href="/settings/forwarding">{t('set.nav.forwarding')}</a></p>
                  {:else}
                    {#each rules as r (r.id)}
                      <label class="check">
                        <input type="checkbox" checked={n.forward_rule_ids.includes(r.id)} disabled={ro} onchange={(e) => toggleRule(i, r.id, (e.currentTarget as HTMLInputElement).checked)} />
                        {r.name}
                        {#if r.applies_to === 'all'}<span class="badge">{t('set.fwd.appliesAll')}</span>{/if}
                      </label>
                    {/each}
                  {/if}
                </div>
              </div>
            {/if}
          </div>
        {/each}
      </div>
    </section>
  </div>
  {#snippet footer()}
    <button class="btn" onclick={() => (open = false)} disabled={saving}>{ro ? t('common.close') : t('common.cancel')}</button>
    {#if !ro}
      <button class="btn primary" onclick={save} disabled={saving}>{saving ? t('common.saving') : t('common.save')}</button>
    {/if}
  {/snippet}
</Modal>

<style>
  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: var(--sp-6);
  }
  @media (max-width: 900px) {
    .cols {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  h3 {
    font-size: var(--fs-base);
    margin-bottom: var(--sp-3);
  }
  .small {
    font-size: var(--fs-sm);
  }
  .enable {
    margin-top: var(--sp-5);
  }
  .managed-note {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--r-md);
    background: var(--bg-sunken);
    color: var(--text-2);
    margin-bottom: var(--sp-4);
  }
  .num-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--sp-3);
    margin-bottom: var(--sp-3);
  }
  .num-head h3 {
    margin-bottom: 2px;
  }
  .no-nums {
    padding: var(--sp-5);
    border: 1px dashed var(--border-strong);
    border-radius: var(--r-lg);
    text-align: center;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-3);
  }
  .nums {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .num {
    padding: var(--sp-3) var(--sp-4);
    box-shadow: none;
  }
  .num.def {
    border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
  }
  .num-main {
    display: grid;
    grid-template-columns: minmax(0, 1.2fr) minmax(0, 1fr) auto;
    gap: var(--sp-3);
    align-items: start;
  }
  .del {
    margin-top: 26px;
    color: var(--text-3);
  }
  .num-flags {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2) var(--sp-5);
    margin-top: var(--sp-3);
  }
  .radio {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--fs-md);
    font-weight: 560;
    cursor: pointer;
    color: var(--text-2);
  }
  .radio.on {
    color: var(--accent-soft-text);
  }
  .radio.on :global(svg) {
    fill: var(--accent);
    color: var(--accent);
  }
  .more {
    margin-left: auto;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    border: 0;
    background: none;
    color: var(--text-3);
    font: inherit;
    font-size: var(--fs-sm);
    cursor: pointer;
    padding: 4px;
    border-radius: var(--r-sm);
  }
  .more:hover {
    color: var(--text);
  }
  .more :global(svg) {
    transform: rotate(-90deg);
    transition: transform var(--dur);
  }
  .more :global(svg.rot) {
    transform: none;
  }
  .num-more {
    margin-top: var(--sp-3);
    padding-top: var(--sp-3);
    border-top: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }
  .rules {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .check {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-md);
    cursor: pointer;
  }
  @media (max-width: 520px) {
    .num-main {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .num-main :global(.field:nth-child(2)) {
      grid-column: 1 / 2;
      grid-row: 2;
    }
  }
</style>
