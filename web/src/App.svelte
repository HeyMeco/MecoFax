<script lang="ts">
  import { onMount } from 'svelte';
  import { app, loadAuth, loadSettings, loadNumbers } from './lib/stores/app.svelte';
  import { startLive, stopLive } from './lib/stores/live.svelte';
  import { installNotifier } from './lib/stores/notifier.svelte';
  import { t } from './lib/i18n/index.svelte';
  import Toaster from './lib/ui/Toaster.svelte';
  import ConfirmHost from './lib/ui/ConfirmHost.svelte';
  import Setup from './routes/Setup.svelte';
  import Login from './routes/Login.svelte';
  import Shell from './routes/Shell.svelte';
  import Logo from './lib/ui/Logo.svelte';
  import { router, navigate } from './lib/router.svelte';
  import { WifiOff } from '@lucide/svelte';

  let booting = $state(true);
  let settingsLoaded = $state(false);

  onMount(async () => {
    await loadAuth();
    booting = false;
  });

  // Theme
  $effect(() => {
    const th = app.theme;
    const root = document.documentElement;
    if (th === 'light' || th === 'dark') root.dataset.theme = th;
    else delete root.dataset.theme;
    try {
      localStorage.setItem('mecofax.theme', th);
    } catch {
      /* ignore */
    }
  });

  // Once the app is usable, load settings and start live updates.
  $effect(() => {
    if (app.canUseApp) {
      settingsLoaded = false;
      Promise.all([loadSettings(), loadNumbers()])
        .catch(() => {})
        .finally(() => (settingsLoaded = true));
      startLive();
      const off = installNotifier();
      return () => {
        off();
        stopLive();
      };
    }
  });

  // Keep URL sane for the special screens.
  $effect(() => {
    if (app.canUseApp && (router.path === '/login' || router.path === '/setup')) navigate('/', { replace: true, force: true });
  });
</script>

{#if booting}
  <div class="boot" aria-busy="true">
    <Logo size={44} />
  </div>
{:else if app.authError && !app.auth}
  <div class="boot">
    <div class="card card-pad offline">
      <WifiOff size={28} />
      <h2>{t('conn.unreachableTitle')}</h2>
      <p class="muted">{t('conn.unreachableText')}</p>
      <button class="btn primary" onclick={() => loadAuth()}>{t('common.retry')}</button>
    </div>
  </div>
{:else if app.needsSetup}
  <Setup />
{:else if app.needsLogin}
  <Login />
{:else if app.canUseApp}
  <Shell ready={settingsLoaded} />
{/if}

<Toaster />
<ConfirmHost />

<style>
  .boot {
    min-height: 100vh;
    display: grid;
    place-items: center;
    padding: var(--sp-4);
  }
  .boot :global(.logo) {
    animation: breathe 1.6s ease-in-out infinite;
  }
  @keyframes breathe {
    50% {
      opacity: 0.5;
      transform: scale(0.96);
    }
  }
  .offline {
    max-width: 420px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-3);
    text-align: center;
  }
</style>
