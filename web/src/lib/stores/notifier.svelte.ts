// Turns live events into toasts and (optionally) desktop notifications.
import { onLive } from './live.svelte';
import { toast } from './toast.svelte';
import { prefs } from './prefs.svelte';
import { app } from './app.svelte';
import { t } from '../i18n/index.svelte';
import { callerDisplay, jobExplanation, recipientDisplay } from '../domain';
import { navigate } from '../router.svelte';

export function notificationsSupported(): boolean {
  return typeof window !== 'undefined' && 'Notification' in window;
}

export function notificationPermission(): NotificationPermission | 'unsupported' {
  return notificationsSupported() ? Notification.permission : 'unsupported';
}

export async function requestNotifications(): Promise<boolean> {
  if (!notificationsSupported()) return false;
  const p = await Notification.requestPermission();
  prefs.notifications = p === 'granted';
  return p === 'granted';
}

function desktop(title: string, body: string, href: string, tag: string) {
  if (!prefs.notifications || !notificationsSupported() || Notification.permission !== 'granted') return;
  if (app.settings && !app.settings.notifications.browser_notifications) return;
  if (!document.hidden) return; // the toast is enough while the tab is visible
  try {
    const n = new Notification(title, { body, tag, icon: '/favicon.svg' });
    n.onclick = () => {
      window.focus();
      navigate(href);
      n.close();
    };
  } catch {
    /* ignore */
  }
}

export function installNotifier(): () => void {
  const lastStatus = new Map<string, string>();
  return onLive((e) => {
    if (e.type === 'fax_received') {
      const f = e.data;
      const who = callerDisplay(f);
      const title = f.status === 'ok' ? t('notify.faxReceived') : t('notify.faxReceivedPartial');
      const message = t('notify.faxFrom', { who, pages: f.pages });
      toast({ kind: 'fax', title, message, href: `/inbox/${f.id}` });
      desktop(title, message, `/inbox/${f.id}`, `fax-${f.id}`);
    } else if (e.type === 'job') {
      const j = e.data;
      const prev = lastStatus.get(j.id);
      lastStatus.set(j.id, j.status);
      if (prev === j.status) return;
      const who = recipientDisplay(j.recipient);
      if (j.status === 'sent') {
        const title = t('notify.faxSent');
        const message = t('notify.faxSentTo', { who, pages: j.pages });
        toast({ kind: 'success', title, message, href: `/outbox?tab=sent&highlight=${j.id}` });
        desktop(title, message, `/outbox?tab=sent&highlight=${j.id}`, `job-${j.id}`);
      } else if (j.status === 'failed') {
        const title = t('notify.faxFailed', { who });
        const message = jobExplanation(j);
        toast({ kind: 'error', title, message, href: `/outbox?tab=failed&highlight=${j.id}` });
        desktop(title, message, `/outbox?tab=failed&highlight=${j.id}`, `job-${j.id}`);
      } else if (j.status === 'retry_wait' && prev === 'sending') {
        toast({ kind: 'warning', title: t('notify.faxRetry', { who }), message: jobExplanation(j), href: `/outbox?highlight=${j.id}` });
      }
    }
  });
}
