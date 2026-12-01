// In-memory state and realistic German seed data for the mock API.
import type {
  AccountStatus,
  ApiToken,
  Attempt,
  Contact,
  Draft,
  Fax,
  ForwardFolder,
  ForwardRule,
  Job,
  JournalEntry,
  LogLine,
  Recipient,
  Settings,
  SipAccount,
  SipPreset,
  TransmissionInfo,
  Upload,
  User,
  DraftItem,
  DraftOptions,
} from '../src/lib/api/types';
import { DAY, HOUR, MIN, iso, normalizeNumber, rng, uuid } from './util.ts';
import type { DocStyle, Sender, SourceDoc } from './render.ts';

export interface StoredUser extends User {
  password: string | null;
}
export interface StoredToken extends ApiToken {
  user_id: string;
  secret: string;
}
export interface StoredUpload extends Upload {
  doc: SourceDoc;
}
export interface FaxMeta {
  style: DocStyle;
  seed: number;
  sender: Sender;
  station: string; // remote station name for header line
  subject?: string;
}
export interface JobDoc {
  items: DraftItem[];
  options: DraftOptions;
  cover: { enabled: boolean; message: string };
  subject: string;
}

const env = (k: string): boolean => process.env[k] === '1' || process.env[k] === 'true';
export const MOCK_SETUP = env('MOCK_SETUP');
export const MOCK_LOGIN = env('MOCK_LOGIN');
export const MOCK_EMPTY = env('MOCK_EMPTY') || MOCK_SETUP;

const T0 = Date.now();
const ago = (ms: number) => iso(T0 - ms);

export const OUR_SENDER: Sender = {
  name: 'Kanzlei Weber & Partner',
  line2: 'Kurfürstendamm 112',
  city: '10711 Berlin',
  phone: '030 5557780',
  fax: '030 5557788',
  person: 'Julia Weber, Rechtsanwältin',
};

export function defaultSettings(): Settings {
  return {
    general: {
      language: 'de',
      station_name: 'Kanzlei Weber',
      station_id: '+49 30 5557788',
      company: 'Kanzlei Weber & Partner',
      email: 'kanzlei@weber-partner.de',
      date_format: 'dd.MM.yyyy HH:mm',
      time_zone: 'Europe/Berlin',
    },
    fax: {
      ecm: true,
      max_speed: 'v34_33600',
      allow_2d_compression: true,
      default_resolution: 'fine',
      header_enabled: true,
      header_template: '{date}  {station_name}  {station_id}|{subject}|{page_label} {page}/{pages}',
      cover_page_default: false,
      cover_logo: false,
      retries: 3,
      retry_interval_minutes: 5,
      retry_on: ['busy', 'no_answer', 'fax_error', 'network'],
      ring_timeout_seconds: 60,
      max_concurrent_sends: 1,
      default_dither: 'threshold',
      default_threshold: 160,
      default_fit: 'contain',
      default_auto_rotate: true,
    },
    receive: {
      enabled: true,
      answer_delay_seconds: 0,
      answer_tone: false,
      reject_anonymous: false,
      blocked_numbers: ['0900*', '+49 180 5123456'],
      retention_days: 0,
      mark_read_on_open: true,
    },
    sip: {
      bind: '0.0.0.0:5060',
      rtp_port_min: 40000,
      rtp_port_max: 40100,
      public_ip: null,
      stun_server: null,
      use_rport: true,
      keepalive_secs: 30,
    },
    smtp: {
      host: 'smtp.ionos.de',
      port: 587,
      security: 'starttls',
      username: 'fax@weber-partner.de',
      password_set: true,
      from: 'MecoFax <fax@weber-partner.de>',
    },
    notifications: {
      email_on_send_failure: 'kanzlei@weber-partner.de',
      email_on_send_success: '',
      browser_notifications: true,
    },
    security: { require_login: MOCK_LOGIN, session_days: 30 },
    storage: { keep_sent_documents_days: 0 },
    ui: { theme: 'system' },
  };
}

export const presets: SipPreset[] = [
  {
    id: 'fritzbox',
    name: 'FRITZ!Box (IP-Telefon)',
    registrar: 'fritz.box',
    transport: 'udp',
    t38: 'accept',
    hint_de:
      'Legen Sie in der FRITZ!Box unter Telefonie → Telefoniegeräte → „Neues Gerät einrichten“ ein „Telefon (mit und ohne Anrufbeantworter)“ vom Typ „LAN/WLAN (IP-Telefon)“ an. Benutzername und Kennwort von dort hier eintragen und die Faxnummer(n) zuweisen.',
    hint_en:
      'In the FRITZ!Box go to Telephony → Telephony Devices → "Configure New Device", choose "Telephone (with and without answering machine)" → "LAN/WLAN (IP telephone)". Enter the username and password from there and assign the fax number(s).',
  },
  {
    id: 'telekom',
    name: 'Deutsche Telekom (MagentaZuhause)',
    registrar: 'tel.t-online.de',
    transport: 'udp',
    t38: 'accept',
    hint_de: 'Benutzername ist Ihre Rufnummer mit Vorwahl (z. B. 0301234567), Authentifizierung mit der E-Mail-Adresse und dem Passwort Ihres Telekom-Logins. T.38 wird unterstützt.',
    hint_en: 'Username is your phone number incl. area code (e.g. 0301234567); authenticate with the email address and password of your Telekom login. T.38 is supported.',
  },
  {
    id: 'sipgate',
    name: 'sipgate',
    registrar: 'sipgate.de',
    transport: 'udp',
    t38: 'off',
    hint_de: 'SIP-ID und SIP-Passwort finden Sie im sipgate-Webinterface unter „Telefone“. sipgate unterstützt kein T.38 – Fax läuft über G.711.',
    hint_en: 'Find the SIP ID and SIP password in the sipgate web interface under "Phones". sipgate does not support T.38 – fax uses G.711.',
  },
  {
    id: 'easybell',
    name: 'easybell',
    registrar: 'sip.easybell.de',
    transport: 'udp',
    t38: 'accept',
    hint_de: 'Zugangsdaten im easybell-Kundenportal unter „Telefonie → SIP-Daten“. T.38 ist für Fax empfohlen.',
    hint_en: 'Credentials are in the easybell customer portal under "Telephony → SIP data". T.38 is recommended for fax.',
  },
  {
    id: 'generic',
    name: 'Andere SIP-Anlage / Other SIP server',
    registrar: '',
    transport: 'udp',
    t38: 'accept',
    hint_de: 'Tragen Sie Registrar, Benutzername und Passwort Ihrer Telefonanlage oder Ihres Anbieters ein.',
    hint_en: 'Enter the registrar, username and password of your PBX or provider.',
  },
];

// ---------- Contacts ----------
interface ContactSeed {
  name: string;
  company: string;
  numbers: [string, string][];
  phone?: string;
  email?: string;
  favorite?: boolean;
  style: DocStyle;
  street: string;
  city: string;
  station: string;
  remote_id: string;
  notes?: string;
}

const contactSeeds: ContactSeed[] = [
  { name: 'Dr. Anna Schmidt', company: 'Praxis Dr. Schmidt', numbers: [['Praxis', '+49 30 8812345']], phone: '+49 30 8812340', email: 'praxis@dr-schmidt-berlin.de', favorite: true, style: 'medical', street: 'Schloßstraße 4', city: '12163 Berlin', station: 'PRAXIS DR SCHMIDT', remote_id: '+49 30 8812345' },
  { name: 'Thomas Müller', company: 'Müller & Söhne GmbH', numbers: [['Zentrale', '0341 98765-20'], ['Einkauf', '0341 98765-29']], phone: '0341 98765-0', email: 't.mueller@mueller-soehne.de', favorite: true, style: 'invoice', street: 'Industriestraße 17', city: '04129 Leipzig', station: 'MUELLER SOEHNE', remote_id: '+49 341 987650' },
  { name: 'Michael Becker', company: 'Steuerbüro Becker', numbers: [['Büro', '+49 40 4433221']], phone: '+49 40 4433220', email: 'info@stb-becker.de', favorite: true, style: 'letter', street: 'Mönckebergstraße 9', city: '20095 Hamburg', station: 'STB BECKER HH', remote_id: '+49 40 4433221', notes: 'Jahresabschluss bis 31.03.' },
  { name: 'Kundenservice', company: 'Stadtwerke Leipzig GmbH', numbers: [['Kundenservice', '0341 121-3003']], phone: '0341 121-3333', style: 'utility', street: 'Eutritzscher Straße 17', city: '04105 Leipzig', station: 'SWL KUNDENSERVICE', remote_id: '+49 341 1213003' },
  { name: 'Geschäftsstelle Abt. 213', company: 'Amtsgericht Charlottenburg', numbers: [['Geschäftsstelle', '030 90177-114']], phone: '030 90177-0', style: 'court', street: 'Amtsgerichtsplatz 1', city: '14057 Berlin', station: 'AG CHARLOTTENBURG', remote_id: '+49 30 90177114' },
  { name: 'Petra Krüger', company: 'Hausverwaltung Krüger', numbers: [['Büro', '+49 30 7766551']], phone: '+49 30 776655', email: 'p.krueger@hv-krueger.de', style: 'note', street: 'Hauptstraße 88', city: '10827 Berlin', station: 'HV KRUEGER', remote_id: '+49 30 7766551' },
  { name: 'Jens Hoffmann', company: 'Bürobedarf Hoffmann KG', numbers: [['Bestellannahme', '089 2345678-9']], phone: '089 2345678-0', email: 'bestellung@hoffmann-buero.de', style: 'order', street: 'Landsberger Str. 302', city: '80687 München', station: 'BUEROBEDARF HOFFMANN', remote_id: '+49 89 23456789' },
  { name: 'Dr. Klaus Wagner', company: 'Notariat Dr. Wagner', numbers: [['Sekretariat', '+49 221 9988771'], ['Direkt', '+49 221 9988775']], phone: '+49 221 998877', favorite: true, style: 'letter', street: 'Hohe Straße 52', city: '50667 Köln', station: 'NOTAR DR WAGNER', remote_id: '+49 221 9988771' },
  { name: 'Sabine Schneider', company: 'Autohaus Schneider', numbers: [['Werkstatt', '0711 556677-11']], phone: '0711 556677-0', style: 'invoice', street: 'Heilbronner Str. 220', city: '70191 Stuttgart', station: 'AUTOHAUS SCHNEIDER', remote_id: '+49 711 55667711' },
  { name: 'Lukas Fischer', company: 'Versicherungsbüro Fischer', numbers: [['Büro', '06221 334455']], email: 'l.fischer@vb-fischer.de', style: 'letter', street: 'Bergheimer Str. 21', city: '69115 Heidelberg', station: 'VB FISCHER', remote_id: '+49 6221 334455' },
  { name: 'Veranlagungsstelle', company: 'Finanzamt Mitte/Tiergarten', numbers: [['Veranlagung', '030 9024-28111']], style: 'court', street: 'Neue Jakobstraße 6–7', city: '10179 Berlin', station: 'FA MITTE TIERGARTEN', remote_id: '+49 30 902428111' },
  { name: 'Karl Zimmermann', company: 'Zimmermann Elektrotechnik', numbers: [['Büro', '+49 351 4455661']], phone: '+49 351 445566', style: 'order', street: 'Königsbrücker Str. 40', city: '01099 Dresden', station: 'ZIMMERMANN ELEKTRO', remote_id: '+49 351 4455661' },
];

export interface State {
  settings: Settings;
  managed: string[];
  setupRequired: boolean;
  users: StoredUser[];
  sessions: Map<string, { userId: string; expires: number }>;
  tokens: StoredToken[];
  accounts: SipAccount[];
  accountPasswords: Map<string, string>;
  status: AccountStatus[];
  uploads: Map<string, StoredUpload>;
  drafts: Draft[];
  jobs: Job[];
  jobDocs: Map<string, JobDoc>;
  faxes: Fax[];
  faxMeta: Map<string, FaxMeta>;
  contacts: Contact[];
  contactMeta: Map<string, ContactSeed>;
  rules: ForwardRule[];
  folders: ForwardFolder[];
  journal: JournalEntry[];
  logs: LogLine[];
  coverLogo: { mime: string; data: Buffer } | null;
  startedAt: number;
}

export const state: State = {
  settings: defaultSettings(),
  managed: ['sip.bind', 'storage.keep_sent_documents_days'],
  setupRequired: MOCK_SETUP,
  users: [],
  sessions: new Map(),
  tokens: [],
  accounts: [],
  accountPasswords: new Map(),
  status: [],
  uploads: new Map(),
  drafts: [],
  jobs: [],
  jobDocs: new Map(),
  faxes: [],
  faxMeta: new Map(),
  contacts: [],
  contactMeta: new Map(),
  rules: [],
  folders: [
    { path: '/mnt/faxe', writable: true, free_bytes: 412_000_000_000 },
    { path: '/mnt/nas/scans', writable: true, free_bytes: 1_830_000_000_000 },
    { path: '/mnt/readonly', writable: false, free_bytes: 0 },
  ],
  journal: [],
  logs: [],
  coverLogo: null,
  startedAt: T0 - 3 * DAY - 4 * HOUR - 17 * MIN,
};

// ---------- helpers used across modules ----------
export function allNumbers() {
  return state.accounts.flatMap((a) => a.numbers.map((n) => ({ ...n, id: n.id as string, account_id: a.id, account_name: a.name })));
}

export function findNumber(id: string | null | undefined) {
  if (!id) return allNumbers().find((n) => n.default_send) ?? allNumbers()[0];
  return allNumbers().find((n) => n.id === id);
}

export function contactByNumber(number: string): Contact | undefined {
  const n = normalizeNumber(number);
  if (!n) return undefined;
  return state.contacts.find((c) => c.fax_numbers.some((f) => normalizeNumber(f.number) === n));
}

export function callerDisplay(f: Fax): string {
  return f.contact?.name || f.caller_name || f.caller_number || 'Unbekannt';
}

export function draftDefaults(): DraftOptions {
  const f = state.settings.fax;
  return {
    resolution: f.default_resolution,
    dither: f.default_dither,
    threshold: f.default_threshold,
    brightness: 0,
    contrast: 0,
    fit: f.default_fit,
    auto_rotate: f.default_auto_rotate,
    ecm: null,
    max_speed: null,
    header: null,
  };
}

export function addLog(level: LogLine['level'], target: string, message: string, at = Date.now()): void {
  state.logs.push({ at: iso(at), level, target, message });
  if (state.logs.length > 1000) state.logs.splice(0, state.logs.length - 1000);
}

// ---------- seeding ----------
function seedUsers() {
  state.users.push(
    { id: uuid(), username: 'admin', display_name: 'Julia Weber', email: 'j.weber@weber-partner.de', role: 'admin', language: null, created_at: ago(40 * DAY), password: 'admin' },
    { id: uuid(), username: 'sekretariat', display_name: 'Sabine Lorenz', email: 's.lorenz@weber-partner.de', role: 'user', language: 'de', created_at: ago(38 * DAY), password: 'fax' },
  );
  const admin = state.users[0];
  state.tokens.push({ id: uuid(), user_id: admin.id, name: 'Scanner Flur (Scan-to-Fax)', prefix: 'mfx_7f3a', secret: 'mfx_7f3a' + 'x'.repeat(28), created_at: ago(20 * DAY), last_used_at: ago(2 * HOUR), expires_at: null });
}

const N1 = uuid();
const N2 = uuid();

function seedAccounts() {
  const id = uuid();
  state.accounts.push({
    id,
    name: 'FRITZ!Box',
    enabled: true,
    registrar: 'fritz.box',
    outbound_proxy: null,
    transport: 'udp',
    username: 'mecofax620',
    auth_username: null,
    password_set: true,
    domain: null,
    register: true,
    register_expires: 300,
    codecs: ['pcma', 'pcmu'],
    t38: 'accept',
    managed: false,
    numbers: [
      { id: N1, number: '030 5557788', label: 'Büro', receive: true, send: true, default_send: true, outgoing_caller_id: null, dial_prefix: null, station_id: null, inbox_label: null, forward_rule_ids: [] },
      { id: N2, number: '030 5557789', label: 'Buchhaltung', receive: true, send: true, default_send: false, outgoing_caller_id: null, dial_prefix: null, station_id: '+49 30 5557789', inbox_label: 'Buchhaltung', forward_rule_ids: [] },
    ],
  });
  state.accountPasswords.set(id, 'geheim');
  state.status.push({ account_id: id, registration: { state: 'registering' }, contact: null });
}

function seedContacts() {
  contactSeeds.forEach((s, i) => {
    const c: Contact = {
      id: uuid(),
      name: s.name,
      company: s.company,
      fax_numbers: s.numbers.map(([label, number]) => ({ label, number })),
      phone: s.phone ?? '',
      email: s.email ?? '',
      notes: s.notes ?? '',
      favorite: !!s.favorite,
      created_at: ago((60 - i) * DAY),
      updated_at: ago((30 - i) * DAY),
      last_used_at: i % 3 === 0 ? ago(i * DAY + 3 * HOUR) : null,
    };
    state.contacts.push(c);
    state.contactMeta.set(c.id, s);
  });
}

function info(r: () => number, remote: string | null, t38: boolean, pages = 1): TransmissionInfo {
  const fast = r() > 0.25;
  const v34 = !t38 && r() > 0.6;
  const ecm = v34 || r() > 0.2;
  const modulation = v34 ? 'V.34 33600' : fast ? 'V.17 14400' : 'V.29 9600';
  const resolution = r() > 0.3 ? 'fine' : 'standard';
  const compression = ecm ? 'MMR' : pickC(r).toUpperCase();
  let t = 0;
  const log: { t_ms: number; warn?: boolean; text: string }[] = [];
  const add = (dt: number, text: string, warn = false) => log.push({ t_ms: (t += dt), text, ...(warn ? { warn } : {}) });
  add(0, 'call is on G.711 PCMA');
  if (t38) add(2100, 'remote switched the call to T.38 version 0, max 14400 bit/s');
  add(10, 'start (Receiver, id "+49 30 1234567")');
  if (v34) {
    add(2000, '>> ANSam (V.8 answer tone)');
    add(900, '<< V.8 CM (V.34 HDX), sending JM');
    add(400, '>> V.8 JM (V.34 HDX)');
    add(600, '<< V.8 CJ, starting V.34 Phase 2');
    add(10, 'V.34 startup, up to 33600 bit/s');
    add(3800, 'V.34 ready: V.34 33600, control channel 1200 bit/s');
  }
  add(2000, `remote id "${remote ?? ''}"`);
  add(300, `<< DCS ${modulation} ${resolution === 'fine' ? 'Fine' : 'Standard'} ${compression} A4${ecm ? ' ECM' : ''} scan=0ms`);
  if (!v34) add(1500, 'TCF ok: 2725 octets, zero run 2700 (need 1620)');
  add(0, `negotiated ${modulation} ${resolution === 'fine' ? 'Fine' : 'Standard'} ${compression} A4${ecm ? ' ECM' : ''} scan=0ms`);
  add(0, '>> CFR');
  const bad = r() > 0.8 ? 1 + Math.floor(r() * 30) : 0;
  for (let p = 0; p < pages; p++) {
    if (ecm && p === 0 && r() > 0.6) add(3200, '>> PPR (3 of 64 frames missing)');
    add(5200, `page ${p} received: 1728x${resolution === 'fine' ? 2324 : 1162} ${p === pages - 1 ? bad : 0} bad rows`);
    add(0, '>> MCF');
  }
  add(2900, '<< DCN');
  add(0, `finished: success=true pages=${pages} error=None`);
  if (!v34) add(600, `Super G3 (V.34) not used: ${t38 ? 'T.38 below version 3 (max V.17 14400)' : 'answer tone is off, no ANSam sent'}`);
  return {
    remote_id: remote,
    bit_rate: v34 ? 33600 : fast ? 14400 : 9600,
    ecm,
    compression,
    resolution,
    transport: t38 ? 't38' : 'g711',
    modulation,
    codec: 'PCMA',
    t38: t38 ? { version: 0, max_bit_rate: 14400, rate_management: 'transferredTCF', error_correction: 'redundancy', remote_initiated: true } : null,
    v34: v34 ? 'used' : t38 ? 't38_version' : 'answer_tone_off',
    fallbacks: !v34 && !fast ? ['V.29 9600'] : [],
    pages: Array.from({ length: pages }, (_, i) => ({
      number: i + 1,
      width: 1728,
      height: resolution === 'fine' ? 2324 : 1162,
      bad_rows: i === pages - 1 ? bad : 0,
    })),
    log,
  };
}
function pickC(r: () => number) {
  const v = r();
  return v > 0.5 ? 'mmr' : v > 0.2 ? 'mr' : 'mh';
}

const SUBJECTS = ['Ihre Anfrage', 'Auftragsbestätigung', 'Unterlagen zur Akte Schulze', 'Terminbestätigung', 'Rückfragen zum Vertrag', 'Mahnung', 'Kostenvoranschlag'];

function seedFaxes() {
  const r = rng(42);
  type Spec = { ago: number; c: number | { number: string; name: string | null; station: string; style: DocStyle }; pages: number; read?: boolean; starred?: boolean; archived?: boolean; status?: Fax['status']; failure?: Fax['failure']; num?: 1 | 2; note?: string };
  const specs: Spec[] = [
    { ago: 18 * MIN, c: 1, pages: 2, num: 2 },
    { ago: 1 * HOUR + 12 * MIN, c: 0, pages: 1 },
    { ago: 2 * HOUR + 40 * MIN, c: { number: '+49 89 21098765', name: 'KANZLEI ROTH', station: 'RA ROTH MUENCHEN', style: 'letter' }, pages: 3 },
    { ago: 4 * HOUR + 5 * MIN, c: 5, pages: 1, read: true, starred: true },
    { ago: 5 * HOUR + 30 * MIN, c: 4, pages: 2, read: true, starred: true },
    { ago: 1 * DAY + 2 * HOUR, c: 3, pages: 2, read: true, num: 2 },
    { ago: 1 * DAY + 5 * HOUR, c: { number: '0152 33445566', name: null, station: '', style: 'note' }, pages: 1, read: true },
    { ago: 2 * DAY + 1 * HOUR, c: 6, pages: 1, read: true, status: 'partial', failure: { code: 'remote_disconnect', message: 'The remote side hung up during page 1' } },
    { ago: 2 * DAY + 3 * HOUR, c: 2, pages: 4, read: true, note: 'An StB weitergeleitet, Rückruf am Montag.' },
    { ago: 3 * DAY + 6 * HOUR, c: 7, pages: 2, read: true },
    { ago: 4 * DAY + 2 * HOUR, c: { number: '+49 69 5554433', name: 'WERBUNG AG', station: 'FAX-MAILING', style: 'generic' }, pages: 0, read: true, status: 'failed', failure: { code: 'training_failed', message: 'Training failed at all speeds' } },
    { ago: 6 * DAY + 4 * HOUR, c: 8, pages: 1, read: true, num: 2 },
    { ago: 7 * DAY + 1 * HOUR, c: 1, pages: 3, read: true, num: 2, starred: true },
    { ago: 9 * DAY + 7 * HOUR, c: 10, pages: 2, read: true },
    { ago: 11 * DAY + 2 * HOUR, c: 9, pages: 1, read: true },
    { ago: 13 * DAY + 5 * HOUR, c: 11, pages: 2, read: true, archived: true },
    { ago: 16 * DAY + 3 * HOUR, c: 0, pages: 1, read: true },
    { ago: 19 * DAY + 6 * HOUR, c: 4, pages: 3, read: true, archived: true },
  ];
  const acc = state.accounts[0];
  for (const s of specs) {
    const id = uuid();
    let caller_number: string, caller_name: string | null, station: string, style: DocStyle, sender: Sender, remote: string | null;
    let contact: Fax['contact'] = null;
    if (typeof s.c === 'number') {
      const c = state.contacts[s.c];
      const meta = contactSeeds[s.c];
      caller_number = c.fax_numbers[0].number;
      caller_name = meta.station;
      station = meta.station;
      style = meta.style;
      sender = { name: c.company || c.name, line2: meta.street, city: meta.city, phone: c.phone, fax: c.fax_numbers[0].number, person: c.name };
      remote = meta.remote_id;
      contact = { id: c.id, name: c.name, company: c.company };
    } else {
      caller_number = s.c.number;
      caller_name = s.c.name;
      station = s.c.station;
      style = s.c.style;
      sender = { name: s.c.name ? s.c.name.replace(/\b\w/g, (m) => m) : 'Privat', line2: 'Leopoldstraße 31', city: '80802 München', fax: s.c.number, person: 'Dr. Felix Roth' };
      remote = s.c.station ? s.c.number : null;
    }
    const num = s.num === 2 ? acc.numbers[1] : acc.numbers[0];
    const t38 = r() > 0.4;
    const fax: Fax = {
      id,
      received_at: ago(s.ago),
      account_id: acc.id,
      number_id: num.id ?? null,
      called_number: num.number.replace(/\D/g, ''),
      caller_number,
      caller_name,
      contact,
      remote_id: remote,
      pages: s.pages,
      status: s.status ?? 'ok',
      failure: s.failure ?? null,
      info: info(r, remote, t38, s.pages),
      duration_secs: s.pages ? 18 + s.pages * (25 + Math.floor(r() * 20)) : 14,
      read: !!s.read,
      archived: !!s.archived,
      starred: !!s.starred,
      label: num.inbox_label,
      note: s.note ?? '',
      forwarding: [],
    };
    state.faxes.push(fax);
    state.faxMeta.set(id, { style, seed: Math.floor(r() * 100000), sender, station, subject: pickS(r) });
  }
  state.faxes.sort((a, b) => b.received_at.localeCompare(a.received_at));
}
const pickS = (r: () => number) => SUBJECTS[Math.floor(r() * SUBJECTS.length)];

function seedUploads(): Record<string, string> {
  const mk = (filename: string, pages: number, style: DocStyle, seed: number, subject: string) => {
    const id = uuid();
    state.uploads.set(id, {
      id,
      filename,
      kind: 'pdf',
      size: 48_000 + pages * 61_000,
      source_pages: pages,
      created_at: ago(10 * DAY),
      doc: { kind: 'pdf', filename, mime: 'application/pdf', data: Buffer.alloc(0), pages, synthetic: { style, seed, sender: OUR_SENDER, subject } },
    });
    return id;
  };
  return {
    angebot: mk('Angebot_2026-114.pdf', 2, 'letter', 114, 'Angebot Nr. 2026-114'),
    vollmacht: mk('Vollmacht_Schulze.pdf', 1, 'letter', 77, 'Vollmacht in Sachen Schulze'),
    rechnung: mk('Rechnung_RE-2026-0815.pdf', 2, 'invoice', 815, 'Rechnung RE-2026-0815'),
    bestellung: mk('Bestellung_Buerobedarf.pdf', 1, 'order', 33, 'Bestellung'),
    schriftsatz: mk('Schriftsatz_Az_213C1234-26.pdf', 3, 'letter', 213, 'Az. 213 C 1234/26'),
  };
}

function attempt(n: number, start: number, result: Attempt['result'], pages: number, inf: TransmissionInfo, detail: Attempt['detail'] = {}): Attempt {
  const dur = result === 'success' ? 20 + pages * 31 : result === 'busy' || result === 'no_answer' ? (result === 'busy' ? 2 : 60) : 45;
  return { number: n, started_at: iso(start), ended_at: iso(start + dur * 1000), result, detail, info: result === 'success' || result === 'fax_error' ? inf : {}, pages_sent: result === 'success' ? pages : 0, duration_secs: dur };
}

function seedJobs(up: Record<string, string>) {
  const r = rng(7);
  const admin = state.users[0]?.id ?? 'admin';
  const rc = (ci: number, ni = 0): Recipient => {
    const c = state.contacts[ci];
    return { number: c.fax_numbers[ni].number, name: c.name, company: c.company, contact_id: c.id };
  };
  type JS = { ago: number; rcpt: Recipient; doc: string[]; subject: string; status: Job['status']; attempts: [Attempt['result'], number, Attempt['detail']?][]; cover?: boolean; schedule?: number; next?: number; from?: string };
  const specs: JS[] = [
    { ago: 35 * MIN, rcpt: rc(2), doc: [up.schriftsatz], subject: 'Az. 213 C 1234/26 – Schriftsatz', status: 'sent', attempts: [['success', 0]], cover: true },
    { ago: 2 * HOUR, rcpt: rc(1, 1), doc: [up.bestellung], subject: 'Bestellung Büromaterial', status: 'retry_wait', attempts: [['busy', 0, { sip_code: 486 }]], next: 4 * MIN },
    { ago: 3 * HOUR, rcpt: rc(4), doc: [up.schriftsatz], subject: 'Stellungnahme', status: 'sent', attempts: [['busy', 0, { sip_code: 486 }], ['success', 5 * MIN]] },
    { ago: 5 * HOUR, rcpt: { number: '+49 30 1234513', name: '', company: '', contact_id: null }, doc: [up.vollmacht], subject: 'Vollmacht', status: 'failed', attempts: [['fax_error', 0, { fax_error: 'no_remote_fax', message: 'No fax tone detected' }], ['fax_error', 5 * MIN, { fax_error: 'no_remote_fax' }], ['fax_error', 10 * MIN, { fax_error: 'no_remote_fax' }], ['fax_error', 15 * MIN, { fax_error: 'no_remote_fax' }]] },
    { ago: 1 * DAY + 2 * HOUR, rcpt: rc(0), doc: [up.angebot], subject: 'Angebot', status: 'sent', attempts: [['success', 0]], cover: true },
    { ago: 1 * DAY + 4 * HOUR, rcpt: rc(7), doc: [up.vollmacht, up.angebot], subject: 'Vollmacht und Entwurf Kaufvertrag', status: 'sent', attempts: [['success', 0]], cover: true },
    { ago: 1 * DAY + 6 * HOUR, rcpt: rc(9), doc: [up.rechnung], subject: 'Schadensmeldung', status: 'failed', attempts: [['no_answer', 0, { sip_code: 480 }], ['no_answer', 5 * MIN, { sip_code: 480 }], ['no_answer', 10 * MIN, { sip_code: 480 }], ['no_answer', 15 * MIN, { sip_code: 480 }]] },
    { ago: 2 * DAY + 1 * HOUR, rcpt: rc(10), doc: [up.rechnung], subject: 'Einspruch Steuerbescheid 2025', status: 'sent', attempts: [['success', 0]] },
    { ago: 2 * DAY + 5 * HOUR, rcpt: rc(11), doc: [up.bestellung], subject: 'Auftrag Elektroinstallation', status: 'failed', attempts: [['fax_error', 0, { fax_error: 'incompatible', message: 'Remote does not support the requested resolution' }]] },
    { ago: 3 * DAY + 3 * HOUR, rcpt: rc(3), doc: [up.angebot], subject: 'Zählerstand', status: 'sent', attempts: [['success', 0]] },
    { ago: 4 * DAY + 2 * HOUR, rcpt: rc(5), doc: [up.vollmacht], subject: 'Mietvertrag Whg. 2. OG', status: 'cancelled', attempts: [['cancelled', 0]] },
    { ago: 5 * DAY + 6 * HOUR, rcpt: rc(8), doc: [up.rechnung], subject: 'Rechnung Reparatur', status: 'sent', attempts: [['success', 0]], from: N2 },
    { ago: 8 * DAY + 1 * HOUR, rcpt: rc(6), doc: [up.bestellung], subject: 'Bestellung', status: 'sent', attempts: [['success', 0]] },
    { ago: 12 * DAY + 3 * HOUR, rcpt: rc(1), doc: [up.rechnung], subject: 'Rechnung RE-2026-0815', status: 'sent', attempts: [['success', 0]], from: N2 },
    { ago: 20 * MIN, rcpt: rc(2), doc: [up.angebot], subject: 'Unterlagen Jahresabschluss', status: 'scheduled', attempts: [], schedule: -1 },
  ];
  for (const s of specs) {
    const id = uuid();
    const items: DraftItem[] = [];
    for (const u of s.doc) {
      const upl = state.uploads.get(u)!;
      for (let p = 0; p < upl.source_pages; p++) items.push({ upload_id: u, source_page: p, rotation: '0' });
    }
    const pages = items.length + (s.cover ? 1 : 0);
    const created = T0 - s.ago;
    const inf = info(r, s.rcpt.number, r() > 0.3);
    const attempts = s.attempts.map(([res, off, det], i) => attempt(i + 1, created + 5000 + off, res, pages, inf, det ?? {}));
    let scheduled_at: string | null = null;
    if (s.schedule) {
      const d = new Date(T0 + DAY);
      d.setHours(9, 0, 0, 0);
      scheduled_at = iso(d.getTime());
    }
    const last = attempts[attempts.length - 1];
    const job: Job = {
      id,
      created_at: iso(created),
      updated_at: last?.ended_at ?? iso(created),
      created_by: admin,
      recipient: s.rcpt,
      from_number_id: s.from ?? N1,
      subject: s.subject,
      pages,
      status: s.status,
      scheduled_at,
      next_attempt_at: s.next ? iso(T0 + s.next) : null,
      attempts,
      progress: null,
      pages_sent: s.status === 'sent' ? pages : 0,
      completed_at: s.status === 'sent' || s.status === 'failed' || s.status === 'cancelled' ? (last?.ended_at ?? null) : null,
    };
    state.jobs.push(job);
    state.jobDocs.set(id, { items, options: draftDefaults(), cover: { enabled: !!s.cover, message: 'Anbei die besprochenen Unterlagen.\n\nMit freundlichen Grüßen\nJulia Weber' }, subject: s.subject });
  }
  state.jobs.sort((a, b) => b.created_at.localeCompare(a.created_at));
}

function seedDraft(up: Record<string, string>) {
  const c = state.contacts[2];
  state.drafts.push({
    id: uuid(),
    created_at: ago(26 * HOUR),
    updated_at: ago(25 * HOUR),
    recipients: [{ number: c.fax_numbers[0].number, name: c.name, company: c.company, contact_id: c.id }],
    from_number_id: null,
    subject: 'Unterlagen Jahresabschluss 2025',
    cover: { enabled: true, message: 'Sehr geehrter Herr Becker,\n\nanbei die angeforderten Unterlagen für den Jahresabschluss.\n\nMit freundlichen Grüßen\nJulia Weber' },
    items: [
      { upload_id: up.angebot, source_page: 0, rotation: '0' },
      { upload_id: up.angebot, source_page: 1, rotation: '0' },
    ],
    options: draftDefaults(),
    schedule_at: null,
  });
}

function seedRules() {
  state.rules.push(
    {
      id: uuid(),
      name: 'Archiv auf NAS',
      enabled: true,
      applies_to: 'all',
      number_ids: [],
      only_successful: false,
      action: { type: 'folder', path: '/mnt/faxe', filename_template: '{date:yyyy-MM-dd_HH-mm}_{caller_display}_{pages}p', format: 'pdf', create_subdirs: '{date:yyyy}/{date:MM}' },
      delete_after_forward: false,
      mark_read: false,
    },
    {
      id: uuid(),
      name: 'Buchhaltung per E-Mail',
      enabled: true,
      applies_to: 'numbers',
      number_ids: [N2],
      only_successful: true,
      action: { type: 'email', to: ['buchhaltung@weber-partner.de'], subject_template: 'Fax von {caller_display} ({pages} Seiten)', attach: 'pdf', include_preview: true },
      delete_after_forward: false,
      mark_read: false,
    },
  );
  const acc = state.accounts[0];
  if (acc) acc.numbers[1].forward_rule_ids = [state.rules[1].id];
  // forwarding history on faxes
  for (const f of state.faxes) {
    if (f.status === 'failed') continue;
    f.forwarding.push({ rule_id: state.rules[0].id, rule_name: state.rules[0].name, status: 'ok', message: `/mnt/faxe/${f.received_at.slice(0, 4)}/${f.received_at.slice(5, 7)}/…pdf`, at: iso(Date.parse(f.received_at) + 4000) });
    if (f.number_id === N2) f.forwarding.push({ rule_id: state.rules[1].id, rule_name: state.rules[1].name, status: 'ok', message: 'buchhaltung@weber-partner.de', at: iso(Date.parse(f.received_at) + 6000) });
  }
}

export function journalFromAttempt(job: Job, a: Attempt): JournalEntry {
  const from = findNumber(job.from_number_id);
  const ok = a.result === 'success';
  return {
    id: uuid(),
    at: a.started_at,
    direction: 'out',
    number: job.recipient.number,
    name: job.recipient.name || job.recipient.company || null,
    contact_id: job.recipient.contact_id,
    local_number: from?.number ?? null,
    pages: a.pages_sent,
    duration_secs: a.duration_secs,
    result: ok ? 'ok' : 'failed',
    detail: ok ? null : a.result === 'fax_error' ? (a.detail.fax_error ?? 'fax_error') : (a.result ?? null),
    info: a.info,
    job_id: job.id,
  };
}

export function journalFromFax(f: Fax): JournalEntry {
  const num = allNumbers().find((n) => n.id === f.number_id);
  return {
    id: uuid(),
    at: f.received_at,
    direction: 'in',
    number: f.caller_number,
    name: f.contact?.name ?? f.caller_name,
    contact_id: f.contact?.id ?? null,
    local_number: num?.number ?? f.called_number,
    pages: f.pages,
    duration_secs: f.duration_secs,
    result: f.status === 'ok' ? 'ok' : f.status,
    detail: f.failure?.code ?? null,
    info: f.info,
    fax_id: f.id,
  };
}

function seedJournal() {
  for (const f of state.faxes) state.journal.push(journalFromFax(f));
  for (const j of state.jobs) for (const a of j.attempts) state.journal.push(journalFromAttempt(j, a));
  const local = state.accounts[0]?.numbers[0].number ?? null;
  state.journal.push(
    { id: uuid(), at: ago(1 * DAY + 9 * HOUR), direction: 'in', number: '', name: null, contact_id: null, local_number: local, pages: 0, duration_secs: 0, result: 'rejected', detail: 'anonymous', info: {} },
    { id: uuid(), at: ago(3 * DAY + 2 * HOUR), direction: 'in', number: '0900 1234567', name: null, contact_id: null, local_number: local, pages: 0, duration_secs: 0, result: 'blocked', detail: 'blocked_number', info: {} },
    { id: uuid(), at: ago(10 * DAY + 4 * HOUR), direction: 'in', number: '+49 180 5123456', name: 'FAXWERBUNG', contact_id: null, local_number: local, pages: 0, duration_secs: 0, result: 'blocked', detail: 'blocked_number', info: {} },
  );
  state.journal.sort((a, b) => b.at.localeCompare(a.at));
}

function seedLogs() {
  const r = rng(99);
  const base = T0 - 50 * MIN;
  const lines: [LogLine['level'], string, string][] = [
    ['info', 'mecofax', 'MecoFax 0.1.0 starting (data dir /data)'],
    ['info', 'mecofax::config', 'Loaded config file /etc/mecofax/mecofax.toml'],
    ['debug', 'mecofax::db', 'Opened database /data/mecofax.db (2.4 MB)'],
    ['info', 'mecofax::http', 'Listening on 0.0.0.0:8080'],
    ['info', 'sip::transport', 'SIP UDP transport bound to 0.0.0.0:5060'],
    ['debug', 'sip::register', 'REGISTER sip:fritz.box → 401 Unauthorized (challenge)'],
    ['info', 'sip::register', 'Account "FRITZ!Box" registered (expires 300 s)'],
    ['debug', 'mecofax::scheduler', 'Job queue idle'],
    ['info', 'sip::call', 'Incoming INVITE from sip:03419876520@fritz.box to 0305557789'],
    ['debug', 'sip::sdp', 'Offer: PCMA/8000, PCMU/8000, telephone-event; answering PCMA'],
    ['info', 'engine', 'Call 7c1e answered (answer delay 0 s)'],
    ['debug', 't30', 'TX CSI "+49 30 5557789" DIS (V.17, ECM, MMR, fine)'],
    ['debug', 't30', 'RX TSI "+49 341 987650"'],
    ['debug', 't30', 'RX DCS: V.17 14400, ECM 256, MMR, fine'],
    ['info', 'sip::sdp', 'Re-INVITE to T.38 (UDPTL, redundancy 3) accepted'],
    ['debug', 't30', 'TCF ok → CFR'],
    ['debug', 't30', 'Page 1 received (ECM, 3 frames retransmitted)'],
    ['debug', 't30', 'MPS → MCF'],
    ['debug', 't30', 'Page 2 received'],
    ['debug', 't30', 'EOP → MCF; DCN'],
    ['info', 'mecofax::inbox', 'Fax received from +49 341 987650: 2 pages, 54 s'],
    ['info', 'mecofax::forward', 'Rule "Archiv auf NAS": saved /mnt/faxe/2026/11/…_Thomas_Müller_2p.pdf'],
    ['info', 'mecofax::forward', 'Rule "Buchhaltung per E-Mail": sent to buchhaltung@weber-partner.de'],
    ['debug', 'mecofax::http', 'GET /api/v1/faxes 200 (3 ms)'],
    ['debug', 'mecofax::http', 'GET /api/v1/dashboard 200 (5 ms)'],
    ['info', 'mecofax::jobs', 'Job queued for 0341 98765-29 (1 page)'],
    ['info', 'sip::call', 'INVITE sip:03419876529@fritz.box'],
    ['warn', 'sip::call', 'Call failed: 486 Busy Here'],
    ['info', 'mecofax::jobs', 'Busy – retry in 5 min (attempt 1 of 4)'],
    ['debug', 'sip::register', 'Refreshing registration for "FRITZ!Box"'],
    ['info', 'sip::register', 'Account "FRITZ!Box" registered (expires 300 s)'],
    ['warn', 'mecofax::jobs', 'Job for +49 30 1234513 failed: no_remote_fax (attempt 4 of 4)'],
    ['info', 'mecofax::notify', 'Sent failure notification to kanzlei@weber-partner.de'],
    ['debug', 'rtp', 'RTP port 40012 allocated'],
    ['debug', 'dsp', 'CED 2100 Hz detected after 3.2 s'],
    ['debug', 't30', 'TX DCS: V.29 9600 (fallback after TCF failure at 14400)'],
    ['warn', 't30', 'TCF failed at V.17 14400, falling back'],
    ['info', 'mecofax::jobs', 'Fax sent to +49 40 4433221: 3 pages in 1 min 41 s'],
    ['error', 'smtp', 'Connection to smtp.ionos.de:587 timed out (retrying)'],
    ['info', 'smtp', 'Message delivered to kanzlei@weber-partner.de'],
  ];
  for (let i = 0; i < 64; i++) {
    const l = lines[i % lines.length];
    addLog(l[0], l[1], l[2], base + i * 45_000 + Math.floor(r() * 20_000));
  }
}

export function seed(): void {
  if (!MOCK_SETUP) seedUsers();
  seedLogs();
  if (MOCK_EMPTY) return;
  seedAccounts();
  seedContacts();
  seedFaxes();
  const up = seedUploads();
  seedJobs(up);
  seedDraft(up);
  seedRules();
  seedJournal();
}
