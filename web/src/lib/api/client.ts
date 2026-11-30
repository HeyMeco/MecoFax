import type { ApiErrorBody, ListResponse } from './types';

export const API_BASE = '/api/v1';

export class ApiError extends Error {
  status: number;
  code: string;
  details?: ApiErrorBody['error']['details'];
  constructor(status: number, code: string, message: string, details?: ApiErrorBody['error']['details']) {
    super(message);
    this.status = status;
    this.code = code;
    this.details = details;
  }
  get fields(): Record<string, string> {
    return (this.details?.fields as Record<string, string>) ?? {};
  }
}

type Listener = (code: string) => void;
let unauthorizedListener: Listener | null = null;
let networkListener: ((ok: boolean) => void) | null = null;

export function onUnauthorized(fn: Listener) {
  unauthorizedListener = fn;
}
export function onNetworkChange(fn: (ok: boolean) => void) {
  networkListener = fn;
}

export type Query = Record<string, string | number | boolean | null | undefined | string[]>;

export function qs(query?: Query): string {
  if (!query) return '';
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(query)) {
    if (v === undefined || v === null || v === '' || v === false) continue;
    if (Array.isArray(v)) {
      if (v.length) p.set(k, v.join(','));
    } else p.set(k, String(v));
  }
  const s = p.toString();
  return s ? `?${s}` : '';
}

export function url(path: string, query?: Query): string {
  return `${API_BASE}${path}${qs(query)}`;
}

async function parseError(res: Response): Promise<ApiError> {
  let body: Partial<ApiErrorBody> | null = null;
  try {
    body = await res.json();
  } catch {
    /* not JSON */
  }
  const err = body?.error;
  const fallback =
    res.status === 401
      ? 'unauthorized'
      : res.status === 403
        ? 'forbidden'
        : res.status === 404
          ? 'not_found'
          : res.status === 413
            ? 'payload_too_large'
            : res.status === 429
              ? 'too_many_attempts'
              : 'internal';
  return new ApiError(res.status, err?.code ?? fallback, err?.message ?? res.statusText, err?.details);
}

export async function request<T>(
  method: string,
  path: string,
  body?: unknown,
  opts: { query?: Query; signal?: AbortSignal; raw?: boolean } = {},
): Promise<T> {
  let res: Response;
  const isForm = typeof FormData !== 'undefined' && body instanceof FormData;
  try {
    res = await fetch(url(path, opts.query), {
      method,
      credentials: 'same-origin',
      // X-MecoFax marks requests as coming from the UI (CSRF protection for cookie sessions).
      headers: body !== undefined && !isForm
        ? { 'Content-Type': 'application/json', Accept: 'application/json', 'X-MecoFax': '1' }
        : { Accept: 'application/json', 'X-MecoFax': '1' },
      body: body === undefined ? undefined : isForm ? (body as FormData) : JSON.stringify(body),
      signal: opts.signal,
    });
  } catch (e) {
    if ((e as Error).name === 'AbortError') throw e;
    networkListener?.(false);
    throw new ApiError(0, 'network', (e as Error).message);
  }
  networkListener?.(true);
  if (!res.ok) {
    const err = await parseError(res);
    if (res.status === 401 && !path.startsWith('/auth/')) unauthorizedListener?.(err.code);
    throw err;
  }
  if (res.status === 204) return undefined as T;
  const ct = res.headers.get('content-type') ?? '';
  if (ct.includes('application/json')) return (await res.json()) as T;
  return (await res.text()) as unknown as T;
}

export const api = {
  get: <T>(path: string, query?: Query, signal?: AbortSignal) => request<T>('GET', path, undefined, { query, signal }),
  post: <T>(path: string, body?: unknown, query?: Query) => request<T>('POST', path, body ?? {}, { query }),
  put: <T>(path: string, body: unknown) => request<T>('PUT', path, body),
  patch: <T>(path: string, body: unknown) => request<T>('PATCH', path, body),
  del: <T = void>(path: string) => request<T>('DELETE', path),
  /** Tolerates both `{items,total}` and bare array responses. */
  list: async <T>(path: string, query?: Query, signal?: AbortSignal): Promise<ListResponse<T> & Record<string, unknown>> => {
    const r = await request<ListResponse<T> | T[]>('GET', path, undefined, { query, signal });
    if (Array.isArray(r)) return { items: r, total: r.length };
    return r as ListResponse<T> & Record<string, unknown>;
  },
};

export interface UploadHandle<T> {
  promise: Promise<T>;
  abort: () => void;
}

/** Multipart upload with progress (XHR, since fetch has no upload progress). */
export function upload<T>(
  path: string,
  files: File[],
  onProgress?: (fraction: number) => void,
  extra?: Record<string, string>,
): UploadHandle<T> {
  const xhr = new XMLHttpRequest();
  const promise = new Promise<T>((resolve, reject) => {
    const form = new FormData();
    for (const f of files) form.append('file', f, f.name);
    if (extra) for (const [k, v] of Object.entries(extra)) form.append(k, v);
    xhr.open('POST', url(path));
    xhr.withCredentials = true;
    xhr.setRequestHeader('Accept', 'application/json');
    xhr.setRequestHeader('X-MecoFax', '1');
    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable) onProgress?.(e.loaded / e.total);
    };
    xhr.onload = () => {
      let body: unknown = null;
      try {
        body = JSON.parse(xhr.responseText);
      } catch {
        /* ignore */
      }
      if (xhr.status >= 200 && xhr.status < 300) {
        onProgress?.(1);
        resolve(body as T);
      } else {
        const e = (body as Partial<ApiErrorBody> | null)?.error;
        const code = e?.code ?? (xhr.status === 413 ? 'payload_too_large' : xhr.status === 415 ? 'unsupported_file' : 'internal');
        if (xhr.status === 401) unauthorizedListener?.(code);
        reject(new ApiError(xhr.status, code, e?.message ?? xhr.statusText, e?.details));
      }
    };
    xhr.onerror = () => reject(new ApiError(0, 'network', 'Network error'));
    xhr.onabort = () => reject(new ApiError(0, 'aborted', 'Aborted'));
    xhr.send(form);
  });
  return { promise, abort: () => xhr.abort() };
}

/** Download a URL as a file via a hidden link (keeps cookies). */
export function download(href: string, filename?: string) {
  const a = document.createElement('a');
  a.href = href;
  if (filename) a.download = filename;
  a.rel = 'noopener';
  document.body.appendChild(a);
  a.click();
  a.remove();
}
