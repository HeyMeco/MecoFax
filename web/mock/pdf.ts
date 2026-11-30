// Hand-written minimal PDF generator (Helvetica text pages with correct xref offsets).

function pdfString(s: string): string {
  let out = '';
  for (const ch of s) {
    const c = ch.codePointAt(0) ?? 63;
    if (ch === '(' || ch === ')' || ch === '\\') out += '\\' + ch;
    else if (c >= 32 && c < 127) out += ch;
    else if (c >= 160 && c <= 255) out += '\\' + c.toString(8).padStart(3, '0');
    else if (c === 0x2013 || c === 0x2014) out += '-';
    else out += '?';
  }
  return `(${out})`;
}

export interface PdfPage {
  lines: { text: string; size?: number; x?: number; y?: number; bold?: boolean }[];
  /** Optional simple rectangles (x, y, w, h) stroked in black. */
  rects?: [number, number, number, number][];
}

export function buildPdf(pages: PdfPage[], title = 'MecoFax'): Buffer {
  const objects: string[] = [];
  // 1 catalog, 2 pages, 3 font, 4 bold font, 5 info, then page/content pairs
  const pageIds: number[] = [];
  const first = 6;
  pages.forEach((_, i) => pageIds.push(first + i * 2));
  objects[1] = '<< /Type /Catalog /Pages 2 0 R >>';
  objects[2] = `<< /Type /Pages /Kids [${pageIds.map((id) => `${id} 0 R`).join(' ')}] /Count ${pages.length} >>`;
  objects[3] = '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>';
  objects[4] = '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>';
  objects[5] = `<< /Title ${pdfString(title)} /Producer (MecoFax mock) >>`;
  pages.forEach((p, i) => {
    const pid = pageIds[i];
    let y = 800;
    let stream = '';
    for (const r of p.rects ?? []) stream += `${r[0]} ${r[1]} ${r[2]} ${r[3]} re S\n`;
    for (const l of p.lines) {
      const size = l.size ?? 11;
      const ly = l.y ?? y;
      stream += `BT /${l.bold ? 'F2' : 'F1'} ${size} Tf ${l.x ?? 56} ${ly} Td ${pdfString(l.text)} Tj ET\n`;
      y = ly - size * 1.45;
    }
    objects[pid] =
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents ${pid + 1} 0 R ` +
      `/Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>`;
    objects[pid + 1] = `<< /Length ${Buffer.byteLength(stream, 'latin1')} >>\nstream\n${stream}endstream`;
  });
  let out = '%PDF-1.4\n%\xe2\xe3\xcf\xd3\n';
  const offsets: number[] = [];
  for (let id = 1; id < objects.length; id++) {
    offsets[id] = Buffer.byteLength(out, 'latin1');
    out += `${id} 0 obj\n${objects[id]}\nendobj\n`;
  }
  const xref = Buffer.byteLength(out, 'latin1');
  out += `xref\n0 ${objects.length}\n0000000000 65535 f \n`;
  for (let id = 1; id < objects.length; id++) out += `${String(offsets[id]).padStart(10, '0')} 00000 n \n`;
  out += `trailer\n<< /Size ${objects.length} /Root 1 0 R /Info 5 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(out, 'latin1');
}

/** Simple n-page mock document. */
export function mockDocumentPdf(title: string, pageCount: number, extra: string[] = []): Buffer {
  const n = Math.max(1, pageCount);
  const pages: PdfPage[] = [];
  for (let i = 1; i <= n; i++) {
    pages.push({
      lines: [
        { text: title, size: 18, bold: true },
        { text: `MecoFax mock - page ${i}/${n}`, size: 12 },
        ...extra.map((t) => ({ text: t })),
      ],
      rects: [[40, 40, 515, 762]],
    });
  }
  return buildPdf(pages, title);
}

/** Count pages in an uploaded PDF (rough). */
export function countPdfPages(buf: Buffer): number {
  const s = buf.toString('latin1');
  const m = s.match(/\/Type\s*\/Page(?!s)/g);
  return m ? m.length : 1;
}
