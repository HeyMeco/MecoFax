// Domain helpers: translate codes and states into friendly UI text.
import { ApiError } from './api/client';
import type { Attempt, Fax, Job, JobStatus, MaxSpeed, Recipient, RegState } from './api/types';
import { fmtNumber, fmtTime, fmtDateTime, t, tx } from './i18n/index.svelte';
import { formatNumber } from './util/phone';

export function errorText(e: unknown): string {
  if (e instanceof ApiError) {
    return tx(`err.${e.code}`, e.message || t('err.internal'));
  }
  if (e instanceof Error) return e.message;
  return t('err.internal');
}

/** Translates `details.fields` codes into field → message. */
export function fieldErrors(e: unknown): Record<string, string> {
  if (!(e instanceof ApiError) || e.code !== 'validation') return {};
  const out: Record<string, string> = {};
  for (const [field, code] of Object.entries(e.fields)) out[field] = tx(`field.${code}`, code);
  return out;
}

export interface FailureText {
  title: string;
  hint: string;
}

export function failureText(code: string | null | undefined, fallback?: string): FailureText {
  const c = code ?? 'unknown';
  return {
    title: tx(`fail.${c}`, fallback || t('fail.unknown')),
    hint: tx(`fail.${c}.hint`, ''),
  };
}

/** Why a received fax failed or is incomplete, phrased for the receiving side. */
export function receptionFailureText(f: Pick<Fax, 'failure'>): string {
  const code = f.failure?.code;
  if (code === 'no_remote_fax') return t('rxfail.no_remote_fax');
  return failureText(code, f.failure?.message).title;
}

/** Explanation of an attempt result, using the detailed fax_error code when available. */
export function attemptText(a: Attempt): FailureText {
  if (!a.result) return { title: t('job.attemptRunning'), hint: '' };
  if (a.result === 'success') return { title: t('job.attemptOk'), hint: '' };
  const code = a.result === 'fax_error' ? a.detail.fax_error || 'fax_error' : a.result;
  const f = failureText(code, a.detail.message);
  if (a.detail.sip_code && !f.hint) f.hint = `SIP ${a.detail.sip_code}`;
  return f;
}

export type Tone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger' | 'info';

export function jobTone(s: JobStatus): Tone {
  switch (s) {
    case 'sent':
      return 'success';
    case 'failed':
      return 'danger';
    case 'sending':
      return 'accent';
    case 'retry_wait':
      return 'warning';
    case 'scheduled':
    case 'queued':
      return 'info';
    default:
      return 'neutral';
  }
}

export function jobStatusLabel(s: JobStatus): string {
  return t(`job.status.${s}`);
}

/** One-line human explanation of a job's state, e.g. "Busy — will retry automatically at 14:35". */
export function jobExplanation(j: Job): string {
  const last = j.attempts[j.attempts.length - 1];
  switch (j.status) {
    case 'scheduled':
      return t('job.explain.scheduled', { time: fmtDateTime(j.scheduled_at) });
    case 'queued':
      return t('job.explain.queued');
    case 'sending':
      return j.progress ? phaseText(j) : t('job.explain.sending');
    case 'retry_wait': {
      const reason = last ? attemptText(last).title : t('fail.unknown');
      return t('job.explain.retry', { reason, time: fmtTime(j.next_attempt_at) });
    }
    case 'sent':
      return t('job.explain.sent', { time: fmtDateTime(j.completed_at), remote: last?.info.remote_id || '—' });
    case 'failed':
      return last ? attemptText(last).title : t('fail.unknown');
    case 'cancelled':
      return t('job.explain.cancelled');
  }
}

export function phaseText(j: Pick<Job, 'progress' | 'pages'>): string {
  const p = j.progress;
  if (!p) return '';
  if (p.phase === 'transferring')
    return t('phase.transferringPage', { page: p.page ?? 1, pages: p.total_pages ?? j.pages });
  return t(`phase.${p.phase}`);
}

/** 0..1 progress estimate for a job (pages weighted, with phase offsets). */
export function jobFraction(j: Pick<Job, 'progress' | 'pages' | 'pages_sent'>): number | null {
  const p = j.progress;
  if (!p) return null;
  const total = p.total_pages || j.pages || 1;
  switch (p.phase) {
    case 'dialing':
      return 0.02;
    case 'ringing':
      return 0.05;
    case 'connected':
      return 0.08;
    case 'negotiating':
      return 0.12;
    case 'transferring':
      return 0.12 + 0.85 * ((Math.max(1, p.page ?? 1) - 0.5) / total);
    case 'finishing':
      return 0.98;
  }
  return null;
}

export function recipientDisplay(r: Recipient): string {
  return r.name || r.company || formatNumber(r.number);
}

export function callerDisplay(f: Pick<Fax, 'contact' | 'caller_name' | 'caller_number'>): string {
  return f.contact?.name || f.caller_name || (f.caller_number ? formatNumber(f.caller_number) : t('inbox.unknownCaller'));
}

export function regTone(s: RegState): 'ok' | 'warn' | 'bad' | 'off' {
  return s === 'registered' ? 'ok' : s === 'registering' ? 'warn' : s === 'failed' ? 'bad' : 'off';
}

export const SPEEDS: { value: MaxSpeed; bps: number; label: string }[] = [
  { value: 'v34_33600', bps: 33600, label: 'V.34 · 33.600' },
  { value: 'v34_31200', bps: 31200, label: 'V.34 · 31.200' },
  { value: 'v34_28800', bps: 28800, label: 'V.34 · 28.800' },
  { value: 'v34_26400', bps: 26400, label: 'V.34 · 26.400' },
  { value: 'v34_24000', bps: 24000, label: 'V.34 · 24.000' },
  { value: 'v34_21600', bps: 21600, label: 'V.34 · 21.600' },
  { value: 'v34_19200', bps: 19200, label: 'V.34 · 19.200' },
  { value: 'v34_16800', bps: 16800, label: 'V.34 · 16.800' },
  { value: 'v34_14400', bps: 14400, label: 'V.34 · 14.400' },
  { value: 'v17_14400', bps: 14400, label: 'V.17 · 14.400' },
  { value: 'v17_12000', bps: 12000, label: 'V.17 · 12.000' },
  { value: 'v29_9600', bps: 9600, label: 'V.29 · 9.600' },
  { value: 'v29_7200', bps: 7200, label: 'V.29 · 7.200' },
  { value: 'v27ter4800', bps: 4800, label: 'V.27ter · 4.800' },
  { value: 'v27ter2400', bps: 2400, label: 'V.27ter · 2.400' },
];

export function speedLabel(v: MaxSpeed): string {
  const s = SPEEDS.find((x) => x.value === v);
  if (!s) return v;
  const [mod] = s.label.split(' · ');
  return `${mod} · ${fmtNumber(s.bps)} bit/s`;
}

/**
 * Rough transmission time estimate in seconds.
 * Typical compressed text page ≈ 25–35 kbit (standard), ×2 for fine, ×4 for super fine.
 */
export function estimateSeconds(pages: number, resolution: string, bps = 33600): number {
  const perPageBits = resolution === 'standard' ? 30000 : resolution === 'fine' ? 60000 : 120000;
  const setup = 25; // dialing, negotiation, training
  return Math.round(setup + (pages * perPageBits) / bps + pages * 2);
}

export function transportLabel(tp: string | null | undefined): string {
  if (tp === 't38') return 'T.38';
  if (tp === 'g711') return 'G.711';
  return '—';
}
