// Small helpers shared by the mock API.
import { randomUUID, randomBytes } from 'node:crypto';

export const uuid = (): string => randomUUID();
export const randomHex = (bytes: number): string => randomBytes(bytes).toString('hex');

export const iso = (ms: number): string => new Date(ms).toISOString().replace(/\.\d{3}Z$/, 'Z');
export const nowIso = (): string => iso(Date.now());

export const MIN = 60_000;
export const HOUR = 60 * MIN;
export const DAY = 24 * HOUR;

/** Deterministic PRNG (mulberry32). */
export function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export function hashStr(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

export function pick<T>(r: () => number, arr: readonly T[]): T {
  return arr[Math.floor(r() * arr.length) % arr.length];
}

export function esc(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

export const digits = (s: string): string => s.replace(/\D/g, '');

/** Normalize a phone number to national German form for matching: "+49 30 123" → "030123". */
export function normalizeNumber(s: string): string {
  let n = s.replace(/[^\d+]/g, '');
  if (n.startsWith('+49')) n = '0' + n.slice(3);
  else if (n.startsWith('0049')) n = '0' + n.slice(4);
  else if (n.startsWith('+')) n = '00' + n.slice(1);
  return n.replace(/\D/g, '');
}

export class HttpError extends Error {
  constructor(
    public status: number,
    public code: string,
    message: string,
    public details?: Record<string, unknown>,
  ) {
    super(message);
  }
}

export const validation = (fields: Record<string, string>, message = 'Validation failed'): HttpError =>
  new HttpError(422, 'validation', message, { fields });
export const notFound = (what = 'Resource'): HttpError => new HttpError(404, 'not_found', `${what} not found`);
export const conflict = (message: string, code = 'conflict'): HttpError => new HttpError(409, code, message);

/** A non-JSON (or non-200) response. */
export class Raw {
  constructor(
    public status: number,
    public body: Buffer | string | null,
    public headers: Record<string, string> = {},
  ) {}
}

export const noContent = (): Raw => new Raw(204, null);
export const json = (status: number, value: unknown): Raw =>
  new Raw(status, JSON.stringify(value), { 'Content-Type': 'application/json; charset=utf-8' });
export const svgResp = (svg: string): Raw =>
  new Raw(200, svg, { 'Content-Type': 'image/svg+xml; charset=utf-8', 'Cache-Control': 'no-cache' });

export function contentDisposition(kind: 'inline' | 'attachment', filename: string): string {
  const ascii = filename.normalize('NFKD').replace(/[^\x20-\x7e]/g, '_').replace(/["\\]/g, '_');
  return `${kind}; filename="${ascii}"; filename*=UTF-8''${encodeURIComponent(filename)}`;
}

export function sanitizeFilename(s: string): string {
  return s
    .replace(/[\/\\:*?"<>|\x00-\x1f]/g, '_')
    .replace(/\s+/g, '_')
    .replace(/_+/g, '_')
    .slice(0, 120);
}

export function paginate<T>(items: T[], q: URLSearchParams): { items: T[]; total: number } {
  const limit = Math.min(500, Math.max(1, Number(q.get('limit') ?? 50) || 50));
  const offset = Math.max(0, Number(q.get('offset') ?? 0) || 0);
  return { items: items.slice(offset, offset + limit), total: items.length };
}

/** Parse ?from=/?to= (RFC 3339 or YYYY-MM-DD; a date-only "to" is inclusive). */
export function dateRange(q: URLSearchParams): { from: number; to: number } {
  const parse = (v: string | null, end: boolean): number => {
    if (!v) return end ? Infinity : -Infinity;
    if (/^\d{4}-\d{2}-\d{2}$/.test(v)) {
      const [y, m, d] = v.split('-').map(Number);
      const t = new Date(y, m - 1, d).getTime();
      return end ? t + DAY - 1 : t;
    }
    const t = Date.parse(v);
    return Number.isNaN(t) ? (end ? Infinity : -Infinity) : t;
  };
  return { from: parse(q.get('from'), false), to: parse(q.get('to'), true) };
}

export function boolParam(q: URLSearchParams, name: string): boolean | undefined {
  const v = q.get(name);
  if (v === null || v === '') return undefined;
  return v === 'true' || v === '1';
}

export const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

export function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

export function deepMerge<T>(target: T, patch: unknown): T {
  if (!isObject(patch) || !isObject(target)) return target;
  const t = target as Record<string, unknown>;
  for (const [k, v] of Object.entries(patch)) {
    if (isObject(v) && isObject(t[k])) deepMerge(t[k], v);
    else t[k] = v;
  }
  return target;
}

/** Flatten an object into dotted leaf paths. */
export function leafPaths(obj: unknown, prefix = ''): string[] {
  if (!isObject(obj)) return prefix ? [prefix] : [];
  const out: string[] = [];
  for (const [k, v] of Object.entries(obj)) {
    const p = prefix ? `${prefix}.${k}` : k;
    if (isObject(v)) out.push(...leafPaths(v, p));
    else out.push(p);
  }
  return out;
}

export function getPath(obj: unknown, path: string): unknown {
  let cur: unknown = obj;
  for (const k of path.split('.')) {
    if (!isObject(cur)) return undefined;
    cur = cur[k];
  }
  return cur;
}

/** Format a timestamp with tokens dd MM yyyy yy HH mm ss in an IANA time zone. */
export function formatDate(ms: number, fmt: string, tz: string): string {
  let parts: Record<string, string> = {};
  try {
    const f = new Intl.DateTimeFormat('en-GB', {
      timeZone: tz,
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
      hour12: false,
    });
    for (const p of f.formatToParts(new Date(ms))) parts[p.type] = p.value;
  } catch {
    const d = new Date(ms);
    const p2 = (n: number) => String(n).padStart(2, '0');
    parts = {
      year: String(d.getFullYear()),
      month: p2(d.getMonth() + 1),
      day: p2(d.getDate()),
      hour: p2(d.getHours()),
      minute: p2(d.getMinutes()),
      second: p2(d.getSeconds()),
    };
  }
  if (parts.hour === '24') parts.hour = '00';
  return fmt.replace(/yyyy|yy|MM|dd|HH|mm|ss/g, (tok) => {
    switch (tok) {
      case 'yyyy':
        return parts.year;
      case 'yy':
        return parts.year.slice(-2);
      case 'MM':
        return parts.month;
      case 'dd':
        return parts.day;
      case 'HH':
        return parts.hour;
      case 'mm':
        return parts.minute;
      default:
        return parts.second;
    }
  });
}

/** Word-wrap text into lines of at most `width` characters. */
export function wrap(text: string, width: number): string[] {
  const out: string[] = [];
  for (const para of text.split(/\r?\n/)) {
    if (!para.trim()) {
      out.push('');
      continue;
    }
    let line = '';
    for (const word of para.split(/\s+/)) {
      if (!word) continue;
      if (line && line.length + 1 + word.length > width) {
        out.push(line);
        line = word;
      } else line = line ? `${line} ${word}` : word;
      while (line.length > width) {
        out.push(line.slice(0, width));
        line = line.slice(width);
      }
    }
    out.push(line);
  }
  return out;
}
