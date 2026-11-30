// Template rendering for header lines and forwarding filenames/subjects (client-side preview).

export interface DateParts {
  yyyy: string;
  yy: string;
  MM: string;
  dd: string;
  HH: string;
  mm: string;
  ss: string;
}

export function dateParts(date: Date, timeZone?: string): DateParts {
  let parts: Record<string, string> = {};
  try {
    const f = new Intl.DateTimeFormat('en-GB', {
      timeZone: timeZone || undefined,
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
      hourCycle: 'h23',
    });
    for (const p of f.formatToParts(date)) parts[p.type] = p.value;
  } catch {
    parts = {
      year: String(date.getFullYear()),
      month: String(date.getMonth() + 1).padStart(2, '0'),
      day: String(date.getDate()).padStart(2, '0'),
      hour: String(date.getHours()).padStart(2, '0'),
      minute: String(date.getMinutes()).padStart(2, '0'),
      second: String(date.getSeconds()).padStart(2, '0'),
    };
  }
  return {
    yyyy: parts.year,
    yy: parts.year.slice(-2),
    MM: parts.month,
    dd: parts.day,
    HH: parts.hour === '24' ? '00' : parts.hour,
    mm: parts.minute,
    ss: parts.second,
  };
}

/** Formats a date with tokens yyyy yy MM dd HH mm ss; everything else is literal. */
export function formatDatePattern(date: Date, pattern: string, timeZone?: string): string {
  const p = dateParts(date, timeZone);
  return pattern.replace(/yyyy|yy|MM|dd|HH|mm|ss/g, (tok) => p[tok as keyof DateParts]);
}

export const HEADER_PLACEHOLDERS = [
  'date',
  'station_name',
  'station_id',
  'recipient',
  'recipient_number',
  'subject',
  'page_label',
  'page',
  'pages',
] as const;
export type HeaderVar = (typeof HEADER_PLACEHOLDERS)[number];

export interface HeaderParts {
  left: string;
  center: string;
  right: string;
}

/** Replaces {name} placeholders from vars; unknown placeholders stay visible. */
export function fillPlaceholders(template: string, vars: Record<string, string | number>): string {
  return template.replace(/\{(\w+)\}/g, (whole, name: string) => (name in vars ? String(vars[name]) : whole));
}

/** Renders a header template "left|center|right" into its three parts. */
export function renderHeader(template: string, vars: Partial<Record<HeaderVar, string | number>>): HeaderParts {
  const segs = template.split('|');
  const fill = (s: string | undefined) => fillPlaceholders(s ?? '', vars as Record<string, string | number>).trim();
  return { left: fill(segs[0]), center: fill(segs[1]), right: fill(segs.slice(2).join('|')) };
}

export const FORWARD_PLACEHOLDERS = [
  'date:yyyy-MM-dd_HH-mm',
  'caller',
  'caller_name',
  'caller_display',
  'called',
  'number_label',
  'remote_id',
  'pages',
  'id',
] as const;

/** Renders forwarding templates with {date:FORMAT} support. */
export function renderForwardTemplate(
  template: string,
  vars: Record<string, string | number>,
  date: Date,
  timeZone?: string,
): string {
  return template.replace(/\{(\w+)(?::([^}]*))?\}/g, (whole, name: string, fmt?: string) => {
    if (name === 'date') return formatDatePattern(date, fmt || 'yyyy-MM-dd', timeZone);
    return name in vars ? String(vars[name]) : whole;
  });
}

/** Mirrors the server's filename sanitizing (approximation for previews). */
export function sanitizeFilename(name: string): string {
  return name
    .replace(/[\\/:*?"<>|\u0000-\u001f]/g, '_')
    .replace(/\s+/g, '_')
    .replace(/_+/g, '_')
    .replace(/^[._]+|[._]+$/g, '')
    .slice(0, 200);
}
