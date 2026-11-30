// Live updates via SSE with exponential backoff and a polling fallback.
import { api, API_BASE } from '../api/client';
import type { AccountStatus, Counts, Dashboard, Fax, FaxReceiving, Job, Progress } from '../api/types';

export type LiveEvent =
  | { type: 'job'; data: Job }
  | { type: 'job_progress'; data: { job_id: string; progress: Progress } }
  | { type: 'fax_receiving'; data: FaxReceiving }
  | { type: 'fax_received'; data: Fax }
  | { type: 'fax_updated'; data: Fax }
  | { type: 'registration'; data: AccountStatus[] }
  | { type: 'counts'; data: Counts }
  | { type: 'job_deleted'; data: { id: string } }
  | { type: 'fax_deleted'; data: { id: string } };

type Handler = (e: LiveEvent) => void;

class LiveState {
  status = $state<'connecting' | 'open' | 'polling' | 'offline'>('connecting');
  registrations = $state<AccountStatus[]>([]);
  counts = $state<Counts>({ unread: 0, queued: 0, active: 0 });
  /** Active outgoing jobs keyed by id (sending/queued/retry_wait). */
  jobs = $state<Record<string, Job>>({});
  receiving = $state<Record<string, FaxReceiving & { updated: number }>>({});
  lastEventAt = $state(0);
  activeJobs = $derived(Object.values(this.jobs).filter((j) => j.status === 'sending'));
  activeReceiving = $derived(Object.values(this.receiving));
  regSummary = $derived.by((): 'ok' | 'warn' | 'bad' | 'none' => {
    const regs = this.registrations.filter((r) => r.registration.state !== 'disabled');
    if (!regs.length) return 'none';
    if (regs.every((r) => r.registration.state === 'registered')) return 'ok';
    if (regs.some((r) => r.registration.state === 'failed')) return 'bad';
    return 'warn';
  });
}

export const live = new LiveState();
const handlers = new Set<Handler>();

export function onLive(fn: Handler): () => void {
  handlers.add(fn);
  return () => handlers.delete(fn);
}

function emit(e: LiveEvent) {
  live.lastEventAt = Date.now();
  switch (e.type) {
    case 'job': {
      const j = e.data;
      if (['sending', 'queued', 'retry_wait', 'scheduled'].includes(j.status)) live.jobs = { ...live.jobs, [j.id]: j };
      else if (live.jobs[j.id]) {
        const { [j.id]: _, ...rest } = live.jobs;
        live.jobs = rest;
      }
      break;
    }
    case 'job_progress': {
      const j = live.jobs[e.data.job_id];
      if (j) live.jobs = { ...live.jobs, [j.id]: { ...j, status: 'sending', progress: e.data.progress } };
      break;
    }
    case 'fax_receiving':
      live.receiving = { ...live.receiving, [e.data.call_id]: { ...e.data, updated: Date.now() } };
      break;
    case 'fax_received': {
      // A finished reception ends any matching receiving entry.
      const rest = Object.fromEntries(
        Object.entries(live.receiving).filter(([, r]) => r.caller_number !== e.data.caller_number),
      );
      live.receiving = rest;
      break;
    }
    case 'registration':
      live.registrations = e.data;
      break;
    case 'counts':
      live.counts = e.data;
      break;
    case 'job_deleted':
      if (live.jobs[e.data.id]) {
        const { [e.data.id]: _gone, ...others } = live.jobs;
        live.jobs = others;
      }
      break;
  }
  for (const h of handlers) {
    try {
      h(e);
    } catch (err) {
      console.error(err);
    }
  }
}

let es: EventSource | null = null;
let retry = 0;
let retryTimer: ReturnType<typeof setTimeout> | null = null;
let pollTimer: ReturnType<typeof setInterval> | null = null;
let stopped = true;

const EVENTS = ['job', 'job_progress', 'fax_receiving', 'fax_received', 'fax_updated', 'registration', 'counts', 'job_deleted', 'fax_deleted'] as const;

export async function refreshSnapshot() {
  try {
    const d = await api.get<Dashboard>('/dashboard');
    live.registrations = d.registrations;
    live.counts = { unread: d.unread, queued: d.queued, active: d.active.length };
    const jobs: Record<string, Job> = {};
    for (const j of d.active) jobs[j.id] = j;
    // keep queued/retry jobs we already know about
    for (const j of Object.values(live.jobs)) if (j.status !== 'sending' && !jobs[j.id]) jobs[j.id] = j;
    live.jobs = jobs;
    if (live.status === 'offline') live.status = es ? 'connecting' : 'polling';
    return d;
  } catch {
    return null;
  }
}

function startPolling() {
  if (pollTimer) return;
  live.status = 'polling';
  pollTimer = setInterval(async () => {
    const prevUnread = live.counts.unread;
    const d = await refreshSnapshot();
    if (!d) live.status = 'offline';
    else if (d.unread !== prevUnread) emit({ type: 'counts', data: live.counts });
  }, 8000);
}

function stopPolling() {
  if (pollTimer) clearInterval(pollTimer);
  pollTimer = null;
}

function connect() {
  if (stopped) return;
  live.status = retry > 0 && pollTimer ? 'polling' : 'connecting';
  es = new EventSource(`${API_BASE}/events`, { withCredentials: true });
  es.onopen = () => {
    retry = 0;
    live.status = 'open';
    stopPolling();
    void refreshSnapshot();
  };
  es.onerror = () => {
    es?.close();
    es = null;
    retry++;
    if (retry >= 2) startPolling();
    const delay = Math.min(30000, 1000 * 2 ** Math.min(retry, 5)) + Math.random() * 500;
    retryTimer = setTimeout(connect, delay);
  };
  for (const name of EVENTS) {
    es.addEventListener(name, (ev) => {
      try {
        emit({ type: name, data: JSON.parse((ev as MessageEvent).data) } as LiveEvent);
      } catch (err) {
        console.warn('bad event', name, err);
      }
    });
  }
}

export function startLive() {
  if (!stopped) return;
  stopped = false;
  retry = 0;
  void refreshSnapshot();
  connect();
}

export function stopLive() {
  stopped = true;
  es?.close();
  es = null;
  if (retryTimer) clearTimeout(retryTimer);
  stopPolling();
}

// Drop stale "receiving" entries (no update for 60 s).
setInterval(() => {
  const now = Date.now();
  const entries = Object.entries(live.receiving);
  if (entries.some(([, r]) => now - r.updated > 60000))
    live.receiving = Object.fromEntries(entries.filter(([, r]) => now - r.updated <= 60000));
}, 10000);
