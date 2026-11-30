<script lang="ts">
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import { api } from '../../lib/api/client';
  import type { Lang, User } from '../../lib/api/types';
  import { app } from '../../lib/stores/app.svelte';
  import { t, setLang, i18n } from '../../lib/i18n/index.svelte';
  import { errorText, fieldErrors } from '../../lib/domain';
  import { toast } from '../../lib/stores/toast.svelte';

  let displayName = $state(app.user?.display_name ?? '');
  let email = $state(app.user?.email ?? '');
  let lang = $state<Lang>(app.user?.language ?? i18n.lang);
  let saving = $state(false);
  let pErrors = $state<Record<string, string>>({});

  const dirty = $derived(
    displayName !== (app.user?.display_name ?? '') || email !== (app.user?.email ?? '') || lang !== (app.user?.language ?? i18n.lang),
  );

  async function saveProfile() {
    const e: Record<string, string> = {};
    if (email && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) e.email = t('field.invalid_email');
    pErrors = e;
    if (Object.keys(e).length) return;
    saving = true;
    try {
      const u = await api.put<User>('/auth/me', { display_name: displayName.trim() || null, email: email.trim() || null, language: lang });
      if (app.auth) app.auth = { ...app.auth, user: u };
      setLang(lang);
      toast({ kind: 'success', title: t('set.profile.saved') });
    } catch (err) {
      pErrors = fieldErrors(err);
      toast({ kind: 'error', title: t('set.saveFailed'), message: errorText(err) });
    } finally {
      saving = false;
    }
  }

  // ---- password ----
  let cur = $state('');
  let next = $state('');
  let confirmPw = $state('');
  let pwErrors = $state<Record<string, string>>({});
  let pwSaving = $state(false);

  const strength = $derived.by(() => {
    const p = next;
    if (!p) return 0;
    let s = 0;
    if (p.length >= 8) s++;
    if (p.length >= 12) s++;
    if (/[A-Z]/.test(p) && /[a-z]/.test(p)) s++;
    if (/\d/.test(p)) s++;
    if (/[^A-Za-z0-9]/.test(p)) s++;
    return Math.min(4, Math.max(1, s - (p.length < 8 ? 1 : 0)));
  });
  const strengthLabel = $derived(
    [t('set.pw.weak'), t('set.pw.weak'), t('set.pw.fair'), t('set.pw.good'), t('set.pw.strong')][strength],
  );

  async function changePw() {
    const e: Record<string, string> = {};
    if (!cur) e.current_password = t('field.required');
    if (next.length < 8) e.new_password = t('set.pw.tooShort');
    if (next !== confirmPw) e.confirm = t('set.pw.mismatch');
    pwErrors = e;
    if (Object.keys(e).length) return;
    pwSaving = true;
    try {
      await api.post('/auth/me/password', { current_password: cur, new_password: next });
      cur = next = confirmPw = '';
      toast({ kind: 'success', title: t('set.pw.changed') });
    } catch (err) {
      const fe = fieldErrors(err);
      if (fe.current_password) fe.current_password = t('set.pw.currentWrong');
      pwErrors = fe;
      if (!Object.keys(fe).length) toast({ kind: 'error', title: t('common.error'), message: errorText(err) });
    } finally {
      pwSaving = false;
    }
  }
</script>

<Section title={t('set.profile.title')} description={t('set.profile.desc')}>
  <div class="grid-2">
    <Field label={t('set.users.username')}>
      <input class="input mono" value={app.user?.username ?? ''} readonly aria-readonly="true" />
    </Field>
    <Field label={t('set.users.displayName')} for="p-dn" optional>
      <input id="p-dn" class="input" bind:value={displayName} />
    </Field>
    <Field label={t('common.email')} for="p-mail" optional error={pErrors.email} help={t('set.profile.emailHelp')}>
      <input id="p-mail" type="email" class="input" bind:value={email} />
    </Field>
    <Field label={t('user.language')}>
      <Segmented
        bind:value={lang}
        label={t('user.language')}
        options={[
          { value: 'de' as Lang, label: 'Deutsch' },
          { value: 'en' as Lang, label: 'English' },
        ]}
      />
    </Field>
  </div>
  <div class="row end">
    <button class="btn primary" onclick={saveProfile} disabled={!dirty || saving}>{saving ? t('common.saving') : t('common.save')}</button>
  </div>
</Section>

<Section id="password" title={t('user.password')} description={t('set.pw.desc')}>
  <form class="stack" onsubmit={(e) => { e.preventDefault(); changePw(); }}>
    <input type="text" autocomplete="username" value={app.user?.username ?? ''} hidden readonly />
    <div class="grid-2">
      <Field label={t('set.pw.current')} for="pw-cur" error={pwErrors.current_password}>
        <input id="pw-cur" type="password" class="input" bind:value={cur} autocomplete="current-password" />
      </Field>
      <div></div>
      <Field label={t('set.pw.new')} for="pw-new" error={pwErrors.new_password} help={t('set.pw.minHint')}>
        <input id="pw-new" type="password" class="input" bind:value={next} autocomplete="new-password" />
        {#if next}
          <div class="meter" aria-label={strengthLabel}>
            {#each [1, 2, 3, 4] as i (i)}<span class:on={strength >= i} class="s{strength}"></span>{/each}
            <span class="sl small">{strengthLabel}</span>
          </div>
        {/if}
      </Field>
      <Field label={t('set.pw.confirm')} for="pw-conf" error={pwErrors.confirm}>
        <input id="pw-conf" type="password" class="input" bind:value={confirmPw} autocomplete="new-password" />
      </Field>
    </div>
    <div class="row end">
      <button type="submit" class="btn primary" disabled={pwSaving || !cur || !next}>{pwSaving ? t('common.saving') : t('set.pw.change')}</button>
    </div>
  </form>
</Section>

<style>
  .end {
    justify-content: flex-end;
  }
  .meter {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-top: 8px;
  }
  .meter span:not(.sl) {
    flex: 1;
    height: 4px;
    border-radius: 2px;
    background: var(--bg-sunken);
  }
  .meter span.on.s1 {
    background: var(--danger);
  }
  .meter span.on.s2 {
    background: var(--warning);
  }
  .meter span.on.s3 {
    background: var(--dot-ok);
  }
  .meter span.on.s4 {
    background: var(--success);
  }
  .sl {
    margin-left: 8px;
    color: var(--text-3);
    min-width: 60px;
  }
  .small {
    font-size: var(--fs-sm);
  }
  @media (max-width: 640px) {
    .grid-2 > div:empty {
      display: none;
    }
  }
</style>
