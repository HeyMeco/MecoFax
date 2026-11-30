// Simulations: SIP registration, outgoing job processing and incoming faxes.
import type { Attempt, Counts, Fax, Job, Phase, Progress, SipAccount, TransmissionInfo } from '../src/lib/api/types';
import { addLog, allNumbers, callerDisplay, contactByNumber, journalFromAttempt, journalFromFax, state } from './data.ts';
import { emit } from './sse.ts';
import { iso, rng, uuid, digits } from './util.ts';

export function counts(): Counts {
  return {
    unread: state.faxes.filter((f) => !f.read && !f.archived).length,
    queued: state.jobs.filter((j) => j.status === 'queued' || j.status === 'scheduled' || j.status === 'retry_wait').length,
    active: state.jobs.filter((j) => j.status === 'sending').length,
  };
}

export const emitCounts = (): void => emit('counts', counts());

export function emitJob(job: Job): void {
  emit('job', job);
  emitCounts();
}

// ---------- registration ----------
const regTimers = new Map<string, ReturnType<typeof setTimeout>>();

export function simulateRegistration(acc: SipAccount): void {
  const prev = regTimers.get(acc.id);
  if (prev) clearTimeout(prev);
  let st = state.status.find((s) => s.account_id === acc.id);
  if (!st) {
    st = { account_id: acc.id, registration: { state: 'registering' }, contact: null };
    state.status.push(st);
  }
  if (!acc.enabled || !acc.register) {
    st.registration = { state: 'disabled' };
    st.contact = null;
    emit('registration', state.status);
    return;
  }
  st.registration = { state: 'registering' };
  st.contact = null;
  emit('registration', state.status);
  addLog('debug', 'sip::register', `REGISTER sip:${acc.registrar} for "${acc.name}"`);
  const t = setTimeout(() => {
    const s = state.status.find((x) => x.account_id === acc.id);
    if (!s) return;
    const pw = state.accountPasswords.get(acc.id);
    if (/fail|invalid/i.test(acc.registrar) || pw === 'wrong') {
      s.registration = { state: 'failed', reason: '401 Unauthorized – Benutzername oder Kennwort falsch', status_code: 401 };
      addLog('warn', 'sip::register', `Account "${acc.name}" registration failed: 401 Unauthorized`);
    } else if (!acc.registrar.trim()) {
      s.registration = { state: 'failed', reason: 'Registrar not reachable', status_code: 408 };
    } else {
      s.registration = { state: 'registered', expires_in_secs: acc.register_expires };
      s.contact = `sip:${acc.username}@192.168.178.42:5060`;
      addLog('info', 'sip::register', `Account "${acc.name}" registered (expires ${acc.register_expires} s)`);
    }
    emit('registration', state.status);
  }, 2000);
  t.unref?.();
  regTimers.set(acc.id, t);
}

export function setRegistrationState(accountId: string, st: 'registered' | 'failed' | 'registering' | 'disabled', reason?: string): void {
  const s = state.status.find((x) => x.account_id === accountId);
  if (!s) return;
  s.registration = st === 'failed' ? { state: st, reason: reason ?? '503 Service Unavailable', status_code: 503 } : st === 'registered' ? { state: st, expires_in_secs: 300 } : { state: st };
  emit('registration', state.status);
}

// ---------- outgoing jobs ----------
type Outcome = 'success' | 'busy' | 'no_remote_fax' | 'not_registered';
interface Runtime {
  phase: Phase;
  since: number;
  page: number;
  outcome: Outcome;
}
const running = new Map<string, Runtime>();

const DUR: Record<Phase, number> = { dialing: 1500, ringing: 2000, connected: 800, negotiating: 1500, transferring: 2000, finishing: 1000 };

function progressInfo(job: Job): TransmissionInfo {
  return { remote_id: job.recipient.number.startsWith('+') ? job.recipient.number : `+49 ${job.recipient.number.replace(/^0/, '')}`, bit_rate: 14400, ecm: true, compression: 'mmr', resolution: 'fine', transport: 't38' };
}

function setProgress(job: Job, rt: Runtime): void {
  const p: Progress = { phase: rt.phase };
  if (rt.phase === 'transferring' || rt.phase === 'finishing') {
    p.page = rt.page;
    p.total_pages = job.pages;
  }
  if (rt.phase === 'negotiating' || rt.phase === 'transferring' || rt.phase === 'finishing') p.info = progressInfo(job);
  job.progress = p;
  job.updated_at = iso(Date.now());
}

function accountRegistered(job: Job): boolean {
  const num = allNumbers().find((n) => n.id === job.from_number_id) ?? allNumbers().find((n) => n.default_send) ?? allNumbers()[0];
  if (!num) return false;
  const st = state.status.find((s) => s.account_id === num.account_id);
  return st?.registration.state === 'registered';
}

function startJob(job: Job): void {
  const d = digits(job.recipient.number);
  let outcome: Outcome = 'success';
  if (!accountRegistered(job)) outcome = 'not_registered';
  else if (d.endsWith('13')) outcome = 'no_remote_fax';
  else if (d.endsWith('0') && job.attempts.length === 0) outcome = 'busy';
  const rt: Runtime = { phase: 'dialing', since: Date.now(), page: 0, outcome };
  running.set(job.id, rt);
  job.status = 'sending';
  job.next_attempt_at = null;
  const a: Attempt = { number: job.attempts.length + 1, started_at: iso(Date.now()), ended_at: null, result: null, detail: {}, info: {}, pages_sent: 0, duration_secs: 0 };
  job.attempts.push(a);
  setProgress(job, rt);
  addLog('info', 'sip::call', `INVITE sip:${d}@fritz.box (job ${job.id.slice(0, 8)}, attempt ${a.number})`);
  emitJob(job);
}

function retryCategory(result: Attempt['result']): string {
  if (result === 'fax_error') return 'fax_error';
  if (result === 'busy') return 'busy';
  if (result === 'no_answer') return 'no_answer';
  return 'network';
}

export function endAttempt(job: Job, result: Attempt['result'], detail: Attempt['detail'] = {}): void {
  const rt = running.get(job.id);
  running.delete(job.id);
  const a = job.attempts[job.attempts.length - 1];
  const now = Date.now();
  if (a && !a.ended_at) {
    a.ended_at = iso(now);
    a.result = result;
    a.detail = detail;
    a.duration_secs = Math.round((now - Date.parse(a.started_at)) / 1000);
    a.pages_sent = result === 'success' ? job.pages : Math.max(0, (rt?.page ?? 1) - 1);
    if (rt && (rt.phase === 'negotiating' || rt.phase === 'transferring' || rt.phase === 'finishing' || result === 'success')) a.info = progressInfo(job);
    state.journal.unshift(journalFromAttempt(job, a));
  }
  job.progress = null;
  job.updated_at = iso(now);
  const f = state.settings.fax;
  if (result === 'success') {
    job.status = 'sent';
    job.pages_sent = job.pages;
    job.completed_at = iso(now);
    addLog('info', 'mecofax::jobs', `Fax sent to ${job.recipient.number}: ${job.pages} page(s) in ${a?.duration_secs ?? 0} s`);
  } else if (result === 'cancelled') {
    job.status = 'cancelled';
    job.completed_at = iso(now);
    addLog('info', 'mecofax::jobs', `Job for ${job.recipient.number} cancelled`);
  } else {
    const cat = retryCategory(result);
    const retriesLeft = job.attempts.length <= f.retries;
    if (f.retry_on.includes(cat as never) && retriesLeft) {
      job.status = 'retry_wait';
      job.next_attempt_at = iso(now + 20_000); // demo: 20 s instead of retry_interval_minutes
      addLog('warn', 'mecofax::jobs', `${result} – retry in 20 s (attempt ${job.attempts.length} of ${f.retries + 1})`);
    } else {
      job.status = 'failed';
      job.completed_at = iso(now);
      addLog('warn', 'mecofax::jobs', `Job for ${job.recipient.number} failed: ${detail.fax_error ?? result}`);
    }
  }
  emitJob(job);
}

export function cancelRunning(job: Job): void {
  if (running.has(job.id)) endAttempt(job, 'cancelled', { message: 'Cancelled by user' });
}

function advance(job: Job, rt: Runtime, now: number): void {
  const el = now - rt.since;
  const next = (phase: Phase, page = rt.page) => {
    rt.phase = phase;
    rt.since = now;
    rt.page = page;
    setProgress(job, rt);
    emitJob(job);
  };
  switch (rt.phase) {
    case 'dialing':
      if (rt.outcome === 'not_registered' && el >= 300) return endAttempt(job, 'not_registered', { message: 'SIP account not registered' });
      if (el < DUR.dialing) break;
      if (rt.outcome === 'busy') return endAttempt(job, 'busy', { sip_code: 486, message: 'Busy Here' });
      return next('ringing');
    case 'ringing':
      if (el >= DUR.ringing) return next('connected');
      break;
    case 'connected':
      if (el >= DUR.connected) return next('negotiating');
      break;
    case 'negotiating':
      if (rt.outcome === 'no_remote_fax') {
        if (el >= 3000) return endAttempt(job, 'fax_error', { fax_error: 'no_remote_fax', message: 'No fax tone detected' });
        break;
      }
      if (el >= DUR.negotiating) return next('transferring', 1);
      break;
    case 'transferring':
      if (el >= DUR.transferring) {
        if (rt.page >= job.pages) return next('finishing', job.pages);
        rt.page += 1;
        rt.since = now;
        job.pages_sent = rt.page - 1;
        setProgress(job, rt);
        emitJob(job);
        return;
      }
      break;
    case 'finishing':
      if (el >= DUR.finishing) return endAttempt(job, 'success');
      break;
  }
  emit('job_progress', { job_id: job.id, progress: job.progress });
}

function tick(): void {
  const now = Date.now();
  for (const j of state.jobs) {
    if (j.status === 'scheduled' && j.scheduled_at && Date.parse(j.scheduled_at) <= now) {
      j.status = 'queued';
      j.updated_at = iso(now);
      emitJob(j);
    } else if (j.status === 'retry_wait' && j.next_attempt_at && Date.parse(j.next_attempt_at) <= now) {
      j.status = 'queued';
      j.updated_at = iso(now);
      emitJob(j);
    }
  }
  const max = Math.max(1, state.settings.fax.max_concurrent_sends);
  let active = state.jobs.filter((j) => j.status === 'sending').length;
  const queued = state.jobs.filter((j) => j.status === 'queued').sort((a, b) => a.created_at.localeCompare(b.created_at));
  for (const j of queued) {
    if (active >= max) break;
    startJob(j);
    active++;
  }
  for (const j of state.jobs) {
    if (j.status !== 'sending') continue;
    let rt = running.get(j.id);
    if (!rt) {
      // job was "sending" without runtime (shouldn't happen) – restart it
      rt = { phase: 'dialing', since: now, page: 0, outcome: 'success' };
      running.set(j.id, rt);
    }
    advance(j, rt, now);
  }
}

// ---------- incoming faxes ----------
let receiving = false;

export function simulateIncoming(): boolean {
  if (receiving) return false;
  const acc = state.accounts.find((a) => a.enabled && a.numbers.some((n) => n.receive));
  if (!acc || !state.settings.receive.enabled) return false;
  receiving = true;
  const r = rng(Date.now() & 0xffffffff);
  const num = acc.numbers.filter((n) => n.receive)[Math.floor(r() * acc.numbers.filter((n) => n.receive).length)];
  const useContact = state.contacts.length > 0 && r() < 0.75;
  let caller_number: string, caller_name: string | null, station: string;
  const meta = useContact ? state.contacts[Math.floor(r() * state.contacts.length)] : null;
  const cmeta = meta ? state.contactMeta.get(meta.id) : undefined;
  if (meta) {
    caller_number = meta.fax_numbers[0]?.number ?? '+49 30 1234567';
    caller_name = cmeta?.station ?? meta.company.toUpperCase();
    station = caller_name ?? '';
  } else {
    const unknown = [
      ['+49 30 46990011', 'IMMOBILIEN SCHULZ', 'IMMO SCHULZ'],
      ['0221 5566778', null, ''],
      ['+49 89 7654321', 'DR. MED. HUBER', 'PRAXIS HUBER'],
    ] as const;
    const u = unknown[Math.floor(r() * unknown.length)];
    caller_number = u[0];
    caller_name = u[1];
    station = u[2];
  }
  const pages = 1 + Math.floor(r() * 3);
  const call_id = uuid();
  const steps: Progress[] = [{ phase: 'ringing' }, { phase: 'connected' }, { phase: 'negotiating' }, { phase: 'negotiating' }];
  const info: TransmissionInfo = { remote_id: station ? caller_number : null, bit_rate: r() > 0.3 ? 14400 : 9600, ecm: true, compression: 'mmr', resolution: 'fine', transport: r() > 0.4 ? 't38' : 'g711' };
  for (let p = 1; p <= pages; p++) {
    steps.push({ phase: 'transferring', page: p, total_pages: pages, info });
    steps.push({ phase: 'transferring', page: p, total_pages: pages, info });
    steps.push({ phase: 'transferring', page: p, total_pages: pages, info });
  }
  steps.push({ phase: 'finishing', page: pages, total_pages: pages, info });
  addLog('info', 'sip::call', `Incoming INVITE from ${caller_number} to ${num.number}`);
  const started = Date.now();
  let i = 0;
  const iv = setInterval(() => {
    if (i < steps.length) {
      emit('fax_receiving', { call_id, caller_number, caller_name, called_number: num.number.replace(/\D/g, ''), progress: steps[i] });
      i++;
      return;
    }
    clearInterval(iv);
    receiving = false;
    const contact = contactByNumber(caller_number);
    const id = uuid();
    const fax: Fax = {
      id,
      received_at: iso(Date.now()),
      account_id: acc.id,
      number_id: num.id ?? null,
      called_number: num.number.replace(/\D/g, ''),
      caller_number,
      caller_name,
      contact: contact ? { id: contact.id, name: contact.name, company: contact.company } : null,
      remote_id: info.remote_id ?? null,
      pages,
      status: 'ok',
      failure: null,
      info,
      duration_secs: Math.round((Date.now() - started) / 1000),
      read: false,
      archived: false,
      starred: false,
      label: num.inbox_label,
      note: '',
      forwarding: [],
    };
    const style = cmeta?.style ?? (['letter', 'order', 'note', 'invoice'] as const)[Math.floor(r() * 4)];
    state.faxMeta.set(id, {
      style,
      seed: Math.floor(r() * 100000),
      sender: meta
        ? { name: meta.company || meta.name, line2: cmeta?.street, city: cmeta?.city, phone: meta.phone, fax: caller_number, person: meta.name }
        : { name: caller_name ?? 'Unbekannt', line2: 'Musterweg 1', city: '10115 Berlin', fax: caller_number },
      station,
      subject: 'Ihre Anfrage',
    });
    for (const rule of state.rules) {
      if (!rule.enabled) continue;
      if (rule.applies_to === 'numbers' && !rule.number_ids.includes(num.id ?? '') && !num.forward_rule_ids.includes(rule.id)) continue;
      fax.forwarding.push({ rule_id: rule.id, rule_name: rule.name, status: 'ok', message: rule.action.type === 'email' ? rule.action.to.join(', ') : rule.action.type === 'folder' ? rule.action.path : rule.action.url, at: iso(Date.now() + 1500) });
    }
    state.faxes.unshift(fax);
    state.journal.unshift(journalFromFax(fax));
    addLog('info', 'mecofax::inbox', `Fax received from ${callerDisplay(fax)}: ${pages} page(s)`);
    emit('fax_received', fax);
    emitCounts();
  }, 1000);
  iv.unref?.();
  return true;
}

export function startSimulation(): () => void {
  for (const acc of state.accounts) simulateRegistration(acc);
  const t = setInterval(tick, 500);
  const first = setTimeout(() => simulateIncoming(), 45_000);
  const every = setInterval(() => simulateIncoming(), 180_000);
  // periodic registration refresh log line
  const refresh = setInterval(() => {
    for (const s of state.status) if (s.registration.state === 'registered') addLog('debug', 'sip::register', 'Registration refreshed');
  }, 120_000);
  for (const x of [t, every, refresh]) x.unref?.();
  first.unref?.();
  return () => {
    clearInterval(t);
    clearInterval(every);
    clearInterval(refresh);
    clearTimeout(first);
  };
}
