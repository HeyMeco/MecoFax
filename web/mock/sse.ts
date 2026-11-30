// Server-Sent Events hub.
import type { ServerResponse } from 'node:http';

const clients = new Set<ServerResponse>();

export function addClient(res: ServerResponse): void {
  res.writeHead(200, {
    'Content-Type': 'text/event-stream; charset=utf-8',
    'Cache-Control': 'no-cache, no-transform',
    Connection: 'keep-alive',
    'X-Accel-Buffering': 'no',
  });
  res.write(': connected\n\n');
  res.write('retry: 3000\n\n');
  clients.add(res);
  const ka = setInterval(() => {
    try {
      res.write(': keep-alive\n\n');
    } catch {
      /* ignore */
    }
  }, 15_000);
  const done = () => {
    clearInterval(ka);
    clients.delete(res);
  };
  res.on('close', done);
  res.on('error', done);
}

export function emit(event: string, data: unknown): void {
  const payload = `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
  for (const c of clients) {
    try {
      c.write(payload);
    } catch {
      clients.delete(c);
    }
  }
}

export function closeAll(): void {
  for (const c of clients) {
    try {
      c.end();
    } catch {
      /* ignore */
    }
  }
  clients.clear();
}

export const clientCount = (): number => clients.size;
