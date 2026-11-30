<script lang="ts">
  import { onMount } from 'svelte';
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Modal from '../../lib/ui/Modal.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import { api } from '../../lib/api/client';
  import type { User } from '../../lib/api/types';
  import { app } from '../../lib/stores/app.svelte';
  import { t, fmtDate } from '../../lib/i18n/index.svelte';
  import { errorText, fieldErrors } from '../../lib/domain';
  import { toast } from '../../lib/stores/toast.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import { Plus, Pencil, Trash2, ShieldCheck } from '@lucide/svelte';

  let users = $state<User[]>([]);
  let loading = $state(true);
  let open = $state(false);
  let editing = $state<User | null>(null);
  let form = $state({ username: '', display_name: '', email: '', role: 'user' as 'admin' | 'user', password: '' });
  let errors = $state<Record<string, string>>({});
  let saving = $state(false);

  async function load() {
    try {
      users = (await api.list<User>('/users')).items;
    } catch (e) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    } finally {
      loading = false;
    }
  }
  onMount(load);

  function openDlg(u: User | null) {
    editing = u;
    form = { username: u?.username ?? '', display_name: u?.display_name ?? '', email: u?.email ?? '', role: u?.role ?? 'user', password: '' };
    errors = {};
    open = true;
  }

  async function save() {
    const e: Record<string, string> = {};
    if (!form.username.trim()) e.username = t('field.required');
    else if (!/^[a-zA-Z0-9._-]{2,40}$/.test(form.username.trim())) e.username = t('set.users.usernameInvalid');
    if (!editing && form.password.length < 8) e.password = t('set.pw.tooShort');
    if (editing && form.password && form.password.length < 8) e.password = t('set.pw.tooShort');
    if (form.email && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(form.email)) e.email = t('field.invalid_email');
    errors = e;
    if (Object.keys(e).length) return;
    saving = true;
    const body: Record<string, unknown> = {
      username: form.username.trim(),
      display_name: form.display_name.trim() || null,
      email: form.email.trim() || null,
      role: form.role,
    };
    if (form.password) body.password = form.password;
    try {
      if (editing) await api.put<User>(`/users/${editing.id}`, body);
      else await api.post<User>('/users', body);
      toast({ kind: 'success', title: editing ? t('set.users.updated') : t('set.users.createdToast') });
      open = false;
      await load();
    } catch (err) {
      errors = fieldErrors(err);
      toast({ kind: 'error', title: t('set.saveFailed'), message: errorText(err) });
    } finally {
      saving = false;
    }
  }

  async function remove(u: User) {
    if (!(await confirm({ title: t('set.users.deleteTitle', { name: u.username }), message: t('set.users.deleteMsg'), confirmLabel: t('common.delete'), danger: true }))) return;
    try {
      await api.del(`/users/${u.id}`);
      users = users.filter((x) => x.id !== u.id);
    } catch (e) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(e) });
    }
  }
</script>

<Section title={t('set.users.title')} description={t('set.users.desc')}>
  {#snippet actions()}
    <button class="btn primary sm" onclick={() => openDlg(null)}><Plus size={15} /> {t('set.users.add')}</button>
  {/snippet}
  {#if !app.auth?.require_login}
    <div class="note small">{t('set.users.loginOffNote')} <a href="/settings/security">{t('set.nav.security')}</a></div>
  {/if}
  {#if loading}
    <div class="skeleton" style="height:160px"></div>
  {:else}
    <div class="table-wrap card flat">
      <table class="table">
        <thead>
          <tr>
            <th>{t('set.users.user')}</th>
            <th>{t('common.email')}</th>
            <th>{t('set.users.role')}</th>
            <th>{t('set.users.created')}</th>
            <th><span class="sr-only">{t('common.actions')}</span></th>
          </tr>
        </thead>
        <tbody>
          {#each users as u (u.id)}
            <tr>
              <td>
                <div class="who">
                  <span class="av" aria-hidden="true">{(u.display_name || u.username).slice(0, 1).toUpperCase()}</span>
                  <div>
                    <div class="nm">{u.display_name || u.username}{#if app.user?.id === u.id}<span class="badge accent you">{t('set.users.you')}</span>{/if}</div>
                    <div class="muted small mono">@{u.username}</div>
                  </div>
                </div>
              </td>
              <td class="small">{u.email || '—'}</td>
              <td>
                {#if u.role === 'admin'}<span class="badge accent"><ShieldCheck size={12} /> {t('user.role.admin')}</span>{:else}<span class="badge">{t('user.role.user')}</span>{/if}
              </td>
              <td class="small muted nowrap">{fmtDate(u.created_at)}</td>
              <td class="acts">
                <button class="btn ghost icon sm" aria-label={t('common.edit')} title={t('common.edit')} onclick={() => openDlg(u)}><Pencil size={15} /></button>
                <button class="btn ghost icon sm danger-text" aria-label={t('common.delete')} title={t('common.delete')} onclick={() => remove(u)} disabled={app.user?.id === u.id}><Trash2 size={15} /></button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</Section>

<Modal bind:open size="md" title={editing ? t('set.users.editTitle') : t('set.users.addTitle')} persistent={saving}>
  <form class="stack" onsubmit={(e) => { e.preventDefault(); save(); }}>
    <div class="grid-2">
      <Field label={t('set.users.username')} for="u-name" error={errors.username}>
        <input id="u-name" class="input mono" bind:value={form.username} autocomplete="off" />
      </Field>
      <Field label={t('set.users.displayName')} for="u-dn" optional error={errors.display_name}>
        <input id="u-dn" class="input" bind:value={form.display_name} />
      </Field>
    </div>
    <Field label={t('common.email')} for="u-mail" optional error={errors.email}>
      <input id="u-mail" type="email" class="input" bind:value={form.email} />
    </Field>
    <Field label={t('set.users.role')} help={form.role === 'admin' ? t('set.users.roleAdminDesc') : t('set.users.roleUserDesc')}>
      <Segmented
        bind:value={form.role}
        label={t('set.users.role')}
        options={[
          { value: 'user' as const, label: t('user.role.user') },
          { value: 'admin' as const, label: t('user.role.admin') },
        ]}
      />
    </Field>
    <Field label={t('set.users.password')} for="u-pw" error={errors.password} help={editing ? t('set.users.passwordKeep') : t('set.pw.minHint')}>
      <input id="u-pw" type="password" class="input" bind:value={form.password} autocomplete="new-password" />
    </Field>
    <button type="submit" hidden aria-hidden="true"></button>
  </form>
  {#snippet footer()}
    <button class="btn" onclick={() => (open = false)} disabled={saving}>{t('common.cancel')}</button>
    <button class="btn primary" onclick={save} disabled={saving}>{saving ? t('common.saving') : editing ? t('common.save') : t('common.create')}</button>
  {/snippet}
</Modal>

<style>
  .flat {
    box-shadow: none;
  }
  .who {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
  }
  .av {
    width: 32px;
    height: 32px;
    border-radius: 50%;
    background: var(--bg-sunken);
    color: var(--text-2);
    display: grid;
    place-items: center;
    font-weight: 700;
    font-size: var(--fs-sm);
    flex-shrink: 0;
  }
  .nm {
    font-weight: 560;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .you {
    height: 18px;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .acts {
    text-align: right;
    white-space: nowrap;
  }
  .note {
    padding: var(--sp-3);
    border-radius: var(--r-md);
    background: var(--info-soft);
    color: var(--info-soft-text);
  }
</style>
