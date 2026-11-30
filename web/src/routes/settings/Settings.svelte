<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import {
    SlidersHorizontal,
    Send,
    Inbox,
    Phone,
    Forward,
    Bell,
    Shield,
    Users,
    UserRound,
    Ticket,
    Server,
  } from '@lucide/svelte';
  import { app } from '../../lib/stores/app.svelte';
  import { t, type MessageKey } from '../../lib/i18n/index.svelte';
  import { beforeNavigate, navigate } from '../../lib/router.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import { sd } from './draft.svelte';
  import SaveBar from './SaveBar.svelte';
  import GeneralSection from './GeneralSection.svelte';
  import SendingSection from './SendingSection.svelte';
  import ReceivingSection from './ReceivingSection.svelte';
  import LinesSection from './LinesSection.svelte';
  import ForwardingSection from './ForwardingSection.svelte';
  import NotificationsSection from './NotificationsSection.svelte';
  import SecuritySection from './SecuritySection.svelte';
  import UsersSection from './UsersSection.svelte';
  import ProfileSection from './ProfileSection.svelte';
  import TokensSection from './TokensSection.svelte';
  import SystemSection from './SystemSection.svelte';

  let { section }: { section?: string } = $props();

  type Item = { id: string; label: MessageKey; desc: MessageKey; icon: typeof Send; admin: boolean };
  const all: Item[] = [
    { id: 'general', label: 'set.nav.general', desc: 'set.nav.generalDesc', icon: SlidersHorizontal, admin: true },
    { id: 'sending', label: 'set.nav.sending', desc: 'set.nav.sendingDesc', icon: Send, admin: true },
    { id: 'receiving', label: 'set.nav.receiving', desc: 'set.nav.receivingDesc', icon: Inbox, admin: true },
    { id: 'lines', label: 'set.nav.lines', desc: 'set.nav.linesDesc', icon: Phone, admin: true },
    { id: 'forwarding', label: 'set.nav.forwarding', desc: 'set.nav.forwardingDesc', icon: Forward, admin: true },
    { id: 'notifications', label: 'set.nav.notifications', desc: 'set.nav.notificationsDesc', icon: Bell, admin: false },
    { id: 'security', label: 'set.nav.security', desc: 'set.nav.securityDesc', icon: Shield, admin: true },
    { id: 'users', label: 'set.nav.users', desc: 'set.nav.usersDesc', icon: Users, admin: true },
    { id: 'profile', label: 'set.nav.profile', desc: 'set.nav.profileDesc', icon: UserRound, admin: false },
    { id: 'tokens', label: 'set.nav.tokens', desc: 'set.nav.tokensDesc', icon: Ticket, admin: false },
    { id: 'system', label: 'set.nav.system', desc: 'set.nav.systemDesc', icon: Server, admin: true },
  ];

  const items = $derived(
    all.filter((i) => {
      if (i.admin && !app.isAdmin) return false;
      // Without login there is no personal profile.
      if (i.id === 'profile' && !app.user) return false;
      return true;
    }),
  );
  const current = $derived(items.find((i) => i.id === section) ?? items[0]);
  const needsDraft = $derived(app.isAdmin && !['profile', 'tokens', 'users', 'system'].includes(current?.id ?? ''));

  // Keep the shared draft in sync with server settings.
  $effect(() => {
    const s = app.settings;
    if (!s) return;
    untrack(() => {
      if (!sd.draft || !sd.dirty) sd.reset();
    });
  });

  onMount(() => {
    const offNav = beforeNavigate(async (to) => {
      if (!sd.dirty || to.startsWith('/settings')) return true;
      const leave = await confirm({
        title: t('common.unsavedChanges'),
        message: t('common.unsavedLeave'),
        confirmLabel: t('common.leave'),
        cancelLabel: t('common.stay'),
        danger: true,
      });
      if (leave) sd.reset();
      return leave;
    });
    const onUnload = (e: BeforeUnloadEvent) => {
      if (sd.dirty) {
        e.preventDefault();
        e.returnValue = '';
      }
    };
    window.addEventListener('beforeunload', onUnload);
    return () => {
      offNav();
      window.removeEventListener('beforeunload', onUnload);
    };
  });

  // Scroll to an anchor like #password after render.
  $effect(() => {
    void current?.id;
    if (location.hash) {
      const id = location.hash.slice(1);
      setTimeout(() => document.getElementById(id)?.scrollIntoView({ behavior: 'smooth', block: 'start' }), 80);
    }
  });
</script>

<div class="page wide settings">
  <div class="page-head">
    <div>
      <h1>{t('nav.settings')}</h1>
      {#if current}<div class="sub">{t(current.desc)}</div>{/if}
    </div>
  </div>

  <div class="layout">
    <nav class="subnav" aria-label={t('nav.settings')}>
      <ul>
        {#each items as item (item.id)}
          {@const Icon = item.icon}
          <li>
            <a href="/settings/{item.id}" aria-current={current?.id === item.id ? 'page' : undefined}>
              <Icon size={17} />
              <span>{t(item.label)}</span>
            </a>
          </li>
        {/each}
      </ul>
    </nav>
    <select
      class="select mobile-nav"
      aria-label={t('nav.settings')}
      value={current?.id}
      onchange={(e) => navigate(`/settings/${(e.currentTarget as HTMLSelectElement).value}`)}
    >
      {#each items as item (item.id)}
        <option value={item.id}>{t(item.label)}</option>
      {/each}
    </select>

    <div class="body">
      {#if !sd.draft && needsDraft}
        <div class="card card-pad">
          <div class="skeleton" style="height:20px;width:40%;margin-bottom:16px"></div>
          <div class="skeleton" style="height:38px;margin-bottom:12px"></div>
          <div class="skeleton" style="height:38px;margin-bottom:12px"></div>
          <div class="skeleton" style="height:38px;width:60%"></div>
        </div>
      {:else if current?.id === 'general'}
        <GeneralSection />
      {:else if current?.id === 'sending'}
        <SendingSection />
      {:else if current?.id === 'receiving'}
        <ReceivingSection />
      {:else if current?.id === 'lines'}
        <LinesSection />
      {:else if current?.id === 'forwarding'}
        <ForwardingSection />
      {:else if current?.id === 'notifications'}
        <NotificationsSection />
      {:else if current?.id === 'security'}
        <SecuritySection />
      {:else if current?.id === 'users'}
        <UsersSection />
      {:else if current?.id === 'profile'}
        <ProfileSection />
      {:else if current?.id === 'tokens'}
        <TokensSection />
      {:else if current?.id === 'system'}
        <SystemSection />
      {/if}
      <SaveBar />
    </div>
  </div>
</div>

<style>
  .settings {
    max-width: 1320px;
  }
  .layout {
    display: grid;
    grid-template-columns: 220px minmax(0, 1fr);
    gap: var(--sp-6);
    align-items: start;
  }
  .subnav {
    position: sticky;
    top: calc(var(--topbar-h) + var(--sp-4));
  }
  .subnav ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .subnav a {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    height: 38px;
    padding: 0 var(--sp-3);
    border-radius: var(--r-md);
    color: var(--text-2);
    font-weight: 540;
    font-size: var(--fs-md);
    text-decoration: none;
  }
  .subnav a:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .subnav a[aria-current='page'] {
    background: var(--bg-elev);
    color: var(--text);
    box-shadow: var(--shadow-sm);
    border: 1px solid var(--border);
  }
  .subnav a[aria-current='page'] :global(svg) {
    color: var(--accent);
  }
  .mobile-nav {
    display: none;
  }
  .body {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
  }
  @media (max-width: 860px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--sp-4);
    }
    .subnav {
      display: none;
    }
    .mobile-nav {
      display: block;
    }
  }
</style>
