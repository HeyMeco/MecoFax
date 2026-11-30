import { en, type MessageKey } from './en';
import { de } from './de';
import { interpolate, pickLocale, type Params } from './format';
import type { Lang } from '../api/types';

export type { MessageKey };

const dicts: Record<Lang, Record<MessageKey, string>> = { en, de };
const STORAGE_KEY = 'mecofax.lang';

function detectBrowserLang(): Lang {
  const langs = typeof navigator !== 'undefined' ? navigator.languages ?? [navigator.language] : [];
  for (const l of langs) {
    const base = l.toLowerCase().split('-')[0];
    if (base === 'de' || base === 'en') return base;
  }
  return 'en';
}

function storedLang(): Lang | null {
  try {
    const v = localStorage.getItem(STORAGE_KEY);
    return v === 'de' || v === 'en' ? v : null;
  } catch {
    return null;
  }
}

class I18nState {
  lang = $state<Lang>(storedLang() ?? detectBrowserLang());
  locale = $derived(pickLocale(this.lang, typeof navigator !== 'undefined' ? navigator.languages ?? [] : []));
}

export const i18n = new I18nState();

export function setLang(lang: Lang, persist = true) {
  i18n.lang = lang;
  if (persist) {
    try {
      localStorage.setItem(STORAGE_KEY, lang);
    } catch {
      /* ignore */
    }
  }
  document.documentElement.lang = lang;
}

/** Resolve language: user profile → server default → browser. */
export function resolveLang(userLang: Lang | null | undefined, serverLang: Lang | null | undefined) {
  const l = userLang ?? storedLang() ?? serverLang ?? detectBrowserLang();
  setLang(l, false);
}

export function t(key: MessageKey, params?: Params): string {
  const dict = dicts[i18n.lang] ?? en;
  const msg = dict[key] ?? en[key] ?? key;
  return interpolate(msg, params, (n) => fmtNumber(n));
}

/** True if a key exists (for dynamic lookups like error codes). */
export function has(key: string): key is MessageKey {
  return key in en;
}

/** Translate a dynamic key with a fallback. */
export function tx(key: string, fallback: string, params?: Params): string {
  return has(key) ? t(key, params) : fallback;
}

// ---------- Intl formatting (browser time zone) ----------
export function fmtNumber(n: number, opts?: Intl.NumberFormatOptions): string {
  return new Intl.NumberFormat(i18n.locale, opts).format(n);
}

function toDate(ts: string | number | Date): Date {
  return ts instanceof Date ? ts : new Date(ts);
}

export function fmtDateTime(ts: string | number | Date | null | undefined, opts?: Intl.DateTimeFormatOptions): string {
  if (ts == null) return '—';
  return new Intl.DateTimeFormat(i18n.locale, opts ?? { dateStyle: 'medium', timeStyle: 'short' }).format(toDate(ts));
}

export function fmtDate(ts: string | number | Date | null | undefined, opts?: Intl.DateTimeFormatOptions): string {
  if (ts == null) return '—';
  return new Intl.DateTimeFormat(i18n.locale, opts ?? { dateStyle: 'medium' }).format(toDate(ts));
}

export function fmtTime(ts: string | number | Date | null | undefined): string {
  if (ts == null) return '—';
  return new Intl.DateTimeFormat(i18n.locale, { hour: '2-digit', minute: '2-digit' }).format(toDate(ts));
}

function sameDay(a: Date, b: Date) {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}

/** Compact time for lists: "14:05" today, "Gestern" / "Mo." this week, else date. */
export function fmtSmart(ts: string | null | undefined): string {
  if (!ts) return '—';
  const d = new Date(ts);
  const now = new Date();
  if (sameDay(d, now)) return fmtTime(d);
  const y = new Date(now);
  y.setDate(now.getDate() - 1);
  if (sameDay(d, y)) return t('time.yesterday');
  const diffDays = (now.getTime() - d.getTime()) / 86400000;
  if (diffDays < 6 && diffDays > 0) return new Intl.DateTimeFormat(i18n.locale, { weekday: 'short' }).format(d);
  if (d.getFullYear() === now.getFullYear())
    return new Intl.DateTimeFormat(i18n.locale, { day: 'numeric', month: 'short' }).format(d);
  return new Intl.DateTimeFormat(i18n.locale, { dateStyle: 'short' }).format(d);
}

export function fmtRelative(ts: string | number | Date | null | undefined): string {
  if (ts == null) return '—';
  const diff = (toDate(ts).getTime() - Date.now()) / 1000;
  const rtf = new Intl.RelativeTimeFormat(i18n.locale, { numeric: 'auto' });
  const abs = Math.abs(diff);
  if (abs < 45) return rtf.format(Math.round(diff), 'second');
  if (abs < 2700) return rtf.format(Math.round(diff / 60), 'minute');
  if (abs < 64800) return rtf.format(Math.round(diff / 3600), 'hour');
  if (abs < 86400 * 26) return rtf.format(Math.round(diff / 86400), 'day');
  return fmtDate(ts);
}

export function fmtDuration(secs: number | null | undefined): string {
  if (secs == null) return '—';
  const s = Math.max(0, Math.round(secs));
  if (s < 60) return t('time.seconds', { n: s });
  const m = Math.floor(s / 60);
  const r = s % 60;
  if (m < 60) return r ? t('time.minSec', { m, s: r }) : t('time.minutes', { n: m });
  const h = Math.floor(m / 60);
  return t('time.hourMin', { h, m: m % 60 });
}

export function fmtBytes(bytes: number | null | undefined): string {
  if (bytes == null) return '—';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${fmtNumber(v, { maximumFractionDigits: i === 0 ? 0 : v < 10 ? 1 : 0 })} ${units[i]}`;
}

export function fmtBitrate(bps: number | null | undefined): string {
  if (!bps) return '—';
  return `${fmtNumber(bps)} bit/s`;
}
