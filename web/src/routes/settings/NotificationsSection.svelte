<script lang="ts">
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import { sd } from './draft.svelte';
  import { app, isManaged } from '../../lib/stores/app.svelte';
  import { prefs } from '../../lib/stores/prefs.svelte';
  import { notificationPermission, requestNotifications } from '../../lib/stores/notifier.svelte';
  import { t } from '../../lib/i18n/index.svelte';
  import { toast } from '../../lib/stores/toast.svelte';
  import { BellRing, BellOff, CircleCheck } from '@lucide/svelte';

  const d = $derived(sd.draft!);
  let perm = $state(notificationPermission());

  const emailRe = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
  $effect(() => {
    if (!app.isAdmin) return;
    const f = d.notifications.email_on_send_failure.trim();
    const s = d.notifications.email_on_send_success.trim();
    sd.setClientError('notifications.email_on_send_failure', f && !emailRe.test(f) ? t('field.invalid_email') : null);
    sd.setClientError('notifications.email_on_send_success', s && !emailRe.test(s) ? t('field.invalid_email') : null);
  });

  async function enable() {
    const ok = await requestNotifications();
    perm = notificationPermission();
    if (ok) {
      toast({ kind: 'success', title: t('set.notif.enabledToast') });
      try {
        new Notification('MecoFax', { body: t('set.notif.testBody'), icon: '/favicon.svg' });
      } catch {
        /* ignore */
      }
    }
  }
  const smtpMissing = $derived(!app.settings?.smtp.host);
</script>

<Section title={t('set.notif.browserTitle')} description={t('set.notif.browserDesc')}>
  <div class="perm card-inner">
    {#if perm === 'unsupported'}
      <BellOff size={20} />
      <div><div class="strong">{t('set.notif.unsupported')}</div></div>
    {:else if perm === 'granted'}
      <span class="ok"><CircleCheck size={20} /></span>
      <div class="grow">
        <div class="strong">{t('set.notif.granted')}</div>
        <div class="muted small">{t('set.notif.grantedDesc')}</div>
      </div>
      <Switch bind:checked={prefs.notifications} label={t('set.notif.thisBrowser')} size="sm" />
    {:else if perm === 'denied'}
      <BellOff size={20} />
      <div>
        <div class="strong">{t('set.notif.denied')}</div>
        <div class="muted small">{t('set.notif.deniedDesc')}</div>
      </div>
    {:else}
      <BellRing size={20} />
      <div class="grow">
        <div class="strong">{t('set.notif.ask')}</div>
        <div class="muted small">{t('set.notif.askDesc')}</div>
      </div>
      <button class="btn primary sm" onclick={enable}>{t('set.notif.enable')}</button>
    {/if}
  </div>
  {#if app.isAdmin}
    <Switch
      bind:checked={d.notifications.browser_notifications}
      label={t('set.notif.serverHint')}
      description={t('set.notif.serverHintDesc')}
      disabled={isManaged('notifications.browser_notifications')}
    />
  {/if}
</Section>

{#if app.isAdmin}
  <Section title={t('set.notif.emailTitle')} description={t('set.notif.emailDesc')}>
    {#if smtpMissing}
      <div class="hint-box small">
        {t('set.notif.smtpMissing')} <a href="/settings/forwarding#smtp">{t('set.notif.smtpLink')}</a>
      </div>
    {/if}
    <div class="grid-2">
      <Field label={t('set.notif.onFailure')} for="n-fail" optional help={t('set.notif.onFailureHelp')} managed={isManaged('notifications.email_on_send_failure')} error={sd.error('notifications.email_on_send_failure')}>
        <input id="n-fail" type="email" class="input" placeholder="buero@example.de" bind:value={d.notifications.email_on_send_failure} disabled={isManaged('notifications.email_on_send_failure')} />
      </Field>
      <Field label={t('set.notif.onSuccess')} for="n-ok" optional help={t('set.notif.onSuccessHelp')} managed={isManaged('notifications.email_on_send_success')} error={sd.error('notifications.email_on_send_success')}>
        <input id="n-ok" type="email" class="input" placeholder="buero@example.de" bind:value={d.notifications.email_on_send_success} disabled={isManaged('notifications.email_on_send_success')} />
      </Field>
    </div>
  </Section>
{/if}

<style>
  .card-inner {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-4);
    border-radius: var(--r-md);
    background: var(--surface-2);
    border: 1px solid var(--border);
    flex-wrap: wrap;
    color: var(--text-2);
  }
  .grow {
    flex: 1;
    min-width: 180px;
  }
  .strong {
    font-weight: 600;
    color: var(--text);
  }
  .ok {
    color: var(--success);
    display: flex;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .hint-box {
    padding: var(--sp-3);
    border-radius: var(--r-md);
    background: var(--warning-soft);
    color: var(--warning-soft-text);
  }
</style>
