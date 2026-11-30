// Live updates via SSE with exponential backoff and a polling fallback.
import { api, API_BASE } from '../api/client';
import type { AccountStatus, Counts, Dashboard, Fax, FaxReceiving, Job, Progress } from '../api/types';

export type LiveEvent =
  | { type: 'job'; data: Job }
  | { type: 'job_progress'; data: { job_id: string; progress: Progress } }
  | { type: 'fax_receiving'; data: FaxReceiving }
  | { type: 'fax_received'; data: Fax & { call_id?: string } }
  | { type: 'fax_updated'; data: Fax }
  | { type: 'registration'; data: AccountStatus[] }
  | { type: 'counts'; data: Counts }
  | { type: 'job_deleted'; data: { id: string } }
  | { type: 'fax_deleted'; data: { id: string } };

type Handler = (e: LiveEvent) => void;

/** A reception shown live: running, or briefly after it ended (with its result). */
export type LiveReceiving = FaxReceiving & {
  updated: number;
  ended?: { at: number; fax_id: string; status: Fax['status']; pages: number; failure: Fax['failure'] };
};

/** How long a finished reception stays visible with its result. */
const ENDED_LINGER_MS = { ok: 8000, partial: 20000, failed: 20000 } as const;
/** A running reception with no update for this long is dropped (the server re-announces
 *  running receptions every 15 s, so this only happens when it is really gone). */
const STALE_MS = 60000;

class LiveState {
  status = $state<'connecting' | 'open' | 'polling' | 'offline'>('connecting');
  registrations = $state<AccountStatus[]>([]);
  counts = $state<Counts>({ unread: 0, queued: 0, active: 0 });
  /** Active outgoing jobs keyed by id (sending/queued/retry_wait). */
  jobs = $state<Record<string, Job>>({});
  receiving = $state<Record<string, LiveReceiving>>({});
  lastEventAt = $state(0);
  activeJobs = $derived(Object.values(this.jobs).filter((j) => j.status === 'sending'));
  /** Receptions in progress. */
  activeReceiving = $derived(Object.values(this.receiving).filter((r) => !r.ended));
  /** Receptions in progress plus recently finished ones (with their result). */
  receivingList = $derived(Object.values(this.receiving));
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

/** Applies a live event to the store and passes it on to the handlers (exported for tests). */
export function emit(e: LiveEvent) {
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
    case 'fax_receiving': {
      const cur = live.receiving[e.data.call_id];
      if (cur?.ended) break; // a late re-announcement of a reception that already ended
      live.receiving = { ...live.receiving, [e.data.call_id]: { ...e.data, updated: Date.now() } };
      break;
    }
    case 'fax_received': {
      // End the matching live entry and keep it visible for a moment with its result, so a
      // failed reception does not just vanish. Match by call id; older servers only send
      // the caller number.
      const f = e.data;
      const key =
        (f.call_id && live.receiving[f.call_id] ? f.call_id : undefined) ??
        Object.keys(live.receiving).find((k) => !live.receiving[k].ended && live.receiving[k].caller_number === f.caller_number);
      if (key) {
        const now = Date.now();
        live.receiving = {
          ...live.receiving,
          [key]: {
            ...live.receiving[key],
            updated: now,
            ended: { at: now, fax_id: f.id, status: f.status, pages: f.pages, failure: f.failure },
          },
        };
      }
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

/** Whether a live reception entry should still be shown. */
export function receivingVisible(r: LiveReceiving, now: number): boolean {
  if (r.ended) return now - r.ended.at <= ENDED_LINGER_MS[r.ended.status];
  return now - r.updated <= STALE_MS;
}

// Drop finished receptions after their linger time and running ones that went stale.
setInterval(() => {
  const now = Date.now();
  const entries = Object.entries(live.receiving);
  if (entries.some(([, r]) => !receivingVisible(r, now)))
    live.receiving = Object.fromEntries(entries.filter(([, r]) => receivingVisible(r, now)));
}, 2000);
