// MecoFax mock API — a Vite dev-server middleware implementing docs/API.md in memory.
// Enabled with `npm run dev:mock`; never part of the production build.
//
// Env switches:  MOCK_SETUP=1  first-run setup mode (no users, empty data)
//                MOCK_LOGIN=1  require_login = true (admin / admin, sekretariat / fax)
//                MOCK_EMPTY=1  start with empty data (no SIP account, faxes, contacts …)
//
// Dev helpers (not part of the real API):
//   POST /api/v1/__mock/receive                      simulate an incoming fax right now
//   POST /api/v1/__mock/registration {"state","reason"?,"account_id"?}  force a registration state
import type { Plugin } from 'vite';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { state, seed, type StoredUser } from './data.ts';
import { addClient, closeAll } from './sse.ts';
import { startSimulation } from './sim.ts';
import { HttpError, Raw, json, sleep } from './util.ts';
import { routes } from './routes.ts';
import { parseMultipart } from './multipart.ts';
import { HANDLED, type Ctx } from './ctx.ts';



const PUBLIC = new Set(['/auth/state', '/auth/login', '/auth/setup']);
const MAX_BODY = 210 * 1024 * 1024;

function parseCookies(h: string | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of (h ?? '').split(';')) {
    const i = part.indexOf('=');
    if (i > 0) out[part.slice(0, i).trim()] = decodeURIComponent(part.slice(i + 1).trim());
  }
  return out;
}

function resolveUser(req: IncomingMessage): { user: StoredUser | null; token: string | null } {
  const auth = req.headers.authorization;
  if (auth?.startsWith('Bearer ')) {
    const secret = auth.slice(7).trim();
    const t = state.tokens.find((x) => x.secret === secret);
    if (t && (!t.expires_at || Date.parse(t.expires_at) > Date.now())) {
      t.last_used_at = new Date().toISOString();
      return { user: state.users.find((u) => u.id === t.user_id) ?? null, token: null };
    }
  }
  const sid = parseCookies(req.headers.cookie).mecofax_session;
  if (sid) {
    const s = state.sessions.get(sid);
    if (s && s.expires > Date.now()) return { user: state.users.find((u) => u.id === s.userId) ?? null, token: sid };
  }
  return { user: null, token: null };
}

function readBody(req: IncomingMessage): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let size = 0;
    req.on('data', (c: Buffer) => {
      size += c.length;
      if (size > MAX_BODY) {
        reject(new HttpError(413, 'payload_too_large', 'Request body too large'));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on('end', () => resolve(Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

function send(res: ServerResponse, r: Raw): void {
  if (res.headersSent) return;
  res.statusCode = r.status;
  for (const [k, v] of Object.entries(r.headers)) res.setHeader(k, v);
  res.end(r.body ?? undefined);
}

function errorResp(e: unknown): Raw {
  if (e instanceof HttpError) {
    return json(e.status, { error: { code: e.code, message: e.message, ...(e.details ? { details: e.details } : {}) } });
  }
  console.error('[mock api]', e);
  return json(500, { error: { code: 'internal', message: e instanceof Error ? e.message : 'Internal error' } });
}

async function handle(req: IncomingMessage, res: ServerResponse, next: () => void): Promise<void> {
  const url = new URL(req.url ?? '/', 'http://localhost');
  if (url.pathname === '/health') return send(res, json(200, { status: 'ok' }));
  if (!url.pathname.startsWith('/api/v1/') && url.pathname !== '/api/v1') return next();
  const path = url.pathname.slice('/api/v1'.length) || '/';
  const method = (req.method ?? 'GET').toUpperCase();

  let bodyPromise: Promise<Buffer> | null = null;
  const raw = () => (bodyPromise ??= readBody(req));
  const { user: resolved, token } = resolveUser(req);
  let user = resolved;
  const requireLogin = state.settings.security.require_login && !state.setupRequired;
  if (!state.setupRequired && !requireLogin && !user) user = state.users.find((u) => u.role === 'admin') ?? null;

  const ctx: Ctx = {
    req,
    res,
    method,
    path,
    q: url.searchParams,
    p: {},
    user,
    sessionToken: token,
    raw,
    async body<T>() {
      const b = await raw();
      if (!b.length) return {} as T;
      try {
        return JSON.parse(b.toString('utf8')) as T;
      } catch {
        throw new HttpError(400, 'bad_request', 'Invalid JSON body');
      }
    },
    async parts() {
      const ct = req.headers['content-type'] ?? '';
      if (!ct.startsWith('multipart/form-data')) throw new HttpError(400, 'bad_request', 'Expected multipart/form-data');
      return parseMultipart(await raw(), ct);
    },
  };

  if (path === '/events' && method === 'GET') {
    if (requireLogin && !user) return send(res, errorResp(new HttpError(401, 'unauthorized', 'Login required')));
    addClient(res);
    return;
  }

  const isImage = /\.(png|jpg)$|\/cover-logo$/.test(path);
  const isDownload = /\.(pdf|csv)$|\/(pdf|tiff|original|export)$/.test(path);
  const delay = isImage ? 50 : isDownload ? 120 : 80 + Math.random() * 170;
  const started = Date.now();

  let result: unknown;
  try {
    if (requireLogin && !user && !PUBLIC.has(path)) throw new HttpError(401, 'unauthorized', 'Login required');
    let matched = false;
    for (const r of routes) {
      if (r.method !== method) continue;
      const m = r.re.exec(path);
      if (!m) continue;
      ctx.p = {};
      r.keys.forEach((k, i) => (ctx.p[k] = decodeURIComponent(m[i + 1])));
      matched = true;
      result = await r.handler(ctx);
      break;
    }
    if (!matched) {
      const anyMethod = routes.some((r) => r.re.test(path));
      throw anyMethod ? new HttpError(405, 'method_not_allowed', `${method} not allowed on ${path}`) : new HttpError(404, 'not_found', `No route ${method} ${path}`);
    }
  } catch (e) {
    result = errorResp(e);
  }
  if (result === HANDLED) return;
  const wait = delay - (Date.now() - started);
  if (wait > 0) await sleep(wait);
  if (result instanceof Raw) return send(res, result);
  if (result === undefined) return send(res, new Raw(204, null));
  send(res, json(200, result));
}

export function mockApi(): Plugin {
  return {
    name: 'mecofax-mock-api',
    apply: 'serve',
    configureServer(server) {
      seed();
      const stop = startSimulation();
      server.middlewares.use((req, res, next) => {
        handle(req, res, next).catch((e) => send(res, errorResp(e)));
      });
      server.httpServer?.on('close', () => {
        stop();
        closeAll();
      });
      const mode = state.setupRequired ? 'setup' : state.settings.security.require_login ? 'login (admin/admin)' : 'open';
      server.config.logger.info(`  \x1b[35m➜\x1b[0m  MecoFax mock API active (/api/v1, mode: ${mode})`);
    },
  };
}
