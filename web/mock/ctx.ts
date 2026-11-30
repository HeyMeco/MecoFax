// Request context shared by the mock route handlers.
import type { IncomingMessage, ServerResponse } from 'node:http';
import type { StoredUser } from './data.ts';
import type { Part } from './multipart.ts';

export interface Ctx {
  req: IncomingMessage;
  res: ServerResponse;
  method: string;
  path: string; // path below /api/v1
  q: URLSearchParams;
  p: Record<string, string>;
  user: StoredUser | null;
  sessionToken: string | null;
  raw(): Promise<Buffer>;
  body<T = Record<string, unknown>>(): Promise<T>;
  parts(): Promise<Part[]>;
}

export const HANDLED = Symbol('handled');
