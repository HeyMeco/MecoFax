<script lang="ts">
  import Logo from '../lib/ui/Logo.svelte';
  import { api, ApiError } from '../lib/api/client';
  import type { User } from '../lib/api/types';
  import { app, loadAuth } from '../lib/stores/app.svelte';
  import { t, i18n, setLang } from '../lib/i18n/index.svelte';
  import { errorText } from '../lib/domain';
  import { Eye, EyeOff, LogIn } from '@lucide/svelte';

  let username = $state('');
  let password = $state('');
  let remember = $state(true);
  let show = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!username.trim() || !password) {
      error = t('login.fillBoth');
      return;
    }
    busy = true;
    error = null;
    try {
      await api.post<User>('/auth/login', { username: username.trim(), password, remember });
      app.sessionExpired = false;
      await loadAuth();
    } catch (err) {
      const secs = err instanceof ApiError ? Number(err.details?.retry_after_secs) : NaN;
      error = err instanceof ApiError && err.code === 'too_many_attempts' && secs > 0 ? t('login.retryAfter', { n: Math.ceil(secs) }) : errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<div class="wrap">
  <div class="lang">
    <button class="btn ghost sm" aria-pressed={i18n.lang === 'de'} onclick={() => setLang('de')}>Deutsch</button>
    <button class="btn ghost sm" aria-pressed={i18n.lang === 'en'} onclick={() => setLang('en')}>English</button>
  </div>
  <form class="card login" onsubmit={submit} novalidate>
    <div class="brand"><Logo size={44} /></div>
    <h1>{t('login.title')}</h1>
    <p class="muted sub">{app.sessionExpired ? t('login.expired') : t('login.subtitle')}</p>

    {#if error}<div class="alert" role="alert">{error}</div>{/if}

    <label class="label" for="lg-user">{t('login.username')}</label>
    <!-- svelte-ignore a11y_autofocus -->
    <input id="lg-user" class="input" bind:value={username} autocomplete="username" autofocus autocapitalize="none" spellcheck="false" />

    <label class="label pw-label" for="lg-pass">{t('login.password')}</label>
    <div class="pw">
      <input id="lg-pass" class="input" type={show ? 'text' : 'password'} bind:value={password} autocomplete="current-password" />
      <button type="button" class="btn ghost icon sm eye" aria-label={show ? t('login.hide') : t('login.show')} onclick={() => (show = !show)}>
        {#if show}<EyeOff size={16} />{:else}<Eye size={16} />{/if}
      </button>
    </div>

    <label class="remember">
      <input type="checkbox" bind:checked={remember} />
      <span>{t('login.remember')}</span>
    </label>

    <button class="btn primary lg block" type="submit" disabled={busy}>
      <LogIn size={18} />
      {busy ? t('login.signingIn') : t('login.submit')}
    </button>
  </form>
  <p class="muted foot">MecoFax {app.auth?.version ?? ''}</p>
</div>

<style>
  .wrap {
    min-height: 100vh;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: var(--sp-6) var(--sp-4);
    background:
      radial-gradient(1200px 500px at 50% -10%, color-mix(in srgb, var(--accent) 10%, transparent), transparent 70%),
      var(--bg);
  }
  .lang {
    position: absolute;
    top: var(--sp-4);
    right: var(--sp-4);
    display: flex;
    gap: 4px;
  }
  .lang [aria-pressed='true'] {
    background: var(--bg-active);
  }
  .login {
    width: min(400px, 100%);
    padding: var(--sp-8);
    display: flex;
    flex-direction: column;
    box-shadow: var(--shadow-md);
  }
  .brand {
    margin-bottom: var(--sp-4);
  }
  h1 {
    font-size: var(--fs-2xl);
  }
  .sub {
    margin: 6px 0 var(--sp-6);
  }
  .pw-label {
    margin-top: var(--sp-4);
  }
  .pw {
    position: relative;
  }
  .pw .input {
    padding-right: 44px;
  }
  .eye {
    position: absolute;
    right: 4px;
    top: 4px;
  }
  .remember {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin: var(--sp-4) 0 var(--sp-6);
    font-size: var(--fs-md);
    cursor: pointer;
  }
  .alert {
    background: var(--danger-soft);
    color: var(--danger-soft-text);
    padding: var(--sp-3);
    border-radius: var(--r-md);
    font-size: var(--fs-md);
    margin-bottom: var(--sp-4);
  }
  .foot {
    margin-top: var(--sp-6);
    font-size: var(--fs-xs);
  }
  @media (max-width: 480px) {
    .login {
      padding: var(--sp-6);
    }
  }
</style>
