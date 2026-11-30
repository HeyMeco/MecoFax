<script lang="ts">
  import {
    LayoutDashboard,
    Inbox as InboxIcon,
    Send,
    History,
    BookUser,
    Settings as SettingsIcon,
    Menu as MenuIcon,
    PenLine,
    X,
    WifiOff,
  } from '@lucide/svelte';
  import { router, match, navigate } from '../lib/router.svelte';
  import { t } from '../lib/i18n/index.svelte';
  import { live } from '../lib/stores/live.svelte';
  import { app } from '../lib/stores/app.svelte';
  import Logo from '../lib/ui/Logo.svelte';
  import GlobalSearch from '../lib/shell/GlobalSearch.svelte';
  import RegistrationIndicator from '../lib/shell/RegistrationIndicator.svelte';
  import ActiveTransfers from '../lib/shell/ActiveTransfers.svelte';
  import UserMenu from '../lib/shell/UserMenu.svelte';
  import ShortcutsDialog from '../lib/shell/ShortcutsDialog.svelte';
  import Dashboard from './Dashboard.svelte';
  import Inbox from './inbox/Inbox.svelte';
  import Compose from './compose/Compose.svelte';
  import Outbox from './outbox/Outbox.svelte';
  import Journal from './Journal.svelte';
  import Phonebook from './phonebook/Phonebook.svelte';
  import Settings from './settings/Settings.svelte';
  import NotFound from './NotFound.svelte';
  import { isTypingTarget } from '../lib/util/keys';

  let { ready }: { ready: boolean } = $props();

  let drawer = $state(false);
  let shortcutsOpen = $state(false);
  let search: GlobalSearch | undefined = $state();

  const nav = $derived([
    { href: '/', label: t('nav.dashboard'), icon: LayoutDashboard, exact: true, badge: 0 },
    { href: '/inbox', label: t('nav.inbox'), icon: InboxIcon, badge: live.counts.unread },
    { href: '/outbox', label: t('nav.outbox'), icon: Send, badge: live.counts.queued + live.counts.active },
    { href: '/journal', label: t('nav.journal'), icon: History, badge: 0 },
    { href: '/phonebook', label: t('nav.phonebook'), icon: BookUser, badge: 0 },
    { href: '/settings', label: t('nav.settings'), icon: SettingsIcon, badge: 0 },
  ]);

  function isActive(href: string, exact = false) {
    if (exact) return router.path === href;
    return router.path === href || router.path.startsWith(href + '/');
  }

  const route = $derived.by(() => {
    const p = router.path;
    let m: Record<string, string> | null;
    if (p === '/') return { c: 'dashboard' as const, params: {} };
    if ((m = match('/inbox/:id?', p))) return { c: 'inbox' as const, params: m };
    if ((m = match('/send/:id?', p))) return { c: 'compose' as const, params: m };
    if ((m = match('/outbox/:id?', p))) return { c: 'outbox' as const, params: m };
    if ((m = match('/journal', p))) return { c: 'journal' as const, params: m };
    if ((m = match('/phonebook', p))) return { c: 'phonebook' as const, params: m };
    if ((m = match('/settings/:section?', p))) return { c: 'settings' as const, params: m };
    return { c: 'notfound' as const, params: {} };
  });

  $effect(() => {
    void router.path;
    drawer = false;
  });

  // Document title with unread count.
  $effect(() => {
    const unread = live.counts.unread;
    document.title = unread > 0 ? `(${unread}) MecoFax` : 'MecoFax';
  });

  let gPressed = 0;
  function onKey(e: KeyboardEvent) {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || isTypingTarget(e.target)) return;
    if (document.querySelector('dialog[open]')) return;
    if (e.key === '/') {
      e.preventDefault();
      search?.focus();
    } else if (e.key === 'c' && route.c !== 'compose') {
      e.preventDefault();
      navigate('/send');
    } else if (e.key === '?') {
      e.preventDefault();
      shortcutsOpen = true;
    } else if (e.key === 'g') {
      gPressed = Date.now();
    } else if (Date.now() - gPressed < 1200) {
      const map: Record<string, string> = { d: '/', i: '/inbox', o: '/outbox', j: '/journal', p: '/phonebook', s: '/settings' };
      if (map[e.key]) {
        e.preventDefault();
        navigate(map[e.key]);
      }
      gPressed = 0;
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<a class="skip" href="#main">{t('a11y.skipToContent')}</a>

<div class="shell" class:drawer-open={drawer}>
  <aside class="sidebar" aria-label={t('a11y.mainNav')}>
    <div class="brand">
      <a href="/" class="brand-link" aria-label="MecoFax"><Logo size={30} withText /></a>
      <button class="btn ghost icon close-drawer" aria-label={t('common.close')} onclick={() => (drawer = false)}><X size={18} /></button>
    </div>
    <div class="compose-wrap">
      <a href="/send" class="btn primary lg block compose" class:current={route.c === 'compose'}>
        <PenLine size={18} />
        {t('nav.send')}
      </a>
    </div>
    <nav>
      <ul>
        {#each nav as item (item.href)}
          {@const Icon = item.icon}
          <li>
            <a href={item.href} class="nav-item" aria-current={isActive(item.href, item.exact) ? 'page' : undefined}>
              <Icon size={18} />
              <span class="lbl">{item.label}</span>
              {#if item.badge > 0}
                <span class="count" aria-label={t('nav.badge', { n: item.badge })}>{item.badge > 99 ? '99+' : item.badge}</span>
              {/if}
            </a>
          </li>
        {/each}
      </ul>
    </nav>
    <div class="side-foot">
      <button class="linkish" onclick={() => (shortcutsOpen = true)}><kbd>?</kbd> {t('shortcuts.title')}</button>
      <span class="muted ver">v{app.auth?.version}</span>
    </div>
  </aside>
  <button class="scrim" aria-label={t('common.close')} tabindex="-1" onclick={() => (drawer = false)}></button>

  <div class="main-col">
    <header class="topbar">
      <button class="btn ghost icon hamburger" aria-label={t('a11y.openNav')} onclick={() => (drawer = true)}><MenuIcon size={20} /></button>
      <a href="/" class="mobile-logo" aria-label="MecoFax"><Logo size={28} /></a>
      <GlobalSearch bind:this={search} />
      <div class="top-actions">
        <ActiveTransfers />
        <RegistrationIndicator />
        <UserMenu onshortcuts={() => (shortcutsOpen = true)} />
      </div>
    </header>

    {#if live.status === 'offline'}
      <div class="conn-banner" role="status">
        <WifiOff size={16} />
        {t('conn.lost')}
      </div>
    {/if}

    <main id="main" tabindex="-1">
      {#if !ready}
        <div class="page">
          <div class="skeleton" style="height:32px;width:240px;margin-bottom:24px"></div>
          <div class="skeleton" style="height:120px;margin-bottom:16px"></div>
          <div class="skeleton" style="height:320px"></div>
        </div>
      {:else if route.c === 'dashboard'}
        <Dashboard />
      {:else if route.c === 'inbox'}
        <Inbox id={route.params.id} />
      {:else if route.c === 'compose'}
        <Compose draftId={route.params.id} />
      {:else if route.c === 'outbox'}
        <Outbox />
      {:else if route.c === 'journal'}
        <Journal />
      {:else if route.c === 'phonebook'}
        <Phonebook />
      {:else if route.c === 'settings'}
        <Settings section={route.params.section} />
      {:else}
        <NotFound />
      {/if}
    </main>
  </div>
</div>

<a href="/send" class="fab btn primary" aria-label={t('nav.send')} class:hidden={route.c === 'compose'}><PenLine size={22} /></a>

<ShortcutsDialog bind:open={shortcutsOpen} />

<style>
  .skip {
    position: absolute;
    left: -9999px;
    top: 8px;
    z-index: 2000;
    background: var(--bg-elev);
    padding: 8px 12px;
    border-radius: var(--r-md);
    box-shadow: var(--shadow-md);
  }
  .skip:focus {
    left: 8px;
  }
  .shell {
    display: grid;
    grid-template-columns: var(--sidebar-w) minmax(0, 1fr);
    min-height: 100vh;
  }
  .sidebar {
    position: sticky;
    top: 0;
    height: 100vh;
    display: flex;
    flex-direction: column;
    background: var(--bg-elev);
    border-right: 1px solid var(--border);
    padding: var(--sp-3) var(--sp-3) var(--sp-3);
    z-index: 50;
  }
  .brand {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 44px;
    padding: 0 var(--sp-2);
    margin-bottom: var(--sp-3);
  }
  .brand-link {
    color: var(--text);
    text-decoration: none !important;
  }
  .close-drawer {
    display: none;
  }
  .compose-wrap {
    padding: 0 var(--sp-1) var(--sp-4);
  }
  .compose {
    box-shadow: 0 1px 2px rgb(0 0 0 / 0.08), 0 4px 12px color-mix(in srgb, var(--accent) 30%, transparent);
  }
  nav ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .nav-item {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    height: 40px;
    padding: 0 var(--sp-3);
    border-radius: var(--r-md);
    color: var(--text-2);
    font-weight: 550;
    font-size: var(--fs-base);
    text-decoration: none !important;
    transition: background var(--dur-fast);
  }
  .nav-item:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .nav-item[aria-current='page'] {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .nav-item[aria-current='page'] :global(svg) {
    color: var(--accent);
  }
  .lbl {
    flex: 1;
  }
  .count {
    min-width: 22px;
    height: 20px;
    padding: 0 6px;
    border-radius: var(--r-full);
    background: var(--accent);
    color: #fff;
    font-size: var(--fs-xs);
    font-weight: 700;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-variant-numeric: tabular-nums;
  }
  .side-foot {
    margin-top: auto;
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--sp-2);
    font-size: var(--fs-xs);
  }
  .linkish {
    white-space: nowrap;
    background: none;
    border: 0;
    color: var(--text-3);
    font: inherit;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px;
    border-radius: var(--r-sm);
  }
  .linkish:hover {
    color: var(--text);
  }
  .ver {
    font-size: var(--fs-xs);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .scrim {
    display: none;
  }
  .main-col {
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .topbar {
    position: sticky;
    top: 0;
    z-index: 40;
    height: var(--topbar-h);
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 0 var(--sp-6);
    background: color-mix(in srgb, var(--bg) 85%, transparent);
    backdrop-filter: saturate(1.4) blur(10px);
    border-bottom: 1px solid var(--border);
  }
  .hamburger,
  .mobile-logo {
    display: none;
  }
  .top-actions {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: var(--sp-1);
  }
  main {
    flex: 1;
    min-width: 0;
    outline: none;
    display: flex;
    flex-direction: column;
  }
  .conn-banner {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: var(--sp-2);
    padding: 8px var(--sp-4);
    background: var(--danger-soft);
    color: var(--danger-soft-text);
    font-size: var(--fs-md);
    font-weight: 550;
  }
  .fab {
    display: none;
  }

  @media (max-width: 1024px) {
    .shell {
      grid-template-columns: minmax(0, 1fr);
    }
    .sidebar {
      position: fixed;
      left: 0;
      top: 0;
      bottom: 0;
      width: min(300px, 84vw);
      transform: translateX(-102%);
      transition: transform var(--dur) var(--ease);
      box-shadow: var(--shadow-lg);
    }
    .drawer-open .sidebar {
      transform: none;
    }
    .drawer-open .scrim {
      display: block;
      position: fixed;
      inset: 0;
      background: var(--overlay);
      border: 0;
      z-index: 45;
    }
    .close-drawer,
    .hamburger {
      display: inline-flex;
    }
    .mobile-logo {
      display: inline-flex;
    }
    .topbar {
      padding: 0 var(--sp-3);
      gap: var(--sp-2);
    }
  }
  @media (max-width: 640px) {
    .fab {
      display: inline-flex;
      position: fixed;
      right: var(--sp-4);
      bottom: calc(var(--sp-4) + env(safe-area-inset-bottom));
      width: 56px;
      height: 56px;
      border-radius: 18px;
      z-index: 60;
      box-shadow: var(--shadow-lg);
    }
    .fab.hidden {
      display: none;
    }
  }
</style>
