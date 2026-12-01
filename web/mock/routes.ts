// Route handlers of the mock API (docs/API.md).
import type {
  AccountStatus,
  Contact,
  Dashboard,
  DayStat,
  Draft,
  DraftItem,
  Fax,
  FaxNumber,
  ForwardRule,
  Job,
  JobStatus,
  JournalEntry,
  Recipient,
  Settings,
  SipAccount,
  User,
} from '../src/lib/api/types';
import { HANDLED, type Ctx } from './ctx.ts';
import {
  OUR_SENDER,
  addLog,
  allNumbers,
  callerDisplay,
  contactByNumber,
  draftDefaults,
  findNumber,
  presets,
  state,
  type StoredUpload,
  type StoredUser,
  type JobDoc,
} from './data.ts';
import { field, type Part } from './multipart.ts';
import { buildPdf, countPdfPages, mockDocumentPdf, type PdfPage } from './pdf.ts';
import {
  coverPageSvg,
  finalPageSvg,
  receivedPageSvg,
  textLines,
  uploadPageSvg,
  TEXT_LINES_PER_PAGE,
  type PageOpts,
  type SourceDoc,
} from './render.ts';
import { addClient } from './sse.ts';
import { cancelRunning, counts, emitCounts, emitJob, setRegistrationState, simulateIncoming, simulateRegistration } from './sim.ts';
import { emit } from './sse.ts';
import {
  DAY,
  HttpError,
  Raw,
  boolParam,
  conflict,
  contentDisposition,
  dateRange,
  deepMerge,
  digits,
  formatDate,
  getPath,
  hashStr,
  iso,
  json,
  leafPaths,
  noContent,
  normalizeNumber,
  notFound,
  nowIso,
  paginate,
  randomHex,
  rng,
  sanitizeFilename,
  sleep,
  svgResp,
  uuid,
  validation,
} from './util.ts';

type Handler = (c: Ctx) => unknown | Promise<unknown>;
export interface Route {
  method: string;
  re: RegExp;
  keys: string[];
  handler: Handler;
}
export const routes: Route[] = [];

function route(method: string, pattern: string, handler: Handler): void {
  const keys: string[] = [];
  const re = new RegExp(
    '^' +
      pattern.replace(/[.]/g, '\\.').replace(/:(\w+)/g, (_, k: string) => {
        keys.push(k);
        return '([^/]+)';
      }) +
      '/?$',
  );
  routes.push({ method, re, keys, handler });
}

// ---------- shared helpers ----------
function requireAdmin(c: Ctx): void {
  if (state.setupRequired) return;
  if (!c.user) throw new HttpError(401, 'unauthorized', 'Login required');
  if (c.user.role !== 'admin') throw new HttpError(403, 'forbidden', 'Administrator rights required');
}

const publicUser = (u: StoredUser): User => {
  const { password: _pw, ...rest } = u;
  void _pw;
  return rest;
};

function publicSettings(): Settings {
  const s = structuredClone(state.settings);
  delete s.smtp.password;
  return s;
}

function sessionCookie(token: string, maxAge: number | null): string {
  return `mecofax_session=${token}; Path=/; HttpOnly; SameSite=Lax${maxAge !== null ? `; Max-Age=${maxAge}` : ''}`;
}

function login(c: Ctx, user: StoredUser, remember: boolean): void {
  const token = randomHex(24);
  const days = state.settings.security.session_days || 30;
  state.sessions.set(token, { userId: user.id, expires: Date.now() + (remember ? days * DAY : 12 * 3600_000) });
  c.res.setHeader('Set-Cookie', sessionCookie(token, remember ? days * 86400 : null));
}

const str = (v: unknown): string => (typeof v === 'string' ? v : '');
const strOrNull = (v: unknown): string | null => (typeof v === 'string' && v.trim() ? v : null);
const pdfResp = (buf: Buffer, filename: string, download: boolean) =>
  new Raw(200, buf, { 'Content-Type': 'application/pdf', 'Content-Disposition': contentDisposition(download ? 'attachment' : 'inline', filename) });
const width = (c: Ctx, def = 600) => Math.max(16, Math.min(3000, Number(c.q.get('w')) || def));

// ---------- Auth & users ----------
route('GET', '/auth/state', (c) => ({
  setup_required: state.setupRequired,
  require_login: state.settings.security.require_login,
  authenticated: state.setupRequired ? false : !!c.user,
  user: c.user ? publicUser(c.user) : null,
  version: '0.1.0-mock',
}));

route('POST', '/auth/setup', async (c) => {
  if (!state.setupRequired) throw conflict('Setup has already been completed');
  const b = await c.body<{ username?: string; password?: string; require_login?: boolean; language?: 'de' | 'en' }>();
  const username = str(b.username).trim();
  if (!username) throw validation({ username: 'required' });
  if (b.require_login && !b.password) throw validation({ password: 'required' });
  const user: StoredUser = { id: uuid(), username, display_name: null, email: null, role: 'admin', language: b.language ?? null, created_at: nowIso(), password: b.password || null };
  state.users.push(user);
  state.settings.security.require_login = !!b.require_login;
  if (b.language === 'de' || b.language === 'en') state.settings.general.language = b.language;
  state.setupRequired = false;
  login(c, user, true);
  addLog('info', 'mecofax::auth', `Initial setup completed, admin "${username}" created`);
  return publicUser(user);
});

route('POST', '/auth/login', async (c) => {
  const b = await c.body<{ username?: string; password?: string; remember?: boolean }>();
  await sleep(300);
  const u = state.users.find((x) => x.username.toLowerCase() === str(b.username).trim().toLowerCase());
  if (!u || (u.password ?? '') !== str(b.password)) {
    addLog('warn', 'mecofax::auth', `Failed login for "${str(b.username)}"`);
    throw new HttpError(401, 'invalid_credentials', 'Invalid username or password');
  }
  login(c, u, !!b.remember);
  return publicUser(u);
});

route('POST', '/auth/logout', (c) => {
  if (c.sessionToken) state.sessions.delete(c.sessionToken);
  c.res.setHeader('Set-Cookie', sessionCookie('', 0));
  return noContent();
});

route('GET', '/auth/me', (c) => {
  if (!c.user) throw new HttpError(401, 'unauthorized', 'Login required');
  return publicUser(c.user);
});

route('PUT', '/auth/me', async (c) => {
  if (!c.user) throw new HttpError(401, 'unauthorized', 'Login required');
  const b = await c.body<{ display_name?: string | null; email?: string | null; language?: 'de' | 'en' | null }>();
  if ('display_name' in b) c.user.display_name = strOrNull(b.display_name);
  if ('email' in b) {
    if (b.email && !/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(b.email)) throw validation({ email: 'invalid' });
    c.user.email = strOrNull(b.email);
  }
  if ('language' in b) c.user.language = b.language === 'de' || b.language === 'en' ? b.language : null;
  return publicUser(c.user);
});

route('POST', '/auth/me/password', async (c) => {
  if (!c.user) throw new HttpError(401, 'unauthorized', 'Login required');
  const b = await c.body<{ current_password?: string; new_password?: string }>();
  if ((c.user.password ?? '') !== str(b.current_password)) throw validation({ current_password: 'invalid' });
  if (str(b.new_password).length < 4) throw validation({ new_password: 'too_short' });
  c.user.password = str(b.new_password);
  return noContent();
});

route('GET', '/users', (c) => {
  requireAdmin(c);
  return paginate(state.users.map(publicUser), c.q);
});

route('POST', '/users', async (c) => {
  requireAdmin(c);
  const b = await c.body<{ username?: string; password?: string; display_name?: string; email?: string; role?: 'admin' | 'user' }>();
  const username = str(b.username).trim();
  const fields: Record<string, string> = {};
  if (!username) fields.username = 'required';
  else if (state.users.some((u) => u.username.toLowerCase() === username.toLowerCase())) fields.username = 'taken';
  if (!str(b.password)) fields.password = 'required';
  if (b.email && !/^[^@\s]+@[^@\s]+$/.test(b.email)) fields.email = 'invalid';
  if (Object.keys(fields).length) throw validation(fields);
  const u: StoredUser = { id: uuid(), username, display_name: strOrNull(b.display_name), email: strOrNull(b.email), role: b.role === 'admin' ? 'admin' : 'user', language: null, created_at: nowIso(), password: str(b.password) };
  state.users.push(u);
  return publicUser(u);
});

route('PUT', '/users/:id', async (c) => {
  requireAdmin(c);
  const u = state.users.find((x) => x.id === c.p.id);
  if (!u) throw notFound('User');
  const b = await c.body<{ username?: string; password?: string; display_name?: string; email?: string; role?: 'admin' | 'user' }>();
  if (b.username !== undefined) {
    const n = str(b.username).trim();
    if (!n) throw validation({ username: 'required' });
    if (state.users.some((x) => x.id !== u.id && x.username.toLowerCase() === n.toLowerCase())) throw validation({ username: 'taken' });
    u.username = n;
  }
  if (b.role && b.role !== u.role) {
    if (u.role === 'admin' && state.users.filter((x) => x.role === 'admin').length <= 1) throw conflict('Cannot remove the last administrator', 'last_admin');
    u.role = b.role;
  }
  if ('display_name' in b) u.display_name = strOrNull(b.display_name);
  if ('email' in b) u.email = strOrNull(b.email);
  if (b.password) u.password = b.password;
  return publicUser(u);
});

route('DELETE', '/users/:id', (c) => {
  requireAdmin(c);
  const u = state.users.find((x) => x.id === c.p.id);
  if (!u) throw notFound('User');
  if (u.role === 'admin' && state.users.filter((x) => x.role === 'admin').length <= 1) throw conflict('Cannot delete the last administrator', 'last_admin');
  state.users = state.users.filter((x) => x.id !== u.id);
  for (const [k, s] of state.sessions) if (s.userId === u.id) state.sessions.delete(k);
  return noContent();
});

route('GET', '/tokens', (c) => {
  const uid = c.user?.id;
  const items = state.tokens.filter((t) => t.user_id === uid).map(({ secret: _s, user_id: _u, ...t }) => t);
  return paginate(items, c.q);
});

route('POST', '/tokens', async (c) => {
  if (!c.user) throw new HttpError(401, 'unauthorized', 'Login required');
  const b = await c.body<{ name?: string; expires_at?: string | null }>();
  const name = str(b.name).trim();
  if (!name) throw validation({ name: 'required' });
  if (b.expires_at && Number.isNaN(Date.parse(b.expires_at))) throw validation({ expires_at: 'invalid' });
  const secret = 'mfx_' + randomHex(16);
  const t = { id: uuid(), user_id: c.user.id, name, prefix: secret.slice(0, 8), secret, created_at: nowIso(), last_used_at: null, expires_at: b.expires_at ?? null };
  state.tokens.push(t);
  const { secret: _s, user_id: _u, ...pub } = t;
  return { ...pub, token: secret };
});

route('DELETE', '/tokens/:id', (c) => {
  const t = state.tokens.find((x) => x.id === c.p.id && x.user_id === c.user?.id);
  if (!t) throw notFound('Token');
  state.tokens = state.tokens.filter((x) => x !== t);
  return noContent();
});

// ---------- Settings ----------
route('GET', '/settings', () => publicSettings());
route('GET', '/settings/managed', () => ({ paths: state.managed }));

route('PATCH', '/settings', async (c) => {
  requireAdmin(c);
  const patch = await c.body<Record<string, unknown>>();
  const changedManaged = leafPaths(patch).filter((p) => state.managed.some((m) => p === m || p.startsWith(m + '.')) && JSON.stringify(getPath(patch, p)) !== JSON.stringify(getPath(state.settings, p)));
  if (changedManaged.length) throw new HttpError(409, 'managed_by_config', 'This setting is fixed by the config file', { paths: changedManaged });
  const next = deepMerge(structuredClone(state.settings), patch) as Settings;
  const fields: Record<string, string> = {};
  if (!/^[0-9+ ]{0,20}$/.test(next.general.station_id)) fields['general.station_id'] = next.general.station_id.length > 20 ? 'too_long' : 'invalid';
  if (!['de', 'en'].includes(next.general.language)) fields['general.language'] = 'invalid';
  if (next.general.email && !/^[^@\s]+@[^@\s]+$/.test(next.general.email)) fields['general.email'] = 'invalid';
  if (next.sip.rtp_port_min >= next.sip.rtp_port_max) fields['sip.rtp_port_max'] = 'invalid';
  if (next.fax.retries < 0 || next.fax.retries > 20) fields['fax.retries'] = 'out_of_range';
  if (next.fax.default_threshold < 0 || next.fax.default_threshold > 255) fields['fax.default_threshold'] = 'out_of_range';
  if (next.fax.max_concurrent_sends < 1 || next.fax.max_concurrent_sends > 8) fields['fax.max_concurrent_sends'] = 'out_of_range';
  if (!['system', 'light', 'dark'].includes(next.ui.theme)) fields['ui.theme'] = 'invalid';
  if (Object.keys(fields).length) throw validation(fields);
  const smtpPatch = (patch.smtp ?? {}) as { password?: string };
  if (typeof smtpPatch.password === 'string') next.smtp.password_set = smtpPatch.password.length > 0;
  delete next.smtp.password;
  next.fax.cover_logo = state.settings.fax.cover_logo;
  state.settings = next;
  addLog('info', 'mecofax::settings', `Settings updated: ${leafPaths(patch).join(', ')}`);
  return publicSettings();
});

route('POST', '/settings/cover-logo', async (c) => {
  requireAdmin(c);
  const parts = await c.parts();
  const f = parts.find((p) => p.filename !== null);
  if (!f) throw validation({ file: 'required' });
  if (f.data.length > 5 * 1024 * 1024) throw new HttpError(413, 'payload_too_large', 'Logo must be smaller than 5 MB');
  const mime = f.contentType && f.contentType.startsWith('image/') ? f.contentType : mimeFromName(f.filename ?? '');
  if (!mime || !/^image\/(png|jpeg|gif|webp|svg\+xml)$/.test(mime)) throw new HttpError(415, 'unsupported_file', 'Logo must be PNG, JPEG, GIF, WebP or SVG');
  state.coverLogo = { mime, data: f.data };
  state.settings.fax.cover_logo = true;
  return { ok: true };
});
route('GET', '/settings/cover-logo', () => {
  if (!state.coverLogo) throw notFound('Logo');
  return new Raw(200, state.coverLogo.data, { 'Content-Type': state.coverLogo.mime, 'Cache-Control': 'no-cache' });
});
route('DELETE', '/settings/cover-logo', (c) => {
  requireAdmin(c);
  state.coverLogo = null;
  state.settings.fax.cover_logo = false;
  return noContent();
});

route('POST', '/settings/smtp/test', async (c) => {
  const b = await c.body<{ to?: string }>();
  await sleep(900);
  if (!b.to || !b.to.includes('@')) throw validation({ to: 'invalid' });
  if (!state.settings.smtp.host) return { ok: false, message: 'SMTP host is not configured' };
  if (/fail/i.test(state.settings.smtp.host)) return { ok: false, message: `Connection to ${state.settings.smtp.host}:${state.settings.smtp.port} refused` };
  return { ok: true, message: `Test email sent to ${b.to}` };
});

// ---------- SIP ----------
type AccountInput = Partial<SipAccount> & { password?: string };

function normalizeAccount(b: AccountInput, existing?: SipAccount): SipAccount {
  const fields: Record<string, string> = {};
  if (!str(b.name).trim()) fields.name = 'required';
  if (!str(b.registrar).trim()) fields.registrar = 'required';
  if (!str(b.username).trim()) fields.username = 'required';
  const numbers: FaxNumber[] = (Array.isArray(b.numbers) ? b.numbers : []).map((n, i) => {
    if (!str(n.number).trim()) fields[`numbers.${i}.number`] = 'required';
    if (n.station_id && !/^[0-9+ ]{0,20}$/.test(n.station_id)) fields[`numbers.${i}.station_id`] = 'invalid';
    return {
      id: n.id || uuid(),
      number: str(n.number).trim(),
      label: str(n.label),
      receive: n.receive !== false,
      send: n.send !== false,
      default_send: !!n.default_send,
      outgoing_caller_id: strOrNull(n.outgoing_caller_id),
      dial_prefix: strOrNull(n.dial_prefix),
      station_id: strOrNull(n.station_id),
      inbox_label: strOrNull(n.inbox_label),
      forward_rule_ids: Array.isArray(n.forward_rule_ids) ? n.forward_rule_ids : [],
    };
  });
  if (Object.keys(fields).length) throw validation(fields);
  const id = existing?.id ?? uuid();
  const pwSet = typeof b.password === 'string' && b.password.length > 0;
  if (pwSet) state.accountPasswords.set(id, b.password as string);
  return {
    id,
    name: str(b.name).trim(),
    enabled: b.enabled !== false,
    registrar: str(b.registrar).trim(),
    outbound_proxy: strOrNull(b.outbound_proxy),
    transport: b.transport === 'tcp' ? 'tcp' : 'udp',
    username: str(b.username).trim(),
    auth_username: strOrNull(b.auth_username),
    password_set: pwSet || (existing?.password_set ?? false),
    domain: strOrNull(b.domain),
    register: b.register !== false,
    register_expires: Number(b.register_expires) || 300,
    codecs: Array.isArray(b.codecs) && b.codecs.length ? b.codecs.filter((x) => x === 'pcma' || x === 'pcmu') : ['pcma', 'pcmu'],
    t38: b.t38 === 'off' || b.t38 === 'initiate' ? b.t38 : 'accept',
    numbers,
    managed: existing?.managed ?? false,
  };
}

function fixDefaultSender(preferred?: SipAccount): void {
  const all = state.accounts.flatMap((a) => a.numbers);
  const prefDefault = preferred?.numbers.find((n) => n.default_send);
  if (prefDefault) for (const n of all) n.default_send = n === prefDefault;
  else {
    const defs = all.filter((n) => n.default_send);
    defs.slice(1).forEach((n) => (n.default_send = false));
  }
  if (!all.some((n) => n.default_send)) {
    const first = all.find((n) => n.send);
    if (first) first.default_send = true;
  }
}

route('GET', '/sip/accounts', (c) => paginate(state.accounts, c.q));
route('POST', '/sip/accounts', async (c) => {
  requireAdmin(c);
  const acc = normalizeAccount(await c.body<AccountInput>());
  state.accounts.push(acc);
  fixDefaultSender(acc);
  simulateRegistration(acc);
  addLog('info', 'mecofax::sip', `SIP account "${acc.name}" created`);
  return acc;
});
route('GET', '/sip/accounts/:id', (c) => state.accounts.find((a) => a.id === c.p.id) ?? (() => { throw notFound('SIP account'); })());
route('PUT', '/sip/accounts/:id', async (c) => {
  requireAdmin(c);
  const i = state.accounts.findIndex((a) => a.id === c.p.id);
  if (i < 0) throw notFound('SIP account');
  if (state.accounts[i].managed) throw new HttpError(409, 'managed_by_config', 'This account is defined in the config file');
  const acc = normalizeAccount(await c.body<AccountInput>(), state.accounts[i]);
  state.accounts[i] = acc;
  fixDefaultSender(acc);
  simulateRegistration(acc);
  return acc;
});
route('DELETE', '/sip/accounts/:id', (c) => {
  requireAdmin(c);
  const acc = state.accounts.find((a) => a.id === c.p.id);
  if (!acc) throw notFound('SIP account');
  if (acc.managed) throw new HttpError(409, 'managed_by_config', 'This account is defined in the config file');
  state.accounts = state.accounts.filter((a) => a !== acc);
  state.status = state.status.filter((s) => s.account_id !== acc.id);
  fixDefaultSender();
  emit('registration', state.status);
  return noContent();
});
route('GET', '/sip/status', (): AccountStatus[] => state.status);
route('GET', '/sip/presets', () => presets);
route('GET', '/numbers', () => allNumbers());

// ---------- Uploads ----------
const IMAGE_MIME: Record<string, string> = { png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', bmp: 'image/bmp', tif: 'image/tiff', tiff: 'image/tiff' };
function mimeFromName(name: string): string | null {
  const ext = name.split('.').pop()?.toLowerCase() ?? '';
  if (ext === 'svg') return 'image/svg+xml';
  return IMAGE_MIME[ext] ?? (ext === 'pdf' ? 'application/pdf' : ext === 'txt' ? 'text/plain' : null);
}

function makeUpload(part: Part): StoredUpload {
  const filename = part.filename || 'upload';
  const ext = filename.split('.').pop()?.toLowerCase() ?? '';
  const mime = (part.contentType ?? '').toLowerCase();
  const err = (status: number, code: string, message: string) => new HttpError(status, code, message, { filename });
  if (part.data.length > 50 * 1024 * 1024) throw err(413, 'payload_too_large', `${filename} is larger than 50 MB`);
  let doc: SourceDoc;
  if (ext === 'pdf' || mime === 'application/pdf') {
    if (!part.data.subarray(0, 1024).toString('latin1').includes('%PDF')) throw err(422, 'invalid_document', `${filename} is not a valid PDF`);
    if (part.data.toString('latin1').includes('/Encrypt')) throw err(422, 'encrypted_document', `${filename} is password protected`);
    doc = { kind: 'pdf', filename, mime: 'application/pdf', data: part.data, pages: countPdfPages(part.data) };
  } else if (IMAGE_MIME[ext] || mime.startsWith('image/')) {
    const m = IMAGE_MIME[ext] ?? mime;
    if (m === 'image/svg+xml') throw err(415, 'unsupported_file', `${filename}: SVG is not supported`);
    doc = { kind: 'image', filename, mime: m, data: part.data, pages: 1 };
    if (m === 'image/tiff') doc.synthetic = { style: 'generic', seed: hashStr(filename), sender: OUR_SENDER, subject: filename };
  } else if (ext === 'txt' || mime.startsWith('text/plain')) {
    const n = Math.max(1, Math.ceil(textLines(part.data).length / TEXT_LINES_PER_PAGE));
    doc = { kind: 'text', filename, mime: 'text/plain', data: part.data, pages: n };
  } else {
    throw err(415, 'unsupported_file', `${filename}: unsupported file type`);
  }
  const u: StoredUpload = { id: uuid(), filename, kind: doc.kind, size: part.data.length, source_pages: doc.pages, created_at: nowIso(), doc };
  return u;
}

async function uploadParts(c: Ctx): Promise<StoredUpload[]> {
  const parts = (await c.parts()).filter((p) => p.filename !== null && (p.name === 'file' || p.name === 'files' || p.name === 'file[]'));
  if (!parts.length) throw validation({ file: 'required' }, 'No file uploaded');
  const ups = parts.map(makeUpload); // throws on first bad file
  for (const u of ups) state.uploads.set(u.id, u);
  addLog('info', 'mecofax::render', `Uploaded ${ups.map((u) => `${u.filename} (${u.source_pages} p.)`).join(', ')}`);
  return ups;
}

const pubUpload = (u: StoredUpload) => {
  const { doc: _d, ...rest } = u;
  return rest;
};

route('POST', '/uploads', async (c) => (await uploadParts(c)).map(pubUpload));
route('GET', '/uploads/:id', (c) => {
  const u = state.uploads.get(c.p.id);
  if (!u) throw notFound('Upload');
  return pubUpload(u);
});
route('GET', '/uploads/:id/original', (c) => {
  const u = state.uploads.get(c.p.id);
  if (!u) throw notFound('Upload');
  const data = u.doc.data.length ? u.doc.data : mockDocumentPdf(u.filename, u.source_pages);
  return new Raw(200, data, { 'Content-Type': u.doc.data.length ? u.doc.mime : 'application/pdf', 'Content-Disposition': contentDisposition('inline', u.filename) });
});

function pageOpts(q: URLSearchParams, base?: Partial<PageOpts>): PageOpts {
  const s = state.settings.fax;
  const num = (k: string, d: number) => (q.has(k) && q.get(k) !== '' && !Number.isNaN(Number(q.get(k))) ? Number(q.get(k)) : d);
  const dither = q.get('dither') ?? base?.dither ?? s.default_dither;
  const fit = q.get('fit') ?? base?.fit ?? s.default_fit;
  const res = q.get('resolution') ?? base?.resolution ?? s.default_resolution;
  const ar = q.get('auto_rotate');
  return {
    dither: dither === 'floyd_steinberg' || dither === 'ordered' ? dither : 'threshold',
    threshold: num('threshold', base?.threshold ?? s.default_threshold),
    brightness: num('brightness', base?.brightness ?? 0),
    contrast: num('contrast', base?.contrast ?? 0),
    fit: fit === 'width' || fit === 'actual' ? fit : 'contain',
    auto_rotate: ar === null ? (base?.auto_rotate ?? s.default_auto_rotate) : ar === 'true' || ar === '1',
    resolution: res === 'standard' || res === 'super_fine' ? res : 'fine',
  };
}
const rot = (v: string | null | undefined) => (v === '90' || v === '180' || v === '270' ? v : '0');

route('GET', '/uploads/:id/pages/:n/preview.png', (c) => {
  const u = state.uploads.get(c.p.id);
  if (!u) throw notFound('Upload');
  const n = Number(c.p.n);
  if (!Number.isInteger(n) || n < 0 || n >= u.source_pages) throw notFound('Page');
  return svgResp(uploadPageSvg(u.doc, n, pageOpts(c.q), rot(c.q.get('rotation')), width(c, 300)));
});

// ---------- Drafts ----------
interface DocLike {
  recipients: Recipient[];
  from_number_id: string | null;
  subject: string;
  cover: { enabled: boolean; message: string };
  items: DraftItem[];
  options: Draft['options'];
}
type PageRef = { kind: 'cover' } | { kind: 'page'; item_index: number; item: DraftItem };

function pageRefs(d: DocLike): PageRef[] {
  const out: PageRef[] = [];
  if (d.cover.enabled) out.push({ kind: 'cover' });
  d.items.forEach((item, item_index) => out.push({ kind: 'page', item_index, item }));
  return out;
}

function renderTemplate(tpl: string, vars: Record<string, string>): [string, string, string] {
  const parts = tpl.split('|');
  while (parts.length < 3) parts.push('');
  const r = (s: string) => s.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? vars[k] : m));
  return [r(parts[0]), r(parts[1]), r(parts.slice(2).join('|'))];
}

function headerFor(d: DocLike, page: number, total: number): [string, string, string] | null {
  const enabled = d.options.header ?? state.settings.fax.header_enabled;
  if (!enabled) return null;
  const g = state.settings.general;
  const num = findNumber(d.from_number_id);
  const rc = d.recipients[0];
  return renderTemplate(state.settings.fax.header_template, {
    date: formatDate(Date.now(), g.date_format, g.time_zone),
    station_name: g.station_name,
    station_id: num?.station_id || g.station_id,
    recipient: rc ? rc.name || rc.company || rc.number : '',
    recipient_number: rc?.number ?? '',
    subject: d.subject,
    page: String(page),
    pages: String(total),
    page_label: g.language === 'de' ? 'Seite' : 'Page',
  });
}

function renderDocPage(d: DocLike, i: number, w: number): string {
  const refs = pageRefs(d);
  const ref = refs[i];
  if (!ref) throw notFound('Page');
  const header = headerFor(d, i + 1, refs.length);
  const g = state.settings.general;
  if (ref.kind === 'cover') {
    const rc = d.recipients[0] ?? { name: '', company: '', number: '' };
    const num = findNumber(d.from_number_id);
    return coverPageSvg(
      {
        lang: g.language,
        logo: state.coverLogo,
        logoFlag: state.settings.fax.cover_logo,
        to: { name: rc.name, company: rc.company, number: rc.number },
        from: { name: g.station_name, company: g.company, station_id: num?.station_id || g.station_id, email: g.email },
        date: formatDate(Date.now(), g.date_format, g.time_zone),
        pages: refs.length,
        subject: d.subject,
        message: d.cover.message,
      },
      w,
      header,
    );
  }
  const u = state.uploads.get(ref.item.upload_id);
  if (!u) throw notFound('Upload');
  const o = pageOpts(new URLSearchParams(), { ...d.options });
  return finalPageSvg(u.doc, Math.min(ref.item.source_page, u.source_pages - 1), o, rot(ref.item.rotation), w, header);
}

function newDraft(partial: Partial<Draft> = {}): Draft {
  const now = nowIso();
  const d: Draft = {
    id: uuid(),
    created_at: now,
    updated_at: now,
    recipients: [],
    from_number_id: null,
    subject: '',
    cover: { enabled: state.settings.fax.cover_page_default, message: '' },
    items: [],
    options: draftDefaults(),
    schedule_at: null,
  };
  applyDraft(d, partial);
  return d;
}

function applyDraft(d: Draft, b: Partial<Draft>): void {
  if (Array.isArray(b.recipients)) d.recipients = b.recipients.map((r) => ({ number: str(r.number), name: str(r.name), company: str(r.company), contact_id: r.contact_id ?? null }));
  if ('from_number_id' in b) d.from_number_id = b.from_number_id ?? null;
  if (typeof b.subject === 'string') d.subject = b.subject;
  if (b.cover) d.cover = { enabled: !!b.cover.enabled, message: str(b.cover.message) };
  if (Array.isArray(b.items)) d.items = b.items.map((it) => ({ upload_id: it.upload_id, source_page: Number(it.source_page) || 0, rotation: rot(it.rotation) }));
  if (b.options) d.options = { ...d.options, ...b.options };
  if ('schedule_at' in b) d.schedule_at = b.schedule_at ?? null;
}

function getDraft(id: string): Draft {
  const d = state.drafts.find((x) => x.id === id);
  if (!d) throw notFound('Draft');
  return d;
}

route('POST', '/drafts', async (c) => {
  const d = newDraft(await c.body<Partial<Draft>>());
  state.drafts.unshift(d);
  return d;
});
route('GET', '/drafts', (c) => paginate([...state.drafts].sort((a, b) => b.updated_at.localeCompare(a.updated_at)), c.q));
route('GET', '/drafts/:id', (c) => getDraft(c.p.id));
route('PUT', '/drafts/:id', async (c) => {
  const d = getDraft(c.p.id);
  const b = await c.body<Partial<Draft>>();
  const fresh = newDraft();
  fresh.id = d.id;
  fresh.created_at = d.created_at;
  fresh.cover = { enabled: false, message: '' };
  applyDraft(fresh, b);
  fresh.updated_at = nowIso();
  Object.assign(d, fresh);
  return d;
});
route('DELETE', '/drafts/:id', (c) => {
  getDraft(c.p.id);
  state.drafts = state.drafts.filter((x) => x.id !== c.p.id);
  return noContent();
});
route('POST', '/drafts/:id/uploads', async (c) => {
  const d = getDraft(c.p.id);
  const ups = await uploadParts(c);
  for (const u of ups) for (let p = 0; p < u.source_pages; p++) d.items.push({ upload_id: u.id, source_page: p, rotation: '0' });
  d.updated_at = nowIso();
  return d;
});
route('GET', '/drafts/:id/render', (c) => {
  const d = getDraft(c.p.id);
  const v = hashStr(d.updated_at + JSON.stringify(d.options) + JSON.stringify(state.settings.fax) + JSON.stringify(state.settings.general)).toString(36);
  const refs = pageRefs(d);
  return {
    pages: refs.map((r, index) => ({
      index,
      kind: r.kind,
      ...(r.kind === 'page' ? { item_index: r.item_index } : {}),
      preview_url: `/api/v1/drafts/${d.id}/pages/${index}/preview.png?v=${v}`,
    })),
    page_count: refs.length,
  };
});
route('GET', '/drafts/:id/pages/:i/preview.png', (c) => svgResp(renderDocPage(getDraft(c.p.id), Number(c.p.i), width(c, 600))));
route('GET', '/drafts/:id/pdf', (c) => {
  const d = getDraft(c.p.id);
  return pdfResp(docPdf(d, d.subject || 'Fax'), `${sanitizeFilename(d.subject || 'Fax')}.pdf`, c.q.get('download') === '1');
});

function docPdf(d: DocLike, title: string): Buffer {
  const refs = pageRefs(d);
  const pages: PdfPage[] = refs.map((r, i) => ({
    lines: [
      { text: title, size: 18, bold: true },
      { text: `MecoFax mock - page ${i + 1}/${refs.length}`, size: 12 },
      { text: r.kind === 'cover' ? `Cover page for ${d.recipients[0]?.name || d.recipients[0]?.number || ''}` : `Source: ${state.uploads.get(r.item.upload_id)?.filename ?? '?'}, page ${r.item.source_page + 1}, rotation ${r.item.rotation}°` },
      ...(r.kind === 'cover' ? d.cover.message.split('\n').map((t) => ({ text: t })) : []),
    ],
    rects: [[40, 40, 515, 762]],
  }));
  return buildPdf(pages.length ? pages : [{ lines: [{ text: 'Empty' }] }], title);
}

route('POST', '/drafts/:id/send', async (c) => {
  const d = getDraft(c.p.id);
  const fields: Record<string, string> = {};
  if (!d.recipients.length) fields.recipients = 'required';
  else if (d.recipients.some((r) => digits(r.number).length < 3)) fields.recipients = 'invalid_number';
  if (!d.items.length && !d.cover.enabled) fields.items = 'required';
  if (d.items.some((it) => !state.uploads.has(it.upload_id))) fields.items = 'invalid';
  if (d.from_number_id && !allNumbers().some((n) => n.id === d.from_number_id && n.send)) fields.from_number_id = 'invalid';
  if (!allNumbers().length) fields.from_number_id = 'no_sender';
  if (Object.keys(fields).length) throw validation(fields);
  const now = Date.now();
  const scheduled = d.schedule_at && Date.parse(d.schedule_at) > now + 5000 ? d.schedule_at : null;
  const pages = pageRefs(d).length;
  const jobs: Job[] = d.recipients.map((r) => {
    const job: Job = {
      id: uuid(),
      created_at: iso(now),
      updated_at: iso(now),
      created_by: c.user?.id ?? 'admin',
      recipient: { ...r, contact_id: r.contact_id ?? contactByNumber(r.number)?.id ?? null },
      from_number_id: d.from_number_id ?? findNumber(null)?.id ?? null,
      subject: d.subject,
      pages,
      status: scheduled ? 'scheduled' : 'queued',
      scheduled_at: scheduled,
      next_attempt_at: null,
      attempts: [],
      progress: null,
      pages_sent: 0,
      completed_at: null,
    };
    const doc: JobDoc = { items: structuredClone(d.items), options: { ...d.options }, cover: { ...d.cover }, subject: d.subject };
    state.jobDocs.set(job.id, doc);
    if (job.recipient.contact_id) {
      const ct = state.contacts.find((x) => x.id === job.recipient.contact_id);
      if (ct) ct.last_used_at = iso(now);
    }
    return job;
  });
  state.jobs.unshift(...jobs);
  state.drafts = state.drafts.filter((x) => x.id !== d.id);
  addLog('info', 'mecofax::jobs', `${jobs.length} job(s) ${scheduled ? 'scheduled' : 'queued'} (${pages} page(s) each)`);
  for (const j of jobs) emit('job', j);
  emitCounts();
  return { jobs };
});

// ---------- Jobs ----------
function getJob(id: string): Job {
  const j = state.jobs.find((x) => x.id === id);
  if (!j) throw notFound('Job');
  return j;
}
function jobDocLike(j: Job): DocLike {
  const doc = state.jobDocs.get(j.id) ?? { items: [], options: draftDefaults(), cover: { enabled: true, message: '' }, subject: j.subject };
  return { recipients: [j.recipient], from_number_id: j.from_number_id, subject: doc.subject, cover: doc.cover, items: doc.items, options: doc.options };
}
const ACTIVE: JobStatus[] = ['scheduled', 'queued', 'sending', 'retry_wait'];

route('GET', '/jobs', (c) => {
  const statuses = (c.q.get('status') ?? '').split(',').map((s) => s.trim()).filter(Boolean);
  const q = (c.q.get('q') ?? '').trim().toLowerCase();
  const qd = digits(q);
  const { from, to } = dateRange(c.q);
  let items = state.jobs.filter((j) => {
    if (statuses.length && !statuses.includes(j.status)) return false;
    const t = Date.parse(j.created_at);
    if (t < from || t > to) return false;
    if (q) {
      const hay = `${j.recipient.name} ${j.recipient.company} ${j.recipient.number} ${j.subject}`.toLowerCase();
      if (!hay.includes(q) && !(qd.length >= 3 && digits(j.recipient.number).includes(qd))) return false;
    }
    return true;
  });
  items = items.sort((a, b) => b.created_at.localeCompare(a.created_at));
  return paginate(items, c.q);
});
route('GET', '/jobs/:id', (c) => getJob(c.p.id));
route('POST', '/jobs/:id/cancel', (c) => {
  const j = getJob(c.p.id);
  if (!ACTIVE.includes(j.status)) throw conflict(`Job cannot be cancelled in state ${j.status}`);
  if (j.status === 'sending') cancelRunning(j);
  else {
    j.status = 'cancelled';
    j.next_attempt_at = null;
    j.completed_at = nowIso();
    j.updated_at = nowIso();
    emitJob(j);
  }
  return j;
});
route('POST', '/jobs/:id/retry', (c) => {
  const j = getJob(c.p.id);
  if (j.status !== 'failed' && j.status !== 'cancelled' && j.status !== 'retry_wait') throw conflict(`Job cannot be retried in state ${j.status}`);
  j.status = 'queued';
  j.next_attempt_at = null;
  j.completed_at = null;
  j.updated_at = nowIso();
  emitJob(j);
  return j;
});
route('POST', '/jobs/:id/resend', (c) => {
  const j = getJob(c.p.id);
  const doc = jobDocLike(j);
  const d = newDraft({ recipients: [{ ...j.recipient }], from_number_id: j.from_number_id, subject: j.subject, cover: { ...doc.cover }, items: structuredClone(doc.items), options: { ...doc.options } });
  state.drafts.unshift(d);
  return d;
});
route('DELETE', '/jobs/:id', (c) => {
  const j = getJob(c.p.id);
  if (ACTIVE.includes(j.status)) throw conflict('Active jobs cannot be deleted; cancel first');
  state.jobs = state.jobs.filter((x) => x !== j);
  state.jobDocs.delete(j.id);
  emitCounts();
  return noContent();
});
route('GET', '/jobs/:id/pdf', (c) => {
  const j = getJob(c.p.id);
  const name = `${formatDate(Date.parse(j.created_at), 'yyyy-MM-dd_HH-mm', state.settings.general.time_zone)}_${sanitizeFilename(j.recipient.name || j.recipient.number)}_${j.pages}p.pdf`;
  return pdfResp(docPdf(jobDocLike(j), j.subject || 'Fax'), name, c.q.get('download') === '1');
});
route('GET', '/jobs/:id/pages/:i/preview.png', (c) => {
  const j = getJob(c.p.id);
  return svgResp(renderDocPage(jobDocLike(j), Number(c.p.i), width(c, 600)));
});
route('GET', '/jobs/:id/report.pdf', (c) => {
  const j = getJob(c.p.id);
  const g = state.settings.general;
  const tz = g.time_zone;
  const lines: PdfPage['lines'] = [
    { text: g.language === 'de' ? 'Sendebericht' : 'Transmission report', size: 22, bold: true },
    { text: `${g.station_name} · ${g.station_id}`, size: 12 },
    { text: ' ' },
    { text: `${g.language === 'de' ? 'Empfänger' : 'Recipient'}: ${j.recipient.name || ''} ${j.recipient.company ? `(${j.recipient.company})` : ''}` },
    { text: `${g.language === 'de' ? 'Nummer' : 'Number'}: ${j.recipient.number}` },
    { text: `${g.language === 'de' ? 'Betreff' : 'Subject'}: ${j.subject}` },
    { text: `Status: ${j.status.toUpperCase()}  ·  ${j.pages_sent}/${j.pages}` },
    { text: ' ' },
  ];
  for (const a of j.attempts) {
    lines.push({ text: `#${a.number}  ${formatDate(Date.parse(a.started_at), 'dd.MM.yyyy HH:mm:ss', tz)}  ${a.result ?? '-'}  ${a.duration_secs}s  ${a.info.remote_id ?? ''}  ${a.info.bit_rate ?? ''} ${a.info.transport ?? ''}`, size: 10 });
  }
  return pdfResp(buildPdf([{ lines, rects: [[56, 120, 200, 280]] }], 'Report'), `report_${j.id.slice(0, 8)}.pdf`, c.q.get('download') === '1');
});

// ---------- Inbox ----------
function getFax(id: string): Fax {
  const f = state.faxes.find((x) => x.id === id);
  if (!f) throw notFound('Fax');
  return f;
}
function faxUpdated(f: Fax): void {
  emit('fax_updated', f);
  emitCounts();
}
function faxFilename(f: Fax, ext: string): string {
  const d = formatDate(Date.parse(f.received_at), 'yyyy-MM-dd_HH-mm', state.settings.general.time_zone);
  return `${d}_${sanitizeFilename(callerDisplay(f))}_${f.pages}p.${ext}`;
}

route('POST', '/faxes/bulk', async (c) => {
  const b = await c.body<{ ids?: string[]; action?: string }>();
  const ids = new Set(Array.isArray(b.ids) ? b.ids : []);
  const acts = ['read', 'unread', 'archive', 'unarchive', 'delete', 'star', 'unstar'];
  if (!b.action || !acts.includes(b.action)) throw validation({ action: 'invalid' });
  const hit = state.faxes.filter((f) => ids.has(f.id));
  if (b.action === 'delete') state.faxes = state.faxes.filter((f) => !ids.has(f.id));
  for (const f of hit) {
    if (b.action === 'read') f.read = true;
    if (b.action === 'unread') f.read = false;
    if (b.action === 'archive') f.archived = true;
    if (b.action === 'unarchive') f.archived = false;
    if (b.action === 'star') f.starred = true;
    if (b.action === 'unstar') f.starred = false;
    if (b.action !== 'delete') emit('fax_updated', f);
  }
  emitCounts();
  return { ok: true, affected: hit.length };
});

route('GET', '/faxes', (c) => {
  const folder = c.q.get('folder') ?? 'inbox';
  const unread = boolParam(c.q, 'unread');
  const starred = boolParam(c.q, 'starred');
  const numberId = c.q.get('number_id');
  const label = c.q.get('label');
  const status = (c.q.get('status') ?? '').split(',').filter(Boolean);
  const q = (c.q.get('q') ?? '').trim().toLowerCase();
  const qd = digits(q);
  const { from, to } = dateRange(c.q);
  const items = state.faxes
    .filter((f) => {
      if (folder === 'inbox' && f.archived) return false;
      if (folder === 'archive' && !f.archived) return false;
      if (unread === true && f.read) return false;
      if (unread === false && !f.read) return false;
      if (starred === true && !f.starred) return false;
      if (numberId && f.number_id !== numberId) return false;
      if (label && f.label !== label) return false;
      if (status.length && !status.includes(f.status)) return false;
      const t = Date.parse(f.received_at);
      if (t < from || t > to) return false;
      if (q) {
        const hay = `${f.caller_number} ${f.caller_name ?? ''} ${f.remote_id ?? ''} ${f.note} ${f.contact?.name ?? ''} ${f.contact?.company ?? ''} ${f.label ?? ''}`.toLowerCase();
        if (!hay.includes(q) && !(qd.length >= 3 && (digits(f.caller_number).includes(qd) || digits(f.remote_id ?? '').includes(qd)))) return false;
      }
      return true;
    })
    .sort((a, b) => b.received_at.localeCompare(a.received_at))
    // Like the server: the protocol log and per-page details only come with GET /faxes/:id.
    .map((f) => ({ ...f, info: { ...f.info, log: undefined, pages: undefined } }));
  return { ...paginate(items, c.q), unread_count: counts().unread };
});
route('GET', '/faxes/:id', (c) => {
  const f = getFax(c.p.id);
  if (!f.read && state.settings.receive.mark_read_on_open && c.q.get('peek') !== '1' && c.q.get('peek') !== 'true') {
    f.read = true;
    faxUpdated(f);
  }
  return f;
});
route('PATCH', '/faxes/:id', async (c) => {
  const f = getFax(c.p.id);
  const b = await c.body<Partial<Fax>>();
  if (typeof b.read === 'boolean') f.read = b.read;
  if (typeof b.archived === 'boolean') f.archived = b.archived;
  if (typeof b.starred === 'boolean') f.starred = b.starred;
  if ('label' in b) f.label = strOrNull(b.label);
  if (typeof b.note === 'string') f.note = b.note;
  faxUpdated(f);
  return f;
});
route('DELETE', '/faxes/:id', (c) => {
  getFax(c.p.id);
  state.faxes = state.faxes.filter((x) => x.id !== c.p.id);
  emitCounts();
  return noContent();
});
route('GET', '/faxes/:id/pdf', (c) => {
  const f = getFax(c.p.id);
  const pdf = mockDocumentPdf(`Fax ${callerDisplay(f)}`, f.pages, [`From: ${f.caller_number}`, `Received: ${f.received_at}`, `Remote ID: ${f.remote_id ?? '-'}`]);
  return pdfResp(pdf, faxFilename(f, 'pdf'), c.q.get('download') === '1');
});
route('GET', '/faxes/:id/tiff', (c) => {
  const f = getFax(c.p.id);
  // Minimal (empty) little-endian TIFF header — enough for a download test.
  const tiff = Buffer.from([0x49, 0x49, 0x2a, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
  return new Raw(200, tiff, { 'Content-Type': 'image/tiff', 'Content-Disposition': contentDisposition(c.q.get('download') === '0' ? 'inline' : 'attachment', faxFilename(f, 'tif')) });
});
route('GET', '/faxes/:id/pages/:i/preview.png', (c) => {
  const f = getFax(c.p.id);
  const i = Number(c.p.i);
  if (!Number.isInteger(i) || i < 0 || i >= f.pages) throw notFound('Page');
  const meta = state.faxMeta.get(f.id) ?? { style: 'letter' as const, seed: hashStr(f.id), sender: { name: callerDisplay(f), fax: f.caller_number }, station: f.caller_name ?? '' };
  const g = state.settings.general;
  const date = formatDate(Date.parse(f.received_at) - 30_000, 'dd.MM.yyyy HH:mm', g.time_zone);
  return svgResp(
    receivedPageSvg({
      w: width(c, 600),
      spec: { style: meta.style, seed: meta.seed, sender: meta.sender, page: i + 1, pages: f.pages, subject: meta.subject, recipient: { name: g.company || g.station_name, line2: OUR_SENDER.line2, city: OUR_SENDER.city } },
      header: [`${date}  ${meta.station || ''}`.trim(), f.remote_id ?? '', `S. ${i + 1}/${f.pages}`],
      partial: f.status === 'partial' && i === f.pages - 1,
    }),
  );
});
route('POST', '/faxes/:id/forward', async (c) => {
  const f = getFax(c.p.id);
  const b = await c.body<{ rule_id?: string; email?: string }>();
  await sleep(600);
  let entry: Fax['forwarding'][number];
  if (b.rule_id) {
    const r = state.rules.find((x) => x.id === b.rule_id);
    if (!r) throw notFound('Forwarding rule');
    const target = r.action.type === 'email' ? r.action.to.join(', ') : r.action.type === 'folder' ? `${r.action.path}/${faxFilename(f, 'pdf')}` : r.action.url;
    entry = { rule_id: r.id, rule_name: r.name, status: 'ok', message: target, at: nowIso() };
  } else if (b.email) {
    if (!/^[^@\s]+@[^@\s]+$/.test(b.email)) throw validation({ email: 'invalid' });
    if (!state.settings.smtp.host) return { ok: false, message: 'SMTP is not configured' };
    entry = { rule_id: '', rule_name: `E-Mail ${b.email}`, status: 'ok', message: b.email, at: nowIso() };
  } else throw validation({ rule_id: 'required' });
  f.forwarding.push(entry);
  faxUpdated(f);
  return { ok: true, message: `Forwarded to ${entry.message}` };
});
route('POST', '/faxes/:id/reply', (c) => {
  const f = getFax(c.p.id);
  const ct = f.contact ? state.contacts.find((x) => x.id === f.contact?.id) : contactByNumber(f.caller_number);
  const d = newDraft({
    recipients: [{ number: f.caller_number, name: ct?.name ?? f.caller_name ?? '', company: ct?.company ?? '', contact_id: ct?.id ?? null }],
    subject: '',
    from_number_id: allNumbers().find((n) => n.id === f.number_id && n.send)?.id ?? null,
  });
  state.drafts.unshift(d);
  return d;
});

// ---------- Phonebook ----------
function sortContacts(list: Contact[]): Contact[] {
  return [...list].sort((a, b) => (a.favorite === b.favorite ? (a.name || a.company).localeCompare(b.name || b.company, 'de') : a.favorite ? -1 : 1));
}
function contactInput(b: Partial<Contact>, existing?: Contact): Contact {
  const fields: Record<string, string> = {};
  const name = str(b.name).trim();
  const company = str(b.company).trim();
  if (!name && !company) fields.name = 'required';
  const nums = (Array.isArray(b.fax_numbers) ? b.fax_numbers : []).map((n) => ({ label: str(n.label), number: str(n.number).trim() })).filter((n) => n.number || n.label);
  nums.forEach((n, i) => {
    if (digits(n.number).length < 3) fields[`fax_numbers.${i}.number`] = 'invalid_number';
  });
  if (b.email && !/^[^@\s]+@[^@\s]+$/.test(b.email)) fields.email = 'invalid';
  if (Object.keys(fields).length) throw validation(fields);
  const now = nowIso();
  return {
    id: existing?.id ?? uuid(),
    name,
    company,
    fax_numbers: nums,
    phone: str(b.phone),
    email: str(b.email),
    notes: str(b.notes),
    favorite: !!b.favorite,
    created_at: existing?.created_at ?? now,
    updated_at: now,
    last_used_at: existing?.last_used_at ?? null,
  };
}
function relinkFaxes(): void {
  for (const f of state.faxes) {
    const ct = contactByNumber(f.caller_number);
    f.contact = ct ? { id: ct.id, name: ct.name, company: ct.company } : null;
  }
}

route('GET', '/contacts/lookup', (c) => ({ contact: contactByNumber(c.q.get('number') ?? '') ?? null }));
route('GET', '/contacts/search', (c) => {
  const q = (c.q.get('q') ?? '').trim().toLowerCase();
  const qd = digits(q);
  const nq = normalizeNumber(q);
  const out: { contact_id: string; name: string; company: string; label: string; number: string }[] = [];
  for (const ct of sortContacts(state.contacts)) {
    const textHit = !q || `${ct.name} ${ct.company}`.toLowerCase().includes(q);
    for (const n of ct.fax_numbers) {
      const numHit = qd.length >= 2 && (digits(n.number).includes(qd) || normalizeNumber(n.number).includes(nq));
      if (textHit || numHit) out.push({ contact_id: ct.id, name: ct.name, company: ct.company, label: n.label, number: n.number });
    }
  }
  // most recently used first among non-favorites is a nice touch
  return out.slice(0, 10);
});
route('GET', '/contacts/export', (c) => {
  const fmt = c.q.get('format') === 'csv' ? 'csv' : 'vcf';
  const list = sortContacts(state.contacts);
  if (fmt === 'csv') {
    const escv = (s: string) => (/[;"\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s);
    const rows = ['name;company;fax_label;fax_number;phone;email;notes;favorite'];
    for (const ct of list) {
      const nums = ct.fax_numbers.length ? ct.fax_numbers : [{ label: '', number: '' }];
      for (const n of nums) rows.push([ct.name, ct.company, n.label, n.number, ct.phone, ct.email, ct.notes, ct.favorite ? '1' : '0'].map(escv).join(';'));
    }
    return new Raw(200, '\ufeff' + rows.join('\r\n') + '\r\n', { 'Content-Type': 'text/csv; charset=utf-8', 'Content-Disposition': contentDisposition('attachment', 'mecofax-telefonbuch.csv') });
  }
  const e = (s: string) => s.replace(/\\/g, '\\\\').replace(/[,;]/g, (m) => '\\' + m).replace(/\n/g, '\\n');
  let out = '';
  for (const ct of list) {
    out += 'BEGIN:VCARD\r\nVERSION:3.0\r\n';
    out += `FN:${e(ct.name || ct.company)}\r\n`;
    out += `N:${e(ct.name.split(' ').slice(-1)[0] ?? '')};${e(ct.name.split(' ').slice(0, -1).join(' '))};;;\r\n`;
    if (ct.company) out += `ORG:${e(ct.company)}\r\n`;
    for (const n of ct.fax_numbers) out += `TEL;TYPE=FAX,WORK${n.label ? `;X-LABEL=${e(n.label)}` : ''}:${n.number}\r\n`;
    if (ct.phone) out += `TEL;TYPE=VOICE,WORK:${ct.phone}\r\n`;
    if (ct.email) out += `EMAIL;TYPE=INTERNET:${ct.email}\r\n`;
    if (ct.notes) out += `NOTE:${e(ct.notes)}\r\n`;
    out += 'END:VCARD\r\n';
  }
  return new Raw(200, out, { 'Content-Type': 'text/vcard; charset=utf-8', 'Content-Disposition': contentDisposition('attachment', 'mecofax-telefonbuch.vcf') });
});

interface Imported {
  name: string;
  company: string;
  fax: { label: string; number: string }[];
  phone: string;
  email: string;
  notes: string;
}

function parseVcf(s: string): Imported[] {
  const out: Imported[] = [];
  const unfolded = s.replace(/\r?\n[ \t]/g, '');
  for (const card of unfolded.split(/BEGIN:VCARD/i).slice(1)) {
    const c: Imported = { name: '', company: '', fax: [], phone: '', email: '', notes: '' };
    for (const line of card.split(/\r?\n/)) {
      const i = line.indexOf(':');
      if (i < 0) continue;
      const head = line.slice(0, i).toUpperCase();
      const val = line.slice(i + 1).replace(/\\([,;\\])/g, '$1').replace(/\\n/gi, '\n').trim();
      const key = head.split(';')[0].replace(/^ITEM\d+\./, '');
      if (key === 'FN') c.name = val;
      else if (key === 'ORG') c.company = val.split(';')[0];
      else if (key === 'TEL') {
        if (/FAX/.test(head)) c.fax.push({ label: /HOME/.test(head) ? 'Privat' : 'Fax', number: val });
        else if (!c.phone) c.phone = val;
      } else if (key === 'EMAIL' && !c.email) c.email = val;
      else if (key === 'NOTE') c.notes = val;
      else if (key === 'N' && !c.name) {
        const [last, first] = val.split(';');
        c.name = [first, last].filter(Boolean).join(' ');
      }
    }
    out.push(c);
  }
  return out;
}

function splitCsvLine(line: string, sep: string): string[] {
  const out: string[] = [];
  let cur = '';
  let q = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (q) {
      if (ch === '"' && line[i + 1] === '"') {
        cur += '"';
        i++;
      } else if (ch === '"') q = false;
      else cur += ch;
    } else if (ch === '"') q = true;
    else if (ch === sep) {
      out.push(cur);
      cur = '';
    } else cur += ch;
  }
  out.push(cur);
  return out.map((s) => s.trim());
}

function parseCsv(s: string): Imported[] {
  const lines = s.replace(/^\ufeff/, '').split(/\r?\n/).filter((l) => l.trim());
  if (!lines.length) return [];
  const sep = (lines[0].match(/;/g)?.length ?? 0) >= (lines[0].match(/,/g)?.length ?? 0) ? ';' : ',';
  const head = splitCsvLine(lines[0], sep).map((h) => h.toLowerCase().replace(/[^a-zäöü]/g, ''));
  const idx = (...names: string[]) => head.findIndex((h) => names.includes(h));
  const iName = idx('name', 'kontakt', 'vollständigername', 'displayname');
  const iFirst = idx('vorname', 'firstname');
  const iLast = idx('nachname', 'lastname');
  const iCompany = idx('company', 'firma', 'organisation', 'organization', 'unternehmen');
  const iFax = idx('fax', 'faxnumber', 'faxnummer', 'telefax', 'fax_number'.replace(/_/g, ''), 'faxgeschäftlich', 'businessfax');
  const iLabel = idx('faxlabel', 'label', 'bezeichnung');
  const iPhone = idx('phone', 'telefon', 'telephone', 'telefongeschäftlich');
  const iEmail = idx('email', 'mail', 'emailadresse');
  const iNotes = idx('notes', 'notiz', 'notizen', 'bemerkung');
  const map = new Map<string, Imported>();
  const out: Imported[] = [];
  for (const line of lines.slice(1)) {
    const v = splitCsvLine(line, sep);
    const get = (i: number) => (i >= 0 ? (v[i] ?? '') : '');
    const name = get(iName) || [get(iFirst), get(iLast)].filter(Boolean).join(' ');
    const key = `${name}|${get(iCompany)}`.toLowerCase();
    let c = map.get(key);
    if (!c) {
      c = { name, company: get(iCompany), fax: [], phone: get(iPhone), email: get(iEmail), notes: get(iNotes) };
      map.set(key, c);
      out.push(c);
    }
    for (const num of get(iFax).split(/\s*[|,]\s*/).filter(Boolean)) c.fax.push({ label: get(iLabel) || 'Fax', number: num });
  }
  return out;
}

function parseFritzXml(s: string): Imported[] {
  const out: Imported[] = [];
  const dec = (x: string) => x.replace(/<!\[CDATA\[(.*?)\]\]>/gs, '$1').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&apos;/g, "'").trim();
  for (const m of s.matchAll(/<contact>([\s\S]*?)<\/contact>/gi)) {
    const body = m[1];
    const name = dec(/<realName>([\s\S]*?)<\/realName>/i.exec(body)?.[1] ?? '');
    const c: Imported = { name, company: '', fax: [], phone: '', email: '', notes: '' };
    for (const n of body.matchAll(/<number([^>]*)>([\s\S]*?)<\/number>/gi)) {
      const type = /type="([^"]*)"/i.exec(n[1])?.[1] ?? '';
      const num = dec(n[2]);
      if (!num) continue;
      if (/fax/i.test(type)) c.fax.push({ label: /home/i.test(type) ? 'Privat' : 'Fax', number: num });
      else if (!c.phone) c.phone = num;
    }
    const email = /<email[^>]*>([\s\S]*?)<\/email>/i.exec(body);
    if (email) c.email = dec(email[1]);
    out.push(c);
  }
  return out;
}

route('POST', '/contacts/import', async (c) => {
  const parts = await c.parts();
  const file = parts.find((p) => p.filename !== null);
  if (!file) throw validation({ file: 'required' });
  const mode = field(parts, 'mode') ?? c.q.get('mode') ?? 'merge';
  const text = file.data.toString('utf8');
  const name = (file.filename ?? '').toLowerCase();
  let list: Imported[];
  if (name.endsWith('.vcf') || /BEGIN:VCARD/i.test(text)) list = parseVcf(text);
  else if (name.endsWith('.xml') || /<phonebooks?|<contact>/i.test(text)) list = parseFritzXml(text);
  else if (name.endsWith('.csv') || name.endsWith('.txt')) list = parseCsv(text);
  else throw new HttpError(415, 'unsupported_file', 'Expected a vCard (.vcf), CSV or FRITZ!Box XML phonebook');
  if (mode === 'replace') state.contacts = [];
  let imported = 0;
  let updated = 0;
  let skipped = 0;
  const now = nowIso();
  for (const it of list) {
    if ((!it.name && !it.company) || !it.fax.length) {
      skipped++;
      continue;
    }
    const existing = state.contacts.find((x) => x.name.toLowerCase() === it.name.toLowerCase() && (x.company.toLowerCase() === it.company.toLowerCase() || !it.company || !x.company));
    if (existing) {
      let changed = false;
      for (const f of it.fax) {
        if (!existing.fax_numbers.some((n) => normalizeNumber(n.number) === normalizeNumber(f.number))) {
          existing.fax_numbers.push(f);
          changed = true;
        }
      }
      for (const k of ['company', 'phone', 'email', 'notes'] as const) {
        if (!existing[k] && it[k]) {
          existing[k] = it[k];
          changed = true;
        }
      }
      if (changed) {
        existing.updated_at = now;
        updated++;
      } else skipped++;
    } else {
      state.contacts.push({ id: uuid(), name: it.name, company: it.company, fax_numbers: it.fax, phone: it.phone, email: it.email, notes: it.notes, favorite: false, created_at: now, updated_at: now, last_used_at: null });
      imported++;
    }
  }
  relinkFaxes();
  addLog('info', 'mecofax::phonebook', `Import (${mode}): ${imported} imported, ${updated} updated, ${skipped} skipped`);
  return { imported, updated, skipped };
});

route('GET', '/contacts', (c) => {
  const q = (c.q.get('q') ?? '').trim().toLowerCase();
  const qd = digits(q);
  const fav = boolParam(c.q, 'favorite');
  const items = sortContacts(state.contacts).filter((ct) => {
    if (fav === true && !ct.favorite) return false;
    if (!q) return true;
    if (`${ct.name} ${ct.company} ${ct.email} ${ct.notes}`.toLowerCase().includes(q)) return true;
    return qd.length >= 2 && ct.fax_numbers.some((n) => digits(n.number).includes(qd));
  });
  return paginate(items, c.q);
});
route('POST', '/contacts', async (c) => {
  const ct = contactInput(await c.body<Partial<Contact>>());
  state.contacts.push(ct);
  relinkFaxes();
  return ct;
});
route('GET', '/contacts/:id', (c) => state.contacts.find((x) => x.id === c.p.id) ?? (() => { throw notFound('Contact'); })());
route('PUT', '/contacts/:id', async (c) => {
  const i = state.contacts.findIndex((x) => x.id === c.p.id);
  if (i < 0) throw notFound('Contact');
  const ct = contactInput(await c.body<Partial<Contact>>(), state.contacts[i]);
  state.contacts[i] = ct;
  relinkFaxes();
  return ct;
});
route('DELETE', '/contacts/:id', (c) => {
  if (!state.contacts.some((x) => x.id === c.p.id)) throw notFound('Contact');
  state.contacts = state.contacts.filter((x) => x.id !== c.p.id);
  relinkFaxes();
  return noContent();
});

// ---------- Forwarding ----------
function ruleInput(b: Partial<ForwardRule>, existing?: ForwardRule): ForwardRule {
  const fields: Record<string, string> = {};
  if (!str(b.name).trim()) fields.name = 'required';
  const a = b.action;
  if (!a || !['folder', 'email', 'webhook'].includes(a.type)) fields['action.type'] = 'required';
  else if (a.type === 'folder') {
    if (!str(a.path).trim()) fields['action.path'] = 'required';
    else if (!state.folders.some((f) => a.path === f.path || a.path.startsWith(f.path + '/'))) fields['action.path'] = 'not_allowed';
    else if (state.folders.some((f) => !f.writable && (a.path === f.path || a.path.startsWith(f.path + '/')))) fields['action.path'] = 'not_writable';
    if (!str(a.filename_template).trim()) fields['action.filename_template'] = 'required';
  } else if (a.type === 'email') {
    if (!Array.isArray(a.to) || !a.to.length) fields['action.to'] = 'required';
    else if (a.to.some((x) => !/^[^@\s]+@[^@\s]+$/.test(x))) fields['action.to'] = 'invalid';
  } else if (a.type === 'webhook') {
    if (!/^https?:\/\/.+/.test(str(a.url))) fields['action.url'] = 'invalid';
  }
  if (b.applies_to === 'numbers' && !(b.number_ids ?? []).length) fields.number_ids = 'required';
  if (Object.keys(fields).length) throw validation(fields);
  return {
    id: existing?.id ?? uuid(),
    name: str(b.name).trim(),
    enabled: b.enabled !== false,
    applies_to: b.applies_to === 'numbers' ? 'numbers' : 'all',
    number_ids: Array.isArray(b.number_ids) ? b.number_ids : [],
    only_successful: !!b.only_successful,
    action: a as ForwardRule['action'],
    delete_after_forward: !!b.delete_after_forward,
    mark_read: !!b.mark_read,
  };
}

route('GET', '/forwarding/folders', () => state.folders);
route('GET', '/forwarding', (c) => paginate(state.rules, c.q));
route('POST', '/forwarding', async (c) => {
  requireAdmin(c);
  const r = ruleInput(await c.body<Partial<ForwardRule>>());
  state.rules.push(r);
  return r;
});
route('GET', '/forwarding/:id', (c) => state.rules.find((x) => x.id === c.p.id) ?? (() => { throw notFound('Forwarding rule'); })());
route('PUT', '/forwarding/:id', async (c) => {
  requireAdmin(c);
  const i = state.rules.findIndex((x) => x.id === c.p.id);
  if (i < 0) throw notFound('Forwarding rule');
  state.rules[i] = ruleInput(await c.body<Partial<ForwardRule>>(), state.rules[i]);
  return state.rules[i];
});
route('DELETE', '/forwarding/:id', (c) => {
  requireAdmin(c);
  if (!state.rules.some((x) => x.id === c.p.id)) throw notFound('Forwarding rule');
  state.rules = state.rules.filter((x) => x.id !== c.p.id);
  for (const a of state.accounts) for (const n of a.numbers) n.forward_rule_ids = n.forward_rule_ids.filter((x) => x !== c.p.id);
  return noContent();
});

function expandForwardTemplate(tpl: string, vars: Record<string, string>, ms: number): string {
  return tpl.replace(/\{(\w+)(?::([^}]+))?\}/g, (m, k: string, fmt?: string) => {
    if (k === 'date') return formatDate(ms, fmt || 'yyyy-MM-dd_HH-mm', state.settings.general.time_zone);
    return k in vars ? vars[k] : m;
  });
}

route('POST', '/forwarding/:id/test', async (c) => {
  const r = state.rules.find((x) => x.id === c.p.id);
  if (!r) throw notFound('Forwarding rule');
  await sleep(1000);
  const now = Date.now();
  const vars = { caller: '03012345678', caller_name: 'MUSTERFIRMA', caller_display: 'Musterfirma GmbH', called: '0305557788', number_label: 'Büro', remote_id: '+49 30 12345678', pages: '2', id: 'test' };
  const a = r.action;
  if (a.type === 'folder') {
    const folder = state.folders.find((f) => a.path === f.path || a.path.startsWith(f.path + '/'));
    if (!folder?.writable) return { ok: false, message: `${a.path}: Permission denied` };
    const sub = a.create_subdirs ? expandForwardTemplate(a.create_subdirs, vars, now) + '/' : '';
    const file = sanitizeFilename(expandForwardTemplate(a.filename_template, vars, now));
    const exts = a.format === 'both' ? ['pdf', 'tif'] : [a.format === 'tiff' ? 'tif' : 'pdf'];
    return { ok: true, message: `Wrote ${exts.map((e) => `${a.path}/${sub}${file}.${e}`).join(', ')}` };
  }
  if (a.type === 'email') {
    if (!state.settings.smtp.host) return { ok: false, message: 'SMTP is not configured' };
    return { ok: true, message: `Sent "${expandForwardTemplate(a.subject_template, vars, now)}" to ${a.to.join(', ')}` };
  }
  if (/fail|invalid|localhost:1/.test(a.url)) return { ok: false, message: `${a.method} ${a.url}: connection refused` };
  return { ok: true, message: `${a.method} ${a.url} → 200 OK` };
});

// ---------- Journal ----------
function journalFiltered(c: Ctx): JournalEntry[] {
  const dir = c.q.get('direction');
  const results = (c.q.get('result') ?? '').split(',').filter(Boolean);
  const q = (c.q.get('q') ?? '').trim().toLowerCase();
  const qd = digits(q);
  const { from, to } = dateRange(c.q);
  return state.journal
    .filter((e) => {
      if (dir && e.direction !== dir) return false;
      if (results.length) {
        const ok = results.some((r) => (r === 'failed' ? e.result !== 'ok' : e.result === r));
        if (!ok) return false;
      }
      const t = Date.parse(e.at);
      if (t < from || t > to) return false;
      if (q) {
        const hay = `${e.number} ${e.name ?? ''} ${e.local_number ?? ''} ${e.detail ?? ''}`.toLowerCase();
        if (!hay.includes(q) && !(qd.length >= 3 && digits(e.number).includes(qd))) return false;
      }
      return true;
    })
    .sort((a, b) => b.at.localeCompare(a.at));
}
route('GET', '/journal', (c) => paginate(journalFiltered(c), c.q));
route('GET', '/journal/export.csv', (c) => {
  const tz = state.settings.general.time_zone;
  const escv = (s: string) => (/[;"\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s);
  const rows = ['Zeitpunkt;Richtung;Nummer;Name;Eigene Nummer;Seiten;Dauer (s);Ergebnis;Detail;Gegenstelle;Bitrate;Übertragung'];
  for (const e of journalFiltered(c)) {
    rows.push(
      [formatDate(Date.parse(e.at), 'dd.MM.yyyy HH:mm:ss', tz), e.direction === 'in' ? 'Eingang' : 'Ausgang', e.number, e.name ?? '', e.local_number ?? '', String(e.pages), String(e.duration_secs), e.result, e.detail ?? '', e.info.remote_id ?? '', e.info.bit_rate ? String(e.info.bit_rate) : '', e.info.transport ?? '']
        .map(escv)
        .join(';'),
    );
  }
  return new Raw(200, '\ufeff' + rows.join('\r\n') + '\r\n', { 'Content-Type': 'text/csv; charset=utf-8', 'Content-Disposition': contentDisposition('attachment', `mecofax-journal-${new Date().toISOString().slice(0, 10)}.csv`) });
});

// ---------- Dashboard & system ----------
function localDay(ms: number): string {
  return formatDate(ms, 'yyyy-MM-dd', state.settings.general.time_zone);
}
route('GET', '/dashboard', (): Dashboard => {
  const today = localDay(Date.now());
  const isToday = (ts: string | null) => !!ts && localDay(Date.parse(ts)) === today;
  const stats: DayStat[] = [];
  for (let i = 29; i >= 0; i--) {
    const ms = Date.now() - i * DAY;
    const date = localDay(ms);
    const dow = new Date(ms).getDay();
    const weekend = dow === 0 || dow === 6;
    const r = rng(hashStr(date));
    const base = state.faxes.length || state.jobs.length ? 1 : 0;
    const received = state.faxes.filter((f) => localDay(Date.parse(f.received_at)) === date).length + (i > 20 && base ? Math.floor(r() * (weekend ? 2 : 6)) : 0);
    const sent = state.jobs.filter((j) => j.status === 'sent' && j.completed_at && localDay(Date.parse(j.completed_at)) === date).length + (i > 12 && base ? Math.floor(r() * (weekend ? 1 : 5)) : 0);
    const failed = state.jobs.filter((j) => j.status === 'failed' && j.completed_at && localDay(Date.parse(j.completed_at)) === date).length + (i > 12 && base && r() > 0.8 ? 1 : 0);
    stats.push({ date, received, sent, failed });
  }
  const cnt = counts();
  return {
    unread: cnt.unread,
    inbox_today: state.faxes.filter((f) => isToday(f.received_at)).length,
    sent_today: state.jobs.filter((j) => j.status === 'sent' && isToday(j.completed_at)).length,
    failed_today: state.jobs.filter((j) => j.status === 'failed' && isToday(j.completed_at)).length,
    active: state.jobs.filter((j) => j.status === 'sending'),
    queued: cnt.queued,
    registrations: state.status,
    recent_faxes: state.faxes.filter((f) => !f.archived).slice(0, 5),
    recent_jobs: [...state.jobs].sort((a, b) => b.updated_at.localeCompare(a.updated_at)).slice(0, 5),
    stats_30d: stats,
  };
});

route('GET', '/system', () => ({
  version: '0.1.0-mock',
  uptime_secs: Math.round((Date.now() - state.startedAt) / 1000),
  data_dir: '/data',
  disk_free_bytes: 48_318_382_080,
  db_size_bytes: 2_400_000 + state.faxes.length * 9_000 + state.jobs.length * 4_000 + state.journal.length * 600,
  active_calls: state.jobs.filter((j) => j.status === 'sending').length,
  config_file: '/etc/mecofax/mecofax.toml',
}));

const LEVELS = ['trace', 'debug', 'info', 'warn', 'error'];
route('GET', '/system/logs', (c) => {
  const min = Math.max(0, LEVELS.indexOf(c.q.get('level') ?? 'info'));
  const limit = Math.min(5000, Math.max(1, Number(c.q.get('limit')) || 500));
  const q = (c.q.get('q') ?? '').toLowerCase();
  const items = state.logs.filter((l) => LEVELS.indexOf(l.level) >= min && (!q || `${l.target} ${l.message}`.toLowerCase().includes(q)));
  return items.slice(-limit);
});

route('POST', '/system/test-call', async (c) => {
  requireAdmin(c);
  const b = await c.body<{ account_id?: string; number?: string }>();
  const acc = state.accounts.find((a) => a.id === b.account_id) ?? (b.account_id ? undefined : state.accounts[0]);
  if (!acc) throw validation({ account_id: 'required' });
  if (digits(str(b.number)).length < 3) throw validation({ number: 'invalid_number' });
  addLog('info', 'mecofax::test', `Test call via "${acc.name}" to ${b.number}`);
  await sleep(2500);
  const st = state.status.find((s) => s.account_id === acc.id);
  if (st?.registration.state !== 'registered') return { ok: false, message: 'SIP account is not registered', info: { registration: st?.registration.state ?? 'unknown' } };
  if (digits(str(b.number)).endsWith('13')) return { ok: false, message: 'No fax machine answered', info: { sip_code: 200, ced_detected: false } };
  if (digits(str(b.number)).endsWith('0')) return { ok: false, message: 'Busy (486 Busy Here)', info: { sip_code: 486 } };
  return { ok: true, message: 'A fax machine answered (CED/DIS detected)', info: { remote_id: str(b.number), bit_rate: 14400, ecm: true, t38: acc.t38 !== 'off' } };
});

// ---------- dev helpers ----------
route('POST', '/__mock/receive', () => ({ ok: simulateIncoming() }));
route('POST', '/__mock/registration', async (c) => {
  const b = await c.body<{ state?: 'registered' | 'failed' | 'registering' | 'disabled'; reason?: string; account_id?: string }>();
  const id = b.account_id ?? state.accounts[0]?.id;
  if (!id) throw notFound('SIP account');
  setRegistrationState(id, b.state ?? 'registered', b.reason);
  return state.status;
});

void addClient;
void HANDLED;
