// Minimal multipart/form-data parser (enough for the mock).

export interface Part {
  name: string;
  filename: string | null;
  contentType: string | null;
  data: Buffer;
}

function param(header: string, key: string): string | null {
  const star = new RegExp(`${key}\\*=([^;]+)`, 'i').exec(header);
  if (star) {
    const v = star[1].trim().replace(/^"|"$/g, '');
    const m = /^[^']*'[^']*'(.*)$/.exec(v);
    try {
      return decodeURIComponent(m ? m[1] : v);
    } catch {
      return v;
    }
  }
  const quoted = new RegExp(`${key}="((?:[^"\\\\]|\\\\.)*)"`, 'i').exec(header);
  if (quoted) return quoted[1].replace(/\\(.)/g, '$1');
  const plain = new RegExp(`${key}=([^;\\s]+)`, 'i').exec(header);
  return plain ? plain[1] : null;
}

export function parseMultipart(body: Buffer, contentType: string): Part[] {
  const boundary = param(contentType, 'boundary');
  if (!boundary) return [];
  const delim = Buffer.from(`--${boundary}`);
  const parts: Part[] = [];
  let pos = body.indexOf(delim);
  while (pos !== -1) {
    let start = pos + delim.length;
    // final boundary "--"
    if (body[start] === 0x2d && body[start + 1] === 0x2d) break;
    if (body[start] === 0x0d && body[start + 1] === 0x0a) start += 2;
    const next = body.indexOf(delim, start);
    if (next === -1) break;
    let end = next;
    if (body[end - 2] === 0x0d && body[end - 1] === 0x0a) end -= 2;
    const chunk = body.subarray(start, end);
    const headerEnd = chunk.indexOf('\r\n\r\n');
    if (headerEnd !== -1) {
      const headerText = chunk.subarray(0, headerEnd).toString('utf8');
      const data = chunk.subarray(headerEnd + 4);
      let disposition = '';
      let ctype: string | null = null;
      for (const line of headerText.split('\r\n')) {
        const i = line.indexOf(':');
        if (i < 0) continue;
        const k = line.slice(0, i).trim().toLowerCase();
        const v = line.slice(i + 1).trim();
        if (k === 'content-disposition') disposition = v;
        else if (k === 'content-type') ctype = v;
      }
      parts.push({
        name: param(disposition, 'name') ?? '',
        filename: param(disposition, 'filename'),
        contentType: ctype,
        data: Buffer.from(data),
      });
    }
    pos = next;
  }
  return parts;
}

export function field(parts: Part[], name: string): string | undefined {
  const p = parts.find((x) => x.name === name && x.filename === null);
  return p ? p.data.toString('utf8') : undefined;
}
