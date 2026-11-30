import { describe, expect, it } from 'vitest';
import { formatNumber, normalizeNumber, numberProblem, sameNumber, stationIdProblem, suggestStationId } from './phone';
import { formatDatePattern, renderForwardTemplate, renderHeader, sanitizeFilename } from './template';

describe('phone numbers', () => {
  it('normalizes formatting characters and 00 prefixes', () => {
    expect(normalizeNumber('030 / 555-77 88')).toBe('0305557788');
    expect(normalizeNumber('0049 30 5557788')).toBe('+49305557788');
    expect(normalizeNumber('+49 (30) 555 77 88')).toBe('+49305557788');
  });

  it('formats German numbers for display', () => {
    expect(formatNumber('+49305557788')).toBe('+49 30 5557788');
    expect(formatNumber('0305557788')).toBe('030 5557788');
    expect(formatNumber('03419876520')).toBe('0341 9876520');
    expect(formatNumber('+491711234567')).toBe('+49 171 1234567');
    expect(formatNumber('089123456')).toBe('089 123456');
  });

  it('keeps numbers the user already formatted', () => {
    expect(formatNumber('0341 98765-20')).toBe('0341 98765-20');
  });

  it('validates numbers', () => {
    expect(numberProblem('')).toBe('empty');
    expect(numberProblem('12')).toBe('short');
    expect(numberProblem('030 abc')).toBe('chars');
    expect(numberProblem('030+123')).toBe('chars');
    expect(numberProblem('1'.repeat(21))).toBe('long');
    expect(numberProblem('+49 30 5557788')).toBeNull();
  });

  it('compares numbers across notations', () => {
    expect(sameNumber('030 5557788', '+49 30 5557788')).toBe(true);
    expect(sameNumber('0049305557788', '030/5557788')).toBe(true);
    expect(sameNumber('030 5557788', '030 5557789')).toBe(false);
  });

  it('checks and suggests station IDs', () => {
    expect(stationIdProblem('+49 30 5557788')).toBeNull();
    expect(stationIdProblem('Fax-Büro')).toBe('chars');
    expect(stationIdProblem('+49 30 55577881234567')).toBe('long');
    expect(suggestStationId('030 5557788')).toBe('+49 30 5557788');
  });
});

describe('templates', () => {
  const date = new Date('2026-11-30T13:05:09Z');

  it('formats date patterns in a time zone', () => {
    expect(formatDatePattern(date, 'dd.MM.yyyy HH:mm', 'Europe/Berlin')).toBe('30.11.2026 14:05');
    expect(formatDatePattern(date, 'yyyy-MM-dd_HH-mm-ss', 'UTC')).toBe('2026-11-30_13-05-09');
    expect(formatDatePattern(date, 'dd.MM.yy', 'Europe/Berlin')).toBe('30.11.26');
  });

  it('renders the three-part header line', () => {
    const h = renderHeader('{date}  {station_name}|{subject}|{page_label} {page}/{pages}', {
      date: '30.11.2026 14:05',
      station_name: 'Kanzlei Weber',
      subject: 'Vollmacht',
      page_label: 'Seite',
      page: 1,
      pages: 3,
    });
    expect(h).toEqual({ left: '30.11.2026 14:05  Kanzlei Weber', center: 'Vollmacht', right: 'Seite 1/3' });
  });

  it('keeps unknown placeholders and missing parts', () => {
    expect(renderHeader('{foo}', {})).toEqual({ left: '{foo}', center: '', right: '' });
  });

  it('renders forwarding filename templates with date formats', () => {
    const out = renderForwardTemplate(
      '{date:yyyy-MM-dd_HH-mm}_{caller_display}_{pages}p',
      { caller_display: 'Müller & Söhne GmbH', pages: 2 },
      date,
      'Europe/Berlin',
    );
    expect(out).toBe('2026-11-30_14-05_Müller & Söhne GmbH_2p');
    expect(sanitizeFilename(out)).toBe('2026-11-30_14-05_Müller_&_Söhne_GmbH_2p');
  });

  it('sanitizes path separators and reserved characters', () => {
    expect(sanitizeFilename('a/b\\c:d*e?"f<g>h|i')).toBe('a_b_c_d_e_f_g_h_i');
  });
});
