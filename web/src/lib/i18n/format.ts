// Pure message formatting helpers (no Svelte runtime), unit-tested.

export type Params = Record<string, string | number | null | undefined>;

/**
 * Interpolates `{name}` placeholders and simple plurals `{count|one form|other form}`
 * where `#` inside a plural form is replaced by the (formatted) number.
 */
export function interpolate(msg: string, params: Params | undefined, numberFormat?: (n: number) => string): string {
  if (!params) return msg;
  const fmt = numberFormat ?? ((n: number) => String(n));
  return msg.replace(/\{(\w+)(?:\|([^|}]*)\|([^}]*))?\}/g, (whole, name: string, one?: string, other?: string) => {
    const v = params[name];
    if (v === undefined || v === null) return one !== undefined ? whole : '';
    if (one !== undefined && other !== undefined) {
      const n = typeof v === 'number' ? v : Number(v);
      const form = n === 1 ? one : other;
      return form.replace(/#/g, typeof v === 'number' ? fmt(v) : String(v));
    }
    return typeof v === 'number' ? fmt(v) : String(v);
  });
}

/** Picks the best locale for Intl formatting: a browser locale matching the UI language, else a sensible default. */
export function pickLocale(lang: string, browser: readonly string[]): string {
  const match = browser.find((l) => l.toLowerCase().split('-')[0] === lang);
  if (match) return match;
  return lang === 'de' ? 'de-DE' : 'en-GB';
}
