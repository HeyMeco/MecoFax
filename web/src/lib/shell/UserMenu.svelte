<script lang="ts">
  import Menu from '../ui/Menu.svelte';
  import { app, logout } from '../stores/app.svelte';
  import { prefs } from '../stores/prefs.svelte';
  import { i18n, setLang, t } from '../i18n/index.svelte';
  import { api } from '../api/client';
  import type { Lang, Theme, User } from '../api/types';
  import { navigate } from '../router.svelte';
  import { User as UserIcon, KeyRound, Ticket, LogOut, Sun, Moon, Monitor, Languages, Check, Keyboard } from '@lucide/svelte';

  let { onshortcuts }: { onshortcuts: () => void } = $props();

  const name = $derived(app.user?.display_name || app.user?.username || t('user.admin'));
  const initials = $derived(
    name
      .split(/\s+/)
      .map((p) => p[0])
      .join('')
      .slice(0, 2)
      .toUpperCase(),
  );

  async function chooseLang(l: Lang) {
    setLang(l);
    if (app.user) {
      try {
        const u = await api.put<User>('/auth/me', { language: l });
        if (app.auth) app.auth = { ...app.auth, user: u };
      } catch {
        /* keep local choice */
      }
    }
  }

  function chooseTheme(th: Theme) {
    prefs.theme = th;
  }

  const themes: { v: Theme; icon: typeof Sun; key: 'theme.light' | 'theme.dark' | 'theme.system' }[] = [
    { v: 'system', icon: Monitor, key: 'theme.system' },
    { v: 'light', icon: Sun, key: 'theme.light' },
    { v: 'dark', icon: Moon, key: 'theme.dark' },
  ];
</script>

<Menu label={t('user.menu')} buttonClass="avatar-btn" width="260px">
  {#snippet trigger()}
    <span class="avatar" aria-hidden="true">{initials}</span>
  {/snippet}
  {#snippet children(close)}
    <div class="who">
      <div class="nm">{name}</div>
      {#if app.user}
        <div class="muted small">@{app.user.username} · {app.user.role === 'admin' ? t('user.role.admin') : t('user.role.user')}</div>
      {:else}
        <div class="muted small">{t('user.noLogin')}</div>
      {/if}
    </div>
    <div class="menu-sep"></div>
    <div class="menu-label"><Languages size={12} /> {t('user.language')}</div>
    <div class="seg-row">
      {#each [{ v: 'de', l: 'Deutsch' }, { v: 'en', l: 'English' }] as o (o.v)}
        <button
          class="menu-item"
          role="menuitemradio"
          aria-checked={i18n.lang === o.v}
          onclick={() => chooseLang(o.v as Lang)}
        >
          <span class="chk">{#if i18n.lang === o.v}<Check size={14} />{/if}</span>{o.l}
        </button>
      {/each}
    </div>
    <div class="menu-label">{t('user.theme')}</div>
    <div class="theme-row">
      {#each themes as th (th.v)}
        {@const Icon = th.icon}
        <button
          class="theme-btn"
          role="menuitemradio"
          aria-checked={app.theme === th.v}
          onclick={() => chooseTheme(th.v)}
          title={t(th.key)}
        >
          <Icon size={16} />
          <span>{t(th.key)}</span>
        </button>
      {/each}
    </div>
    <div class="menu-sep"></div>
    {#if app.user}
      <button class="menu-item" role="menuitem" onclick={() => { close(); navigate('/settings/profile'); }}><UserIcon size={16} /> {t('user.profile')}</button>
      <button class="menu-item" role="menuitem" onclick={() => { close(); navigate('/settings/profile#password'); }}><KeyRound size={16} /> {t('user.password')}</button>
    {/if}
    <button class="menu-item" role="menuitem" onclick={() => { close(); navigate('/settings/tokens'); }}><Ticket size={16} /> {t('user.tokens')}</button>
    <button class="menu-item" role="menuitem" onclick={() => { close(); onshortcuts(); }}><Keyboard size={16} /> {t('shortcuts.title')}</button>
    {#if app.auth?.require_login && app.user}
      <div class="menu-sep"></div>
      <button class="menu-item" role="menuitem" onclick={() => { close(); logout(); }}><LogOut size={16} /> {t('user.logout')}</button>
    {/if}
  {/snippet}
</Menu>

<style>
  :global(.avatar-btn) {
    border: 0;
    background: none;
    padding: 2px;
    border-radius: 50%;
    cursor: pointer;
    margin-left: 4px;
  }
  .avatar {
    width: 34px;
    height: 34px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, var(--accent), #9f1239);
    color: #fff;
    font-weight: 700;
    font-size: var(--fs-sm);
    letter-spacing: 0.02em;
  }
  .who {
    padding: 8px 10px 6px;
  }
  .nm {
    font-weight: 650;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .menu-label {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .chk {
    width: 16px;
    display: inline-flex;
    color: var(--accent);
  }
  .theme-row {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 4px;
    padding: 2px 6px 6px;
  }
  .theme-btn {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 8px 4px;
    border-radius: var(--r-md);
    border: 1px solid var(--border);
    background: var(--bg-elev);
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  .theme-btn:hover {
    background: var(--bg-hover);
  }
  .theme-btn[aria-checked='true'] {
    border-color: var(--accent);
    color: var(--accent-soft-text);
    background: var(--accent-soft);
  }
</style>
