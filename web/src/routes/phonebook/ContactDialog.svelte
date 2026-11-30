<script lang="ts">
  import { api } from '../../lib/api/client';
  import type { Contact, ContactNumber } from '../../lib/api/types';
  import Modal from '../../lib/ui/Modal.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import { toast } from '../../lib/stores/toast.svelte';
  import { t } from '../../lib/i18n/index.svelte';
  import { errorText, fieldErrors } from '../../lib/domain';
  import { formatNumber, numberProblem } from '../../lib/util/phone';
  import { Plus, Trash2, Star } from '@lucide/svelte';

  interface Props {
    open: boolean;
    contact?: Partial<Contact> | null;
    onsaved?: (c: Contact) => void;
    ondeleted?: (id: string) => void;
  }
  let { open = $bindable(), contact = null, onsaved, ondeleted }: Props = $props();

  let name = $state('');
  let company = $state('');
  let numbers = $state<ContactNumber[]>([]);
  let phone = $state('');
  let email = $state('');
  let notes = $state('');
  let favorite = $state(false);
  let errors = $state<Record<string, string>>({});
  let saving = $state(false);
  let touched = $state(false);

  const editing = $derived(!!contact?.id);

  $effect(() => {
    if (open) {
      const c = contact ?? {};
      name = c.name ?? '';
      company = c.company ?? '';
      numbers = c.fax_numbers?.length ? c.fax_numbers.map((n) => ({ ...n })) : [{ label: '', number: '' }];
      phone = c.phone ?? '';
      email = c.email ?? '';
      notes = c.notes ?? '';
      favorite = c.favorite ?? false;
      errors = {};
      touched = false;
    }
  });

  const LABELS = $derived([t('pb.lbl.office'), t('pb.lbl.home'), t('pb.lbl.accounting'), t('pb.lbl.sales'), t('pb.lbl.central')]);

  function numErr(n: string): string | null {
    if (!touched && !n) return null;
    const p = numberProblem(n);
    return p ? t(`compose.rcpt.problem.${p}`) : null;
  }

  async function save(e?: Event) {
    e?.preventDefault();
    touched = true;
    const errs: Record<string, string> = {};
    if (!name.trim() && !company.trim()) errs.name = t('field.required');
    const nums = numbers.filter((n) => n.number.trim());
    if (!nums.length) errs.fax_numbers = t('pb.needNumber');
    if (nums.some((n) => numberProblem(n.number))) errs.fax_numbers = t('field.invalid_number');
    if (email && !/^\S+@\S+\.\S+$/.test(email)) errs.email = t('field.invalid_email');
    errors = errs;
    if (Object.keys(errs).length) return;
    saving = true;
    const body = {
      name: name.trim() || company.trim(),
      company: company.trim(),
      fax_numbers: nums.map((n) => ({ label: n.label.trim(), number: n.number.trim() })),
      phone: phone.trim(),
      email: email.trim(),
      notes,
      favorite,
    };
    try {
      const c = editing ? await api.put<Contact>(`/contacts/${contact!.id}`, { ...contact, ...body }) : await api.post<Contact>('/contacts', body);
      toast({ kind: 'success', title: editing ? t('pb.saved') : t('pb.created', { name: c.name }) });
      open = false;
      onsaved?.(c);
    } catch (err) {
      const fe = fieldErrors(err);
      if (Object.keys(fe).length) errors = fe;
      else toast({ kind: 'error', title: errorText(err) });
    } finally {
      saving = false;
    }
  }

  async function del() {
    if (!contact?.id) return;
    const ok = await confirm({ title: t('pb.deleteTitle'), message: t('pb.deleteText', { name }), confirmLabel: t('common.delete'), danger: true });
    if (!ok) return;
    try {
      await api.del(`/contacts/${contact.id}`);
      open = false;
      ondeleted?.(contact.id);
      toast({ kind: 'success', title: t('pb.deleted') });
    } catch (err) {
      toast({ kind: 'error', title: errorText(err) });
    }
  }
</script>

<Modal bind:open title={editing ? t('pb.editTitle') : t('pb.newTitle')} size="md" persistent={saving}>
  <form id="contact-form" class="form" onsubmit={save} novalidate>
    <div class="grid-2">
      <div>
        <label class="label" for="ct-name">{t('common.name')}</label>
        <!-- svelte-ignore a11y_autofocus -->
        <input id="ct-name" class="input" bind:value={name} aria-invalid={!!errors.name} autofocus={!editing} placeholder={t('pb.namePh')} />
        {#if errors.name}<div class="error-text">{errors.name}</div>{/if}
      </div>
      <div>
        <label class="label" for="ct-company">{t('common.company')} <span class="opt">{t('common.optional')}</span></label>
        <input id="ct-company" class="input" bind:value={company} placeholder={t('pb.companyPh')} />
      </div>
    </div>

    <fieldset>
      <legend class="label">{t('pb.faxNumbers')}</legend>
      <datalist id="ct-labels">
        {#each LABELS as l (l)}<option value={l}></option>{/each}
      </datalist>
      {#each numbers as n, i (i)}
        {@const err = numErr(n.number)}
        <div class="num-row">
          <input class="input lbl" bind:value={n.label} list="ct-labels" placeholder={t('common.label')} aria-label={t('common.label')} />
          <div class="num-col">
            <input class="input mono" bind:value={n.number} inputmode="tel" placeholder="+49 30 1234567" aria-label={t('common.number')} aria-invalid={!!err} onblur={() => n.number && (n.number = formatNumber(n.number))} />
            {#if err}<div class="error-text">{err}</div>{/if}
          </div>
          <button type="button" class="btn ghost icon" disabled={numbers.length === 1} onclick={() => (numbers = numbers.filter((_, j) => j !== i))} aria-label={t('common.remove')}><Trash2 size={16} /></button>
        </div>
      {/each}
      <button type="button" class="btn ghost sm" onclick={() => (numbers = [...numbers, { label: '', number: '' }])}><Plus size={14} /> {t('pb.addNumber')}</button>
      {#if errors.fax_numbers}<div class="error-text">{errors.fax_numbers}</div>{/if}
    </fieldset>

    <div class="grid-2">
      <div>
        <label class="label" for="ct-phone">{t('pb.phone')} <span class="opt">{t('common.optional')}</span></label>
        <input id="ct-phone" class="input" bind:value={phone} inputmode="tel" />
      </div>
      <div>
        <label class="label" for="ct-email">{t('common.email')} <span class="opt">{t('common.optional')}</span></label>
        <input id="ct-email" class="input" type="email" bind:value={email} aria-invalid={!!errors.email} />
        {#if errors.email}<div class="error-text">{errors.email}</div>{/if}
      </div>
    </div>
    <div>
      <label class="label" for="ct-notes">{t('pb.notes')} <span class="opt">{t('common.optional')}</span></label>
      <textarea id="ct-notes" class="textarea" rows="2" bind:value={notes}></textarea>
    </div>
    <Switch bind:checked={favorite} label={t('pb.favorite')} description={t('pb.favoriteHint')} />
  </form>
  {#snippet footer()}
    {#if editing}
      <button class="btn ghost danger-text del" onclick={del}><Trash2 size={16} /> {t('common.delete')}</button>
    {/if}
    <button class="btn" onclick={() => (open = false)} disabled={saving}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="contact-form" disabled={saving}>
      {#if favorite}<Star size={15} />{/if}
      {saving ? t('common.saving') : editing ? t('common.save') : t('pb.create')}
    </button>
  {/snippet}
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }
  fieldset {
    border: 0;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    align-items: flex-start;
  }
  .num-row {
    display: grid;
    grid-template-columns: 130px minmax(0, 1fr) auto;
    gap: var(--sp-2);
    width: 100%;
    align-items: start;
  }
  .opt {
    font-weight: 400;
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .del {
    margin-right: auto;
  }
  @media (max-width: 480px) {
    .num-row {
      grid-template-columns: 96px minmax(0, 1fr) auto;
    }
  }
</style>
