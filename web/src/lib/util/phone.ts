// Phone number helpers tuned for German numbers, but tolerant of anything E.164-like.

/** Removes formatting characters; converts a leading 00 to +. Keeps only digits and a leading '+'. */
export function normalizeNumber(input: string): string {
  let s = (input ?? '').trim();
  const plus = s.startsWith('+');
  s = s.replace(/[^\d]/g, '');
  if (plus) return '+' + s;
  if (s.startsWith('00')) return '+' + s.slice(2);
  return s;
}

/** Characters a user may type into a number field. */
export const NUMBER_CHARS = /^[\d\s+()\-/.]*$/;

export type NumberProblem = 'empty' | 'chars' | 'short' | 'long' | null;

export function numberProblem(input: string): NumberProblem {
  const raw = (input ?? '').trim();
  if (!raw) return 'empty';
  if (!NUMBER_CHARS.test(raw)) return 'chars';
  if (raw.indexOf('+') > 0) return 'chars';
  const digits = raw.replace(/\D/g, '');
  if (digits.length < 3) return 'short';
  if (digits.length > 20) return 'long';
  return null;
}

export function isValidNumber(input: string): boolean {
  return numberProblem(input) === null;
}

/** National significant digits for comparison: +49301 / 0049301 / 0301 → 301. */
export function comparableNumber(input: string): string {
  const n = normalizeNumber(input);
  if (n.startsWith('+49')) return n.slice(3);
  if (n.startsWith('+')) return n.slice(1);
  if (n.startsWith('0')) return n.slice(1);
  return n;
}

export function sameNumber(a: string, b: string): boolean {
  const x = comparableNumber(a);
  const y = comparableNumber(b);
  return x.length > 0 && x === y;
}

// Common German area codes without leading 0 (2- and 3-digit ones). Others default to 4 digits.
const AREA2 = new Set(['30', '40', '69', '89']);
const AREA3 = new Set([
  '201', '202', '203', '208', '209', '211', '212', '214', '221', '228', '231', '234', '241', '251',
  '261', '271', '281', '291', '331', '335', '340', '341', '345', '351', '361', '365', '371', '375',
  '381', '385', '391', '395', '421', '431', '441', '451', '461', '471', '481', '491', '511', '521',
  '531', '541', '551', '561', '571', '581', '591', '611', '621', '631', '641', '651', '661', '671',
  '681', '711', '721', '731', '741', '751', '761', '771', '781', '791', '821', '831', '841', '851',
  '861', '871', '881', '906', '911', '921', '931', '941', '951', '961', '971', '981', '991',
]);

function splitGerman(nsn: string): [string, string] {
  // Mobile: 15x, 16x, 17x → 3 digit prefix (e.g. 171, 152)
  if (/^1[5-7]/.test(nsn)) {
    const len = nsn.startsWith('15') ? 4 : 3;
    return [nsn.slice(0, len), nsn.slice(len)];
  }
  if (AREA2.has(nsn.slice(0, 2))) return [nsn.slice(0, 2), nsn.slice(2)];
  if (AREA3.has(nsn.slice(0, 3))) return [nsn.slice(0, 3), nsn.slice(3)];
  return [nsn.slice(0, 4), nsn.slice(4)];
}

/**
 * Pretty display of a number. Keeps user formatting if the input already contains spaces/dashes.
 * "+49301234567" → "+49 30 1234567", "0301234567" → "030 1234567".
 */
export function formatNumber(input: string | null | undefined): string {
  if (!input) return '';
  const raw = input.trim();
  if (/[\s\-/()]/.test(raw)) return raw.replace(/\s+/g, ' ');
  const n = normalizeNumber(raw);
  if (n.startsWith('+49') && n.length >= 8) {
    const [area, rest] = splitGerman(n.slice(3));
    return rest ? `+49 ${area} ${rest}` : `+49 ${area}`;
  }
  if (n.startsWith('0') && !n.startsWith('00') && n.length >= 6) {
    const [area, rest] = splitGerman(n.slice(1));
    return rest ? `0${area} ${rest}` : `0${area}`;
  }
  if (n.startsWith('+') && n.length > 6) {
    // Unknown country: group country code roughly.
    const cc = n.slice(1, 3);
    return `+${cc} ${n.slice(3)}`;
  }
  return n;
}

/** Station ID (TSI/CSID): max 20 chars of [0-9+ ]. */
export function stationIdProblem(id: string): 'chars' | 'long' | null {
  if (!/^[0-9+ ]*$/.test(id)) return 'chars';
  if (id.length > 20) return 'long';
  return null;
}

/** Turns a free-form number into a suggested station ID: "030 555-77 88" → "+49 30 5557788". */
export function suggestStationId(number: string): string {
  const f = formatNumber(normalizeNumber(number).startsWith('0') ? '+49' + normalizeNumber(number).slice(1) : number);
  return f.replace(/[^0-9+ ]/g, '').slice(0, 20);
}
