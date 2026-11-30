import { describe, expect, it } from 'vitest';
import { en } from './en';
import { de } from './de';
import { interpolate, pickLocale } from './format';

const placeholders = (s: string) =>
  [...s.matchAll(/\{(\w+)(?:\|[^}]*)?\}/g)].map((m) => m[1]).sort();

describe('i18n dictionaries', () => {
  it('de and en have identical keys', () => {
    const a = Object.keys(en).sort();
    const b = Object.keys(de).sort();
    expect(b.filter((k) => !a.includes(k))).toEqual([]);
    expect(a.filter((k) => !b.includes(k))).toEqual([]);
  });

  it('no empty translations (except intentionally empty hints)', () => {
    for (const [k, v] of Object.entries(de)) {
      if (en[k as keyof typeof en] === '') continue;
      expect(v, k).not.toBe('');
    }
  });

  it('uses the same placeholders in both languages', () => {
    for (const k of Object.keys(en) as (keyof typeof en)[]) {
      expect(placeholders(de[k]), k).toEqual(placeholders(en[k]));
    }
  });

  it('translates every fax failure code', () => {
    const codes = [
      'no_remote_fax', 'incompatible', 'training_failed', 'page_rejected', 'no_response', 'remote_disconnect',
      'ecm_failure', 'decode_failure', 'cancelled', 'protocol', 'busy', 'no_answer', 'rejected', 'not_registered',
      'network', 'hung_up',
    ];
    for (const c of codes) {
      expect(Object.keys(en)).toContain(`fail.${c}`);
      expect(Object.keys(en)).toContain(`fail.${c}.hint`);
    }
  });

  it('translates every documented API error code', () => {
    for (const c of ['unauthorized', 'forbidden', 'not_found', 'validation', 'conflict', 'payload_too_large', 'unsupported_file',
      'internal', 'managed_by_config', 'invalid_credentials', 'too_many_attempts', 'encrypted_document', 'invalid_document', 'last_admin']) {
      expect(Object.keys(en)).toContain(`err.${c}`);
    }
  });
});

describe('interpolate', () => {
  it('fills named placeholders', () => {
    expect(interpolate('Hello {name}!', { name: 'Anna' })).toBe('Hello Anna!');
  });
  it('handles plurals with #', () => {
    expect(interpolate('{n|# Seite|# Seiten}', { n: 1 })).toBe('1 Seite');
    expect(interpolate('{n|# Seite|# Seiten}', { n: 3 })).toBe('3 Seiten');
    expect(interpolate('{n|# page|# pages}', { n: 0 })).toBe('0 pages');
  });
  it('formats numbers with the given formatter', () => {
    expect(interpolate('{n} bit/s', { n: 14400 }, (x) => x.toLocaleString('de-DE'))).toBe('14.400 bit/s');
  });
  it('leaves the message alone without params', () => {
    expect(interpolate('{x}', undefined)).toBe('{x}');
  });
});

describe('pickLocale', () => {
  it('prefers a browser locale matching the UI language', () => {
    expect(pickLocale('de', ['en-US', 'de-AT'])).toBe('de-AT');
    expect(pickLocale('en', ['de-DE'])).toBe('en-GB');
    expect(pickLocale('de', [])).toBe('de-DE');
  });
});
