// SVG renderer for mock fax pages. Everything is pure black on white to look like a 1-bit fax.
import { esc, rng, pick, wrap, hashStr } from './util.ts';

export const PW = 1728;
export const PH = 2339;
export const HEADER_H = 56;

const SANS = 'Helvetica, Arial, sans-serif';
const MONO = "'Courier New', Courier, monospace";
const HAND = "'Segoe Print', 'Bradley Hand', 'Comic Sans MS', 'Chalkboard SE', cursive";

export type DocStyle = 'letter' | 'invoice' | 'order' | 'note' | 'court' | 'medical' | 'utility' | 'generic';

export interface Sender {
  name: string;
  line2?: string; // street
  city?: string;
  phone?: string;
  fax?: string;
  person?: string;
}

export interface DocSpec {
  style: DocStyle;
  seed: number;
  sender: Sender;
  recipient?: { name: string; line2?: string; city?: string };
  page: number; // 1-based
  pages: number;
  subject?: string;
  title?: string; // for generic pages (e.g. filename)
}

const SENTENCES = [
  'vielen Dank für Ihre Anfrage vom 24. November.',
  'Anbei übersenden wir Ihnen die gewünschten Unterlagen zur weiteren Bearbeitung.',
  'Bitte prüfen Sie die Angaben und senden Sie uns das unterschriebene Formular bis zum 15. Dezember zurück.',
  'Für Rückfragen stehen wir Ihnen jederzeit gerne zur Verfügung.',
  'Die Lieferung erfolgt voraussichtlich in der 50. Kalenderwoche.',
  'Wir weisen darauf hin, dass die Zahlungsfrist 14 Tage nach Rechnungsdatum beträgt.',
  'Leider konnten wir Sie telefonisch nicht erreichen.',
  'Gemäß unserer Vereinbarung erhalten Sie hiermit die Auftragsbestätigung.',
  'Die Unterlagen wurden vollständig geprüft; es ergaben sich keine Beanstandungen.',
  'Bitte geben Sie bei Zahlung stets die Rechnungsnummer an.',
  'Der Termin am Donnerstag um 10:30 Uhr wird hiermit verbindlich bestätigt.',
  'Sollten Sie Fragen zu dieser Abrechnung haben, wenden Sie sich bitte an unsere Buchhaltung.',
  'Wir bitten um kurze Bestätigung des Eingangs per Fax.',
  'Im Übrigen verweisen wir auf unser Schreiben vom 3. November 2026.',
  'Die beigefügte Aufstellung enthält alle bis zum Monatsende erbrachten Leistungen.',
  'Eine Kopie dieses Schreibens haben wir zu Ihren Akten genommen.',
  'Wir möchten Sie daher bitten, die fehlenden Nachweise kurzfristig nachzureichen.',
  'Selbstverständlich können Sie die Unterlagen auch persönlich in unserem Büro abgeben.',
];

function paragraph(r: () => number, n: number): string {
  let s = '';
  for (let i = 0; i < n; i++) s += (i ? ' ' : '') + pick(r, SENTENCES).replace(/^./, (c) => (i ? c.toUpperCase() : c.toUpperCase()));
  return s;
}

function text(x: number, y: number, s: string, size: number, opts: { font?: string; weight?: string; anchor?: string; italic?: boolean; spacing?: number } = {}): string {
  return `<text x="${x}" y="${y}" font-family="${opts.font ?? SANS}" font-size="${size}"${opts.weight ? ` font-weight="${opts.weight}"` : ''}${opts.anchor ? ` text-anchor="${opts.anchor}"` : ''}${opts.italic ? ' font-style="italic"' : ''}${opts.spacing ? ` letter-spacing="${opts.spacing}"` : ''}>${esc(s)}</text>`;
}

function lines(x: number, y: number, ls: string[], size: number, lh: number, font = SANS): [string, number] {
  let out = '';
  for (const l of ls) {
    if (l) out += text(x, y, l, size, { font });
    y += lh;
  }
  return [out, y];
}

function para(x: number, y: number, s: string, size = 34, chars = 74, font = SANS): [string, number] {
  return lines(x, y, wrap(s, chars), size, size * 1.45, font);
}

function hline(x1: number, x2: number, y: number, w = 3): string {
  return `<rect x="${x1}" y="${y}" width="${x2 - x1}" height="${w}"/>`;
}

function box(x: number, y: number, w: number, h: number, sw = 3): string {
  return `<rect x="${x}" y="${y}" width="${w}" height="${h}" fill="none" stroke="#000" stroke-width="${sw}"/>`;
}

export function signature(r: () => number, x: number, y: number, scale = 1): string {
  let d = `M${x} ${y}`;
  let cx = x;
  for (let i = 0; i < 7; i++) {
    const dx = (40 + r() * 60) * scale;
    const up = (-50 - r() * 70) * scale;
    const down = (30 + r() * 50) * scale;
    d += ` c${(dx * 0.3).toFixed(0)} ${up.toFixed(0)} ${(dx * 0.7).toFixed(0)} ${up.toFixed(0)} ${dx.toFixed(0)} ${(down * 0.2).toFixed(0)}`;
    d += ` s${(-dx * 0.2).toFixed(0)} ${down.toFixed(0)} ${(dx * 0.25).toFixed(0)} ${(down * 0.3).toFixed(0)}`;
    cx += dx;
  }
  d += ` M${x - 10} ${y + 30 * scale} q${(cx - x) / 2} ${-25 * scale} ${cx - x + 30} ${10 * scale}`;
  return `<path d="${d}" fill="none" stroke="#000" stroke-width="${(5 * scale).toFixed(1)}" stroke-linecap="round" stroke-linejoin="round"/>`;
}

function stamp(x: number, y: number, top: string, mid: string, angle: number): string {
  return `<g transform="translate(${x} ${y}) rotate(${angle})" fill="#000">
  <circle r="150" fill="none" stroke="#000" stroke-width="7"/>
  <circle r="128" fill="none" stroke="#000" stroke-width="3"/>
  ${text(0, -45, top, 36, { anchor: 'middle', weight: 'bold', spacing: 4 })}
  ${hline(-110, 110, -20, 4)}
  ${text(0, 30, mid, 40, { anchor: 'middle', weight: 'bold', font: MONO })}
  ${hline(-110, 110, 55, 4)}
  ${text(0, 100, 'Erl.: ______', 28, { anchor: 'middle' })}
</g>`;
}

function logo(kind: number, x: number, y: number, initials: string): string {
  switch (kind % 4) {
    case 0:
      return `<rect x="${x}" y="${y}" width="150" height="150" rx="10"/>${text(x + 75, y + 102, initials, 74, { anchor: 'middle', weight: 'bold' }).replace('<text', '<text fill="#fff"')}`;
    case 1:
      return `<circle cx="${x + 75}" cy="${y + 75}" r="72" fill="none" stroke="#000" stroke-width="10"/><path d="M${x + 85} ${y + 18} L${x + 40} ${y + 85} L${x + 75} ${y + 85} L${x + 62} ${y + 135} L${x + 112} ${y + 62} L${x + 78} ${y + 62} Z"/>`;
    case 2:
      return `<path d="M${x} ${y + 150} L${x + 75} ${y} L${x + 150} ${y + 150} Z"/><path d="M${x + 45} ${y + 150} L${x + 75} ${y + 88} L${x + 105} ${y + 150} Z" fill="#fff"/>`;
    default:
      return `<rect x="${x}" y="${y + 20}" width="34" height="130"/><rect x="${x + 56}" y="${y + 60}" width="34" height="90"/><rect x="${x + 112}" y="${y}" width="34" height="150"/>`;
  }
}

function letterhead(spec: DocSpec, r: () => number): [string, number] {
  const s = spec.sender;
  const initials = s.name
    .split(/[\s&.-]+/)
    .filter((w) => /^[A-ZÄÖÜ]/.test(w))
    .slice(0, 2)
    .map((w) => w[0])
    .join('');
  let out = logo(hashStr(s.name), 140, 110, initials || 'M');
  out += text(330, 175, s.name, 58, { weight: 'bold' });
  out += text(330, 225, [s.line2, s.city].filter(Boolean).join(' · '), 28);
  out += text(330, 262, [s.phone ? `Tel. ${s.phone}` : '', s.fax ? `Fax ${s.fax}` : ''].filter(Boolean).join(' · '), 28);
  out += hline(140, PW - 140, 300, 4);
  void r;
  return [out, 300];
}

function addressBlock(spec: DocSpec, y: number): string {
  const rc = spec.recipient ?? { name: 'Kanzlei Weber & Partner', line2: 'Kurfürstendamm 112', city: '10711 Berlin' };
  let out = text(140, y, `${spec.sender.name} · ${spec.sender.line2 ?? ''} · ${spec.sender.city ?? ''}`, 22);
  out += hline(140, 900, y + 10, 2);
  out += text(140, y + 70, rc.name, 36);
  if (rc.line2) out += text(140, y + 118, rc.line2, 36);
  if (rc.city) out += text(140, y + 166, rc.city, 36);
  return out;
}

function letter(spec: DocSpec, r: () => number): string {
  let out = '';
  let y: number;
  if (spec.page === 1) {
    [out, y] = letterhead(spec, r);
    out += addressBlock(spec, y + 120);
    out += text(PW - 140, y + 380, `Berlin, ${28 - (spec.seed % 9)}.11.2026`, 32, { anchor: 'end' });
    y += 500;
    out += text(140, y, `Betreff: ${spec.subject ?? 'Ihre Anfrage'}`, 38, { weight: 'bold' });
    y += 90;
    out += text(140, y, 'Sehr geehrte Damen und Herren,', 34);
    y += 80;
  } else {
    out += text(140, 160, `${spec.sender.name} – Seite ${spec.page}`, 28);
    out += hline(140, PW - 140, 180, 2);
    y = 280;
  }
  const paras = spec.page === spec.pages ? 3 : 5;
  for (let i = 0; i < paras; i++) {
    const [p, ny] = para(140, y, paragraph(r, 2 + Math.floor(r() * 3)));
    out += p;
    y = ny + 40;
  }
  if (spec.page === spec.pages) {
    out += text(140, y + 20, 'Mit freundlichen Grüßen', 34);
    out += signature(r, 160, y + 160);
    out += text(140, y + 260, spec.sender.person ?? spec.sender.name, 32);
  }
  out += hline(140, PW - 140, PH - 170, 2);
  out += text(140, PH - 125, `${spec.sender.name} · ${spec.sender.city ?? ''} · USt-IdNr. DE${(hashStr(spec.sender.name) % 900000000) + 100000000}`, 22);
  return out;
}

function invoice(spec: DocSpec, r: () => number): string {
  let [out, y] = letterhead(spec, r);
  if (spec.page > 1) {
    out += text(140, 400, 'Allgemeine Geschäftsbedingungen', 40, { weight: 'bold' });
    y = 470;
    for (let i = 1; i <= 9; i++) {
      out += text(140, y, `§ ${i}`, 28, { weight: 'bold' });
      const [p, ny] = para(220, y, paragraph(r, 3), 26, 92);
      out += p;
      y = ny + 20;
    }
    return out;
  }
  out += addressBlock(spec, y + 100);
  const nr = `2026-${String(400 + (spec.seed % 500)).padStart(4, '0')}`;
  out += text(PW - 140, y + 150, `Rechnungsnr.: ${nr}`, 30, { anchor: 'end' });
  out += text(PW - 140, y + 195, `Kundennr.: ${10000 + (spec.seed % 9000)}`, 30, { anchor: 'end' });
  out += text(PW - 140, y + 240, `Datum: ${27 - (spec.seed % 7)}.11.2026`, 30, { anchor: 'end' });
  y += 420;
  out += text(140, y, `RECHNUNG ${nr}`, 52, { weight: 'bold' });
  y += 80;
  const cols = [140, 250, 1010, 1180, 1400];
  const head = ['Pos.', 'Bezeichnung', 'Menge', 'Einzelpreis', 'Gesamt'];
  out += `<rect x="140" y="${y}" width="${PW - 280}" height="56"/>`;
  head.forEach((h, i) => (out += text(cols[i] + 14, y + 40, h, 28, { weight: 'bold' }).replace('<text', '<text fill="#fff"')));
  y += 56;
  const items = ['Druckerpapier A4, 80 g/m², 5 × 500 Bl.', 'Toner schwarz (kompatibel)', 'Ordner breit, 10er Pack', 'Versandpauschale', 'Wartung Faxgerät (Std.)', 'Etiketten 70×36 mm'];
  let sum = 0;
  const n = 4 + (spec.seed % 3);
  for (let i = 0; i < n; i++) {
    const qty = 1 + Math.floor(r() * 9);
    const price = Math.round((4 + r() * 80) * 100) / 100;
    sum += qty * price;
    out += text(cols[0] + 14, y + 44, String(i + 1), 28);
    out += text(cols[1] + 14, y + 44, items[(i + spec.seed) % items.length], 28);
    out += text(cols[2] + 14, y + 44, String(qty), 28);
    out += text(cols[3] + 14, y + 44, price.toFixed(2).replace('.', ',') + ' €', 28);
    out += text(PW - 150, y + 44, (qty * price).toFixed(2).replace('.', ',') + ' €', 28, { anchor: 'end' });
    out += hline(140, PW - 140, y + 64, 2);
    y += 64;
  }
  out += box(140, y - 64 * n - 56, PW - 280, 64 * n + 56);
  y += 50;
  const fmt = (v: number) => v.toFixed(2).replace('.', ',') + ' €';
  out += text(1180, y, 'Netto', 30) + text(PW - 150, y, fmt(sum), 30, { anchor: 'end' });
  out += text(1180, y + 48, 'USt. 19 %', 30) + text(PW - 150, y + 48, fmt(sum * 0.19), 30, { anchor: 'end' });
  out += hline(1180, PW - 140, y + 66, 4);
  out += text(1180, y + 112, 'Gesamt', 34, { weight: 'bold' }) + text(PW - 150, y + 112, fmt(sum * 1.19), 34, { anchor: 'end', weight: 'bold' });
  y += 220;
  const [p] = para(140, y, 'Zahlbar innerhalb von 14 Tagen ohne Abzug. ' + paragraph(r, 2));
  out += p;
  out += hline(140, PW - 140, PH - 200, 2);
  out += text(140, PH - 150, 'Bankverbindung: Sparkasse Leipzig · IBAN DE12 8605 5592 1234 5678 90 · BIC WELADE8LXXX', 24);
  out += text(140, PH - 115, 'Geschäftsführer: Thomas Müller · Amtsgericht Leipzig HRB 12345', 24);
  return out;
}

function order(spec: DocSpec, r: () => number): string {
  let [out, y] = letterhead(spec, r);
  y += 110;
  out += text(PW / 2, y, 'BESTELLFORMULAR', 64, { anchor: 'middle', weight: 'bold', spacing: 6 });
  y += 50;
  out += text(PW / 2, y, 'Bitte vollständig ausfüllen und per Fax zurücksenden', 28, { anchor: 'middle', italic: true });
  y += 110;
  const fields = ['Firma', 'Ansprechpartner', 'Straße, Nr.', 'PLZ, Ort', 'Telefon', 'Kundennummer'];
  const vals = ['Kanzlei Weber & Partner', 'Frau J. Weber', 'Kurfürstendamm 112', '10711 Berlin', '030 5557780', ''];
  fields.forEach((f, i) => {
    out += text(140, y, `${f}:`, 32);
    out += hline(520, PW - 140, y + 8, 2);
    if (vals[i]) out += text(540, y - 6, vals[i], 40, { font: HAND });
    y += 82;
  });
  y += 30;
  out += text(140, y, 'Artikel', 34, { weight: 'bold' });
  y += 30;
  const arts = ['Kopierpapier A4 weiß (Karton)', 'Briefumschläge DIN lang', 'Kugelschreiber blau (50 St.)', 'Hängeregistratur grau', 'Stempelkissen schwarz', 'Faxrollen 216 mm'];
  arts.forEach((a, i) => {
    const checked = (spec.seed + i * 7) % 3 !== 0;
    out += box(150, y + 18, 46, 46, 4);
    if (checked) out += `<path d="M156 ${y + 24} L190 ${y + 58} M190 ${y + 24} L156 ${y + 58}" stroke="#000" stroke-width="7" stroke-linecap="round"/>`;
    out += text(230, y + 56, a, 32);
    out += text(1250, y + 56, 'Menge:', 30);
    out += hline(1370, PW - 140, y + 62, 2);
    if (checked) out += text(1400, y + 54, String(1 + Math.floor(r() * 12)), 42, { font: HAND });
    y += 86;
  });
  y += 60;
  out += text(140, y, 'Anmerkungen:', 32);
  out += box(140, y + 20, PW - 280, 220);
  out += text(170, y + 100, 'Bitte bis Freitag liefern, danke!', 42, { font: HAND });
  y += 330;
  out += hline(140, 700, y, 2) + text(140, y + 40, 'Datum', 26);
  out += hline(900, PW - 140, y, 2) + text(900, y + 40, 'Unterschrift / Stempel', 26);
  out += signature(r, 940, y - 30, 0.8);
  return out;
}

function note(spec: DocSpec, r: () => number): string {
  let out = `<g transform="rotate(-1.2 864 1170)">`;
  out += text(160, 260, 'Telefax-Notiz', 72, { font: HAND, weight: 'bold' });
  out += `<path d="M150 290 q400 -20 760 6" stroke="#000" stroke-width="6" fill="none"/>`;
  out += text(160, 420, `An: ${spec.recipient?.name ?? 'Kanzlei Weber'}`, 52, { font: HAND });
  out += text(160, 510, `Von: ${spec.sender.person ?? spec.sender.name}`, 52, { font: HAND });
  out += text(160, 600, `Datum: ${29 - (spec.seed % 5)}.11.`, 52, { font: HAND });
  let y = 760;
  const msgs = [
    'Hallo zusammen,',
    'anbei wie besprochen der Grundriss',
    'für die Wohnung im 2. OG.',
    'Bitte die Maße noch mal prüfen —',
    'die Küche ist evtl. 20 cm kürzer!',
    '',
    'Rückruf bitte bis Mittwoch.',
    'Danke & Gruß',
  ];
  for (const m of msgs) {
    if (m) out += text(180 + Math.round(r() * 20), y, m, 58, { font: HAND });
    y += 92;
  }
  out += `<ellipse cx="1180" cy="${y - 300}" rx="300" ry="110" fill="none" stroke="#000" stroke-width="6" transform="rotate(-6 1180 ${y - 300})"/>`;
  out += text(1180, y - 285, 'WICHTIG!', 70, { font: HAND, anchor: 'middle', weight: 'bold' });
  out += `<path d="M1000 ${y - 220} q-120 120 -320 120" fill="none" stroke="#000" stroke-width="6"/><path d="M700 ${y - 125} l-40 -10 l25 35" fill="none" stroke="#000" stroke-width="6"/>`;
  out += signature(r, 200, y + 40, 1.1);
  // simple floor plan sketch
  y += 180;
  out += `<rect x="260" y="${y}" width="1200" height="520" fill="none" stroke="#000" stroke-width="8"/>`;
  out += `<path d="M760 ${y} v300 M760 ${y + 400} v120 M260 ${y + 260} h300 M1060 ${y} v520" stroke="#000" stroke-width="8" fill="none"/>`;
  out += text(400, y + 150, 'Bad', 46, { font: HAND }) + text(880, y + 260, 'Wohnen 24 m²', 46, { font: HAND }) + text(1120, y + 150, 'Küche', 46, { font: HAND });
  out += text(860, y + 590, '6,20 m', 40, { font: HAND, anchor: 'middle' });
  out += '</g>';
  return out;
}

function court(spec: DocSpec, r: () => number): string {
  let out = '';
  out += `<g transform="translate(140 110)"><path d="M75 0 L150 40 L150 60 L0 60 L0 40 Z"/><rect x="10" y="70" width="20" height="70"/><rect x="50" y="70" width="20" height="70"/><rect x="90" y="70" width="20" height="70"/><rect x="130" y="70" width="20" height="70"/><rect x="0" y="145" width="160" height="16"/></g>`;
  out += text(340, 170, spec.sender.name, 56, { weight: 'bold' });
  out += text(340, 220, `${spec.sender.line2 ?? ''}, ${spec.sender.city ?? ''}`, 28);
  out += hline(140, PW - 140, 300, 4);
  out += addressBlock(spec, 420);
  let y = 700;
  out += text(PW - 140, y, `Geschäftsnummer: ${200 + (spec.seed % 99)} C ${1000 + (spec.seed % 8000)}/26`, 30, { anchor: 'end', font: MONO });
  out += text(PW - 140, y + 44, 'Bitte bei allen Schreiben angeben', 24, { anchor: 'end', italic: true });
  y += 160;
  out += text(140, y, spec.page === 1 ? 'Ladung zum Termin zur mündlichen Verhandlung' : 'Hinweise', 44, { weight: 'bold' });
  y += 90;
  out += text(140, y, 'In dem Rechtsstreit', 34);
  y += 60;
  out += text(240, y, 'Hausverwaltung Krüger GmbH ./. Schulze', 34, { weight: 'bold' });
  y += 90;
  for (let i = 0; i < 3; i++) {
    const [p, ny] = para(140, y, paragraph(r, 3));
    out += p;
    y = ny + 36;
  }
  out += text(140, y + 20, 'Termin: Dienstag, 15.12.2026, 09:30 Uhr, Saal 213', 36, { weight: 'bold' });
  out += stamp(1300, y + 260, 'AUSGEFERTIGT', '27.11.26', -12);
  out += text(140, y + 260, 'Auf Anordnung', 30);
  out += signature(r, 140, y + 360, 0.9);
  out += text(140, y + 440, 'Justizbeschäftigte als Urkundsbeamtin der Geschäftsstelle', 26);
  out += text(140, PH - 120, 'Dieses Schreiben wurde maschinell erstellt und ist ohne Unterschrift gültig.', 24, { italic: true });
  return out;
}

function medical(spec: DocSpec, r: () => number): string {
  let [out, y] = letterhead(spec, r);
  y += 120;
  out += text(140, y, 'LABORBEFUND', 56, { weight: 'bold', spacing: 4 });
  out += text(PW - 140, y, `Auftrag ${700000 + (spec.seed % 99999)}`, 30, { anchor: 'end', font: MONO });
  y += 80;
  out += box(140, y, PW - 280, 170);
  out += text(170, y + 55, 'Patient: Schulze, Erika   geb. 12.03.1961', 32, { font: MONO });
  out += text(170, y + 105, 'Material: Serum / EDTA-Blut   Eingang: 27.11.2026', 32, { font: MONO });
  out += text(170, y + 150, 'Einsender: Praxis Dr. Schmidt', 32, { font: MONO });
  y += 240;
  const rows: [string, string, string, string][] = [
    ['Hämoglobin', '13.8', 'g/dl', '12.0 - 16.0'],
    ['Leukozyten', '7.2', '/nl', '4.0 - 10.0'],
    ['Thrombozyten', '265', '/nl', '150 - 400'],
    ['CRP', '12.4 +', 'mg/l', '< 5.0'],
    ['Kreatinin', '0.9', 'mg/dl', '0.5 - 1.0'],
    ['GOT (AST)', '24', 'U/l', '< 35'],
    ['GPT (ALT)', '31', 'U/l', '< 35'],
    ['TSH', '2.1', 'mU/l', '0.4 - 4.0'],
    ['HbA1c', '6.1 +', '%', '< 5.7'],
  ];
  out += text(150, y, 'Untersuchung', 30, { weight: 'bold', font: MONO }) + text(760, y, 'Ergebnis', 30, { weight: 'bold', font: MONO }) + text(1010, y, 'Einheit', 30, { weight: 'bold', font: MONO }) + text(1220, y, 'Referenz', 30, { weight: 'bold', font: MONO });
  out += hline(140, PW - 140, y + 18, 3);
  y += 70;
  for (const row of rows) {
    out += text(150, y, row[0], 30, { font: MONO });
    out += text(760, y, row[1], 30, { font: MONO, weight: row[1].includes('+') ? 'bold' : undefined });
    out += text(1010, y, row[2], 30, { font: MONO });
    out += text(1220, y, row[3], 30, { font: MONO });
    y += 58;
  }
  out += hline(140, PW - 140, y - 20, 2);
  y += 60;
  const [p, ny] = para(140, y, 'Beurteilung: Leicht erhöhte Entzündungsparameter. ' + paragraph(r, 2), 32, 78);
  out += p;
  out += text(140, ny + 60, 'Vertraulich – nur für den behandelnden Arzt bestimmt!', 34, { weight: 'bold' });
  out += signature(r, 1100, ny + 200, 0.8);
  void r;
  return out;
}

function utility(spec: DocSpec, r: () => number): string {
  let [out, y] = letterhead(spec, r);
  out += addressBlock(spec, y + 100);
  y += 480;
  out += text(140, y, 'Jahresverbrauchsabrechnung 2026', 46, { weight: 'bold' });
  y += 70;
  out += text(140, y, `Vertragskonto ${4000000 + (spec.seed % 999999)} · Zählernummer 1ESY${1160000 + (spec.seed % 9999)}`, 28, { font: MONO });
  y += 80;
  // bar chart of monthly consumption
  const months = ['J', 'F', 'M', 'A', 'M', 'J', 'J', 'A', 'S', 'O', 'N', 'D'];
  out += hline(200, 1500, y + 400, 3);
  months.forEach((m, i) => {
    const h = 120 + Math.round((Math.cos((i / 12) * Math.PI * 2) + 1.2) * 110 + r() * 40);
    out += `<rect x="${230 + i * 105}" y="${y + 400 - h}" width="64" height="${h}"/>`;
    out += text(262 + i * 105, y + 445, m, 28, { anchor: 'middle' });
  });
  out += text(200, y - 10, 'Verbrauch in kWh', 26);
  y += 540;
  const [p] = para(140, y, paragraph(r, 4));
  out += p;
  return out;
}

function generic(spec: DocSpec, r: () => number): string {
  let out = text(140, 200, spec.title ?? 'Dokument', 48, { weight: 'bold' });
  out += text(140, 250, `Seite ${spec.page} von ${spec.pages}`, 28);
  out += hline(140, PW - 140, 280, 3);
  let y = 380;
  for (let i = 0; i < 6; i++) {
    const [p, ny] = para(140, y, paragraph(r, 3));
    out += p;
    y = ny + 40;
  }
  return out;
}

export function docContent(spec: DocSpec): string {
  const r = rng(spec.seed * 31 + spec.page * 7919);
  switch (spec.style) {
    case 'letter':
      return letter(spec, r);
    case 'invoice':
      return invoice(spec, r);
    case 'order':
      return spec.page === 1 ? order(spec, r) : letter({ ...spec, style: 'letter' }, r);
    case 'note':
      return note(spec, r);
    case 'court':
      return court(spec, r);
    case 'medical':
      return spec.page === 1 ? medical(spec, r) : letter({ ...spec, style: 'letter' }, r);
    case 'utility':
      return spec.page === 1 ? utility(spec, r) : invoice({ ...spec, page: 2 }, r);
    default:
      return generic(spec, r);
  }
}

/** Random fax speckles and scan streaks. */
export function speckles(seed: number, count = 60): string {
  const r = rng(seed);
  let out = '';
  for (let i = 0; i < count; i++) {
    const s = 2 + Math.floor(r() * 4);
    out += `<rect x="${Math.floor(r() * PW)}" y="${Math.floor(r() * PH)}" width="${s}" height="${s}"/>`;
  }
  if (r() < 0.6) {
    const y = Math.floor(400 + r() * 1500);
    out += `<rect x="0" y="${y}" width="${PW}" height="2" opacity="0.9"/>`;
  }
  return out;
}

export function headerLine(left: string, center: string, right: string): string {
  const y = 38;
  return `<g font-family="${MONO}" font-size="22" fill="#000">
<text x="24" y="${y}">${esc(left)}</text>
<text x="${PW / 2}" y="${y}" text-anchor="middle">${esc(center)}</text>
<text x="${PW - 24}" y="${y}" text-anchor="end">${esc(right)}</text>
</g>`;
}

export function svgDoc(w: number, vw: number, vh: number, defs: string, body: string): string {
  const width = Math.max(16, Math.min(4000, Math.round(w)));
  const height = Math.round((width * vh) / vw);
  return `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="${width}" height="${height}" viewBox="0 0 ${vw} ${vh}" shape-rendering="crispEdges" text-rendering="optimizeSpeed">
<defs>${defs}</defs>
<rect width="${vw}" height="${vh}" fill="#fff"/>
${body}
</svg>`;
}

// ---------- Received fax page ----------
export function receivedPageSvg(opts: {
  w: number;
  spec: DocSpec;
  header: [string, string, string];
  partial: boolean;
}): string {
  let body = `<g transform="translate(0 ${HEADER_H}) scale(${(PH - HEADER_H) / PH})" fill="#000">${docContent(opts.spec)}</g>`;
  body += headerLine(...opts.header);
  body += `<g fill="#000">${speckles(opts.spec.seed + opts.spec.page)}</g>`;
  if (opts.partial) {
    const cut = Math.round(PH * 0.58);
    body += `<rect x="0" y="${cut}" width="${PW}" height="${PH - cut}" fill="#fff"/>`;
    let d = `M0 ${cut}`;
    const r = rng(opts.spec.seed);
    for (let x = 0; x <= PW; x += 24) d += ` L${x} ${cut + Math.round(r() * 14)}`;
    body += `<path d="${d}" fill="none" stroke="#000" stroke-width="3"/>`;
    for (let i = 0; i < 8; i++) body += `<rect x="0" y="${cut + 30 + i * 9}" width="${Math.round(PW * (0.3 + r() * 0.7))}" height="3"/>`;
  }
  return svgDoc(opts.w, PW, PH, '', body);
}

// ---------- Image processing filter (1-bit simulation) ----------
export interface ImageOpts {
  threshold: number; // 0..255
  brightness: number; // -100..100
  contrast: number; // -100..100
  dither: 'threshold' | 'floyd_steinberg' | 'ordered';
}

function b64(s: string): string {
  return Buffer.from(s, 'utf8').toString('base64');
}

export function faxFilter(id: string, o: ImageOpts, w: number): string {
  const s = Math.max(0, 1 + o.contrast / 100);
  const intercept = 0.5 * (1 - s) + o.brightness / 200;
  const t = Math.min(1, Math.max(0, o.threshold / 255));
  const pxPerUnit = w / PW;
  let dither = '';
  let src = 'gray';
  if (o.dither === 'floyd_steinberg') {
    const f = Math.min(1.5, 0.7 * pxPerUnit * 2).toFixed(3);
    dither = `<feTurbulence type="fractalNoise" baseFrequency="${f}" numOctaves="1" seed="7" result="noise"/>
<feColorMatrix in="noise" type="matrix" values="1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 0 0 0 0 1" result="ng"/>
<feComposite in="gray" in2="ng" operator="arithmetic" k1="0" k2="1" k3="1.1" k4="-0.55" result="dith"/>`;
    src = 'dith';
  } else if (o.dither === 'ordered') {
    const cell = Math.max(1.5, 1.4 / pxPerUnit);
    const bayer = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let tile = `<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4" viewBox="0 0 4 4" shape-rendering="crispEdges">`;
    bayer.forEach((v, i) => {
      const g = Math.round(((v + 0.5) / 16) * 255);
      tile += `<rect x="${i % 4}" y="${Math.floor(i / 4)}" width="1" height="1" fill="rgb(${g},${g},${g})"/>`;
    });
    tile += '</svg>';
    dither = `<feImage href="data:image/svg+xml;base64,${b64(tile)}" x="0" y="0" width="${(cell * 4).toFixed(2)}" height="${(cell * 4).toFixed(2)}" preserveAspectRatio="none" result="b"/>
<feTile in="b" result="bt"/>
<feComposite in="gray" in2="bt" operator="arithmetic" k1="0" k2="1" k3="0.9" k4="-0.45" result="dith"/>`;
    src = 'dith';
  }
  return `<filter id="${id}" x="0" y="0" width="1" height="1" filterUnits="objectBoundingBox" primitiveUnits="userSpaceOnUse" color-interpolation-filters="sRGB">
<feComponentTransfer in="SourceGraphic" result="bc">
<feFuncR type="linear" slope="${s.toFixed(3)}" intercept="${intercept.toFixed(3)}"/>
<feFuncG type="linear" slope="${s.toFixed(3)}" intercept="${intercept.toFixed(3)}"/>
<feFuncB type="linear" slope="${s.toFixed(3)}" intercept="${intercept.toFixed(3)}"/>
</feComponentTransfer>
<feColorMatrix in="bc" type="matrix" values="0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0 0 0 0 1" result="gray"/>
${dither}
<feComponentTransfer in="${src}" result="shift">
<feFuncR type="linear" slope="1" intercept="${(0.5 - t).toFixed(3)}"/>
<feFuncG type="linear" slope="1" intercept="${(0.5 - t).toFixed(3)}"/>
<feFuncB type="linear" slope="1" intercept="${(0.5 - t).toFixed(3)}"/>
</feComponentTransfer>
<feComponentTransfer in="shift">
<feFuncR type="discrete" tableValues="0 1"/>
<feFuncG type="discrete" tableValues="0 1"/>
<feFuncB type="discrete" tableValues="0 1"/>
<feFuncA type="linear" slope="0" intercept="1"/>
</feComponentTransfer>
</filter>`;
}

// ---------- Uploaded source pages ----------
export interface SourceDoc {
  kind: 'pdf' | 'image' | 'text';
  filename: string;
  mime: string;
  data: Buffer;
  /** For seeded synthetic uploads: a styled document. */
  synthetic?: { style: DocStyle; seed: number; sender: Sender; subject?: string };
  pages: number;
}

export interface PageOpts extends ImageOpts {
  fit: 'contain' | 'width' | 'actual';
  auto_rotate: boolean;
  resolution: 'standard' | 'fine' | 'super_fine';
}

export function imageSize(buf: Buffer): { w: number; h: number } | null {
  try {
    if (buf.length > 24 && buf.readUInt32BE(0) === 0x89504e47) return { w: buf.readUInt32BE(16), h: buf.readUInt32BE(20) };
    if (buf.length > 10 && buf.toString('latin1', 0, 3) === 'GIF') return { w: buf.readUInt16LE(6), h: buf.readUInt16LE(8) };
    if (buf.length > 4 && buf[0] === 0xff && buf[1] === 0xd8) {
      let i = 2;
      while (i < buf.length - 9) {
        if (buf[i] !== 0xff) {
          i++;
          continue;
        }
        const marker = buf[i + 1];
        const len = buf.readUInt16BE(i + 2);
        if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
          return { h: buf.readUInt16BE(i + 5), w: buf.readUInt16BE(i + 7) };
        }
        i += 2 + len;
      }
    }
    if (buf.length > 30 && buf.toString('latin1', 0, 4) === 'RIFF' && buf.toString('latin1', 8, 12) === 'WEBP') {
      const fmt = buf.toString('latin1', 12, 16);
      if (fmt === 'VP8X') return { w: 1 + buf.readUIntLE(24, 3), h: 1 + buf.readUIntLE(27, 3) };
      if (fmt === 'VP8 ') return { w: buf.readUInt16LE(26) & 0x3fff, h: buf.readUInt16LE(28) & 0x3fff };
      if (fmt === 'VP8L') {
        const b = buf.readUInt32LE(21);
        return { w: (b & 0x3fff) + 1, h: ((b >> 14) & 0x3fff) + 1 };
      }
    }
    if (buf.length > 26 && buf.toString('latin1', 0, 2) === 'BM') return { w: buf.readInt32LE(18), h: Math.abs(buf.readInt32LE(22)) };
  } catch {
    /* ignore */
  }
  return null;
}

export const TEXT_LINES_PER_PAGE = 60;
export const TEXT_COLS = 88;

export function textLines(buf: Buffer): string[] {
  const s = buf.toString('utf8').replace(/\t/g, '    ');
  const out: string[] = [];
  for (const l of s.split(/\r?\n/)) out.push(...(l.length ? wrap(l, TEXT_COLS) : ['']));
  while (out.length > 1 && out[out.length - 1] === '') out.pop();
  return out;
}

/** Content of one source page in a PW×PH coordinate box (unfiltered). */
function sourcePageContent(doc: SourceDoc, page: number, o: PageOpts): string {
  if (doc.synthetic) {
    return `<g fill="#000">${docContent({ style: doc.synthetic.style, seed: doc.synthetic.seed, sender: doc.synthetic.sender, page: page + 1, pages: doc.pages, subject: doc.synthetic.subject })}</g>`;
  }
  if (doc.kind === 'text') {
    const all = textLines(doc.data);
    const ls = all.slice(page * TEXT_LINES_PER_PAGE, (page + 1) * TEXT_LINES_PER_PAGE);
    let out = `<g font-family="${MONO}" font-size="28" fill="#000">`;
    ls.forEach((l, i) => {
      if (l.trim()) out += `<text x="120" y="${170 + i * 34}" xml:space="preserve">${esc(l)}</text>`;
    });
    return out + '</g>';
  }
  if (doc.kind === 'image') {
    const size = imageSize(doc.data) ?? { w: 1600, h: 1200 };
    let iw = size.w;
    let ih = size.h;
    let rotate = false;
    if (o.auto_rotate && iw > ih * 1.05) {
      rotate = true;
      [iw, ih] = [ih, iw];
    }
    let x: number, y: number, w: number, h: number;
    if (o.fit === 'contain') {
      const s = Math.min((PW - 80) / iw, (PH - 80) / ih);
      w = iw * s;
      h = ih * s;
      x = (PW - w) / 2;
      y = (PH - h) / 2;
    } else if (o.fit === 'width') {
      const s = PW / iw;
      w = PW;
      h = ih * s;
      x = 0;
      y = 0;
    } else {
      // "actual": 1 image pixel = 1 fax pixel (≈ 204 dpi)
      w = iw;
      h = ih;
      x = Math.max(0, (PW - w) / 2);
      y = 0;
    }
    const href = `data:${doc.mime || 'image/png'};base64,${doc.data.toString('base64')}`;
    const img = (ww: number, hh: number) => `<image href="${href}" xlink:href="${href}" x="0" y="0" width="${ww.toFixed(1)}" height="${hh.toFixed(1)}" preserveAspectRatio="none"/>`;
    const inner = rotate
      ? `<g transform="translate(${(x + w).toFixed(1)} ${y.toFixed(1)}) rotate(90)">${img(h, w)}</g>`
      : `<g transform="translate(${x.toFixed(1)} ${y.toFixed(1)})">${img(w, h)}</g>`;
    return `<g clip-path="url(#pageclip)">${inner}</g>`;
  }
  // PDF placeholder page with gray elements so the image sliders do something.
  const r = rng(hashStr(doc.filename) + page);
  let out = `<defs><linearGradient id="gr" x1="0" x2="1"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></linearGradient>
<radialGradient id="ph" cx="0.4" cy="0.35" r="0.8"><stop offset="0" stop-color="#eee"/><stop offset="0.5" stop-color="#999"/><stop offset="1" stop-color="#333"/></radialGradient></defs>`;
  out += `<circle cx="215" cy="190" r="75" fill="#888"/><circle cx="215" cy="190" r="40" fill="#ccc"/>`;
  out += text(330, 180, doc.filename.replace(/\.pdf$/i, ''), 52, { weight: 'bold' }).replace('<text', '<text fill="#000"');
  out += text(330, 232, `PDF · Seite ${page + 1} von ${doc.pages}`, 30).replace('<text', '<text fill="#444"');
  out += `<rect x="140" y="290" width="${PW - 280}" height="4" fill="#000"/>`;
  let y = 400;
  for (let i = 0; i < 3; i++) {
    const [p, ny] = para(140, y, paragraph(r, 3));
    out += `<g fill="#000">${p}</g>`;
    y = ny + 36;
  }
  out += `<rect x="140" y="${y}" width="${PW - 280}" height="120" fill="url(#gr)"/>`;
  out += text(140, y + 160, 'Graustufen-Verlauf (Schwellwert/Helligkeit beeinflussen die Darstellung)', 26).replace('<text', '<text fill="#555"');
  y += 220;
  out += `<rect x="140" y="${y}" width="680" height="480" fill="url(#ph)"/>`;
  out += `<rect x="880" y="${y}" width="${PW - 1020}" height="60" fill="#bbb"/>`;
  for (let i = 0; i < 6; i++) out += `<rect x="880" y="${y + 80 + i * 70}" width="${PW - 1020}" height="60" fill="${i % 2 ? '#e4e4e4' : '#f4f4f4'}"/>`;
  out += `<g fill="#666">${para(880, y + 120, paragraph(r, 2), 28, 36)[0]}</g>`;
  y += 560;
  const [p2] = para(140, y, paragraph(r, 4));
  out += `<g fill="#777">${p2}</g>`;
  return out;
}

const ROT: Record<string, (w: number, h: number) => string> = {
  '0': () => '',
  '90': (_w, h) => `translate(${h} 0) rotate(90)`,
  '180': (w, h) => `translate(${w} ${h}) rotate(180)`,
  '270': (w) => `translate(0 ${w}) rotate(270)`,
};

function rotDims(rotation: string): [number, number] {
  return rotation === '90' || rotation === '270' ? [PH, PW] : [PW, PH];
}

/** Source page preview (upload), rotated as requested. */
export function uploadPageSvg(doc: SourceDoc, page: number, o: PageOpts, rotation: string, w: number): string {
  const [vw, vh] = rotDims(rotation);
  const defs = faxFilter('fx', o, w) + `<clipPath id="pageclip"><rect width="${PW}" height="${PH}"/></clipPath>`;
  const body = `<g transform="${ROT[rotation]?.(PW, PH) ?? ''}"><g filter="url(#fx)"><rect width="${PW}" height="${PH}" fill="#fff"/>${sourcePageContent(doc, page, o)}</g></g>`;
  return svgDoc(w, vw, vh, defs, body);
}

/** Final page as sent: portrait page, optional header line, rotated source fit into the remaining area. */
export function finalPageSvg(doc: SourceDoc, page: number, o: PageOpts, rotation: string, w: number, header: [string, string, string] | null): string {
  const top = header ? HEADER_H : 0;
  const ah = PH - top;
  const [rw, rh] = rotDims(rotation);
  const s = Math.min(PW / rw, ah / rh);
  const ox = (PW - rw * s) / 2;
  const oy = top + (ah - rh * s) / 2;
  const defs = faxFilter('fx', o, w) + `<clipPath id="pageclip"><rect width="${PW}" height="${PH}"/></clipPath>`;
  let body = `<g transform="translate(${ox.toFixed(1)} ${oy.toFixed(1)}) scale(${s.toFixed(4)})"><g transform="${ROT[rotation]?.(PW, PH) ?? ''}"><g filter="url(#fx)"><rect width="${PW}" height="${PH}" fill="#fff"/>${sourcePageContent(doc, page, o)}</g></g></g>`;
  if (header) body += `<rect width="${PW}" height="${HEADER_H}" fill="#fff"/>` + headerLine(...header);
  return svgDoc(w, PW, PH, defs, body);
}

export interface CoverInfo {
  lang: 'de' | 'en';
  logo: { mime: string; data: Buffer } | null;
  logoFlag: boolean;
  to: { name: string; company: string; number: string };
  from: { name: string; company: string; station_id: string; email: string };
  date: string;
  pages: number;
  subject: string;
  message: string;
}

export function coverPageSvg(c: CoverInfo, w: number, header: [string, string, string] | null): string {
  const L =
    c.lang === 'de'
      ? { title: 'TELEFAX', to: 'An', from: 'Von', number: 'Faxnummer', date: 'Datum', pages: 'Seiten', subject: 'Betreff', incl: 'inkl. Deckblatt', note: 'Sollten Sie nicht alle Seiten erhalten haben, informieren Sie uns bitte.' }
      : { title: 'FAX', to: 'To', from: 'From', number: 'Fax number', date: 'Date', pages: 'Pages', subject: 'Subject', incl: 'incl. cover page', note: 'If you did not receive all pages, please let us know.' };
  const top = header ? HEADER_H : 0;
  let body = `<g transform="translate(0 ${top})" fill="#000">`;
  if (c.logo) {
    const href = `data:${c.logo.mime};base64,${c.logo.data.toString('base64')}`;
    body += `<g filter="url(#fx)"><rect x="${PW - 560}" y="110" width="420" height="220" fill="#fff"/><image href="${href}" x="${PW - 560}" y="110" width="420" height="220" preserveAspectRatio="xMaxYMid meet"/></g>`;
  } else if (c.logoFlag) {
    body += `${box(PW - 560, 110, 420, 220)}${text(PW - 350, 235, 'LOGO', 48, { anchor: 'middle', weight: 'bold' })}`;
  }
  body += text(140, 260, L.title, 120, { weight: 'bold', spacing: 12 });
  body += `<rect x="140" y="320" width="${PW - 280}" height="14"/>`;
  let y = 450;
  const row = (label: string, lines2: string[], bold = false) => {
    body += text(140, y, `${label}:`, 38, { weight: 'bold' });
    lines2.filter(Boolean).forEach((l, i) => (body += text(560, y + i * 52, l, 40, { weight: bold && i === 0 ? 'bold' : undefined })));
    y += Math.max(1, lines2.filter(Boolean).length) * 52 + 40;
  };
  row(L.to, [c.to.name || c.to.number, c.to.company], true);
  row(L.number, [c.to.number]);
  body += hline(140, PW - 140, y - 20, 2);
  y += 40;
  row(L.from, [c.from.name, c.from.company], true);
  row(L.number, [c.from.station_id]);
  if (c.from.email) row('E-Mail', [c.from.email]);
  body += hline(140, PW - 140, y - 20, 2);
  y += 40;
  row(L.date, [c.date]);
  row(L.pages, [`${c.pages} (${L.incl})`]);
  if (c.subject) row(L.subject, [c.subject], true);
  body += `<rect x="140" y="${y}" width="${PW - 280}" height="6"/>`;
  y += 100;
  const msgLines = wrap(c.message || '', 62).slice(0, 26);
  for (const l of msgLines) {
    if (l) body += text(140, y, l, 40);
    y += 58;
  }
  body += text(PW / 2, PH - top - 120, L.note, 26, { anchor: 'middle', italic: true });
  body += '</g>';
  if (header) body += headerLine(...header);
  const defs = faxFilter('fx', { threshold: 160, brightness: 0, contrast: 0, dither: 'floyd_steinberg' }, w);
  return svgDoc(w, PW, PH, defs, body);
}

/** Small "not found / empty" page. */
export function blankPageSvg(w: number, label: string): string {
  return svgDoc(w, PW, PH, '', text(PW / 2, PH / 2, label, 60, { anchor: 'middle' }));
}
