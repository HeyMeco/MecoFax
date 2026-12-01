// Types mirroring docs/API.md (v1). Keep in sync with the server contract.

export type Ts = string; // RFC 3339 UTC
export type Lang = 'de' | 'en';

export interface ListResponse<T> {
  items: T[];
  total: number;
}

export interface ApiErrorBody {
  error: { code: string; message: string; details?: { fields?: Record<string, string>; [k: string]: unknown } };
}

// ---------- Auth ----------
export interface User {
  id: string;
  username: string;
  display_name: string | null;
  email: string | null;
  role: 'admin' | 'user';
  language: Lang | null;
  created_at: Ts;
}

export interface AuthState {
  setup_required: boolean;
  require_login: boolean;
  authenticated: boolean;
  user?: User | null;
  version: string;
}

export interface ApiToken {
  id: string;
  name: string;
  prefix: string;
  created_at: Ts;
  last_used_at: Ts | null;
  expires_at: Ts | null;
  token?: string;
}

// ---------- Settings ----------
export type MaxSpeed =
  | 'v34_33600'
  | 'v34_31200'
  | 'v34_28800'
  | 'v34_26400'
  | 'v34_24000'
  | 'v34_21600'
  | 'v34_19200'
  | 'v34_16800'
  | 'v34_14400'
  | 'v17_14400'
  | 'v17_12000'
  | 'v29_9600'
  | 'v29_7200'
  | 'v27ter4800'
  | 'v27ter2400';
export type Resolution = 'standard' | 'fine' | 'super_fine';
export type Dither = 'threshold' | 'floyd_steinberg' | 'ordered';
export type Fit = 'contain' | 'width' | 'actual';
export type RetryOn = 'busy' | 'no_answer' | 'fax_error' | 'network';
export type Theme = 'system' | 'light' | 'dark';

export interface Settings {
  general: {
    language: Lang;
    station_name: string;
    station_id: string;
    company: string;
    email: string;
    date_format: string;
    time_zone: string;
  };
  fax: {
    ecm: boolean;
    max_speed: MaxSpeed;
    allow_2d_compression: boolean;
    default_resolution: Resolution;
    header_enabled: boolean;
    header_template: string;
    cover_page_default: boolean;
    cover_logo: boolean;
    retries: number;
    retry_interval_minutes: number;
    retry_on: RetryOn[];
    ring_timeout_seconds: number;
    max_concurrent_sends: number;
    default_dither: Dither;
    default_threshold: number;
    default_fit: Fit;
    default_auto_rotate: boolean;
  };
  receive: {
    enabled: boolean;
    answer_delay_seconds: number;
    answer_tone: boolean;
    reject_anonymous: boolean;
    blocked_numbers: string[];
    retention_days: number;
    mark_read_on_open: boolean;
  };
  sip: {
    bind: string;
    rtp_port_min: number;
    rtp_port_max: number;
    public_ip: string | null;
    stun_server: string | null;
    use_rport: boolean;
    keepalive_secs: number;
  };
  smtp: {
    host: string;
    port: number;
    security: 'starttls' | 'tls' | 'none';
    username: string;
    password_set: boolean;
    password?: string;
    from: string;
  };
  notifications: {
    email_on_send_failure: string;
    email_on_send_success: string;
    browser_notifications: boolean;
  };
  security: { require_login: boolean; session_days: number };
  storage: { keep_sent_documents_days: number };
  ui: { theme: Theme };
}

export type DeepPartial<T> = { [K in keyof T]?: T[K] extends (infer U)[] ? U[] : T[K] extends object ? DeepPartial<T[K]> : T[K] };

// ---------- SIP ----------
export interface FaxNumber {
  id?: string;
  number: string;
  label: string;
  receive: boolean;
  send: boolean;
  default_send: boolean;
  outgoing_caller_id: string | null;
  dial_prefix: string | null;
  station_id: string | null;
  inbox_label: string | null;
  forward_rule_ids: string[];
}

export interface NumberWithAccount extends FaxNumber {
  id: string;
  account_id: string;
  account_name: string;
  account_enabled?: boolean;
}

export type T38Mode = 'off' | 'accept' | 'initiate';

export interface SipAccount {
  id: string;
  name: string;
  enabled: boolean;
  registrar: string;
  outbound_proxy: string | null;
  transport: 'udp' | 'tcp';
  username: string;
  auth_username: string | null;
  password_set: boolean;
  password?: string;
  domain: string | null;
  register: boolean;
  register_expires: number;
  codecs: ('pcma' | 'pcmu')[];
  t38: T38Mode;
  numbers: FaxNumber[];
  managed: boolean;
}

export type RegState = 'disabled' | 'registering' | 'registered' | 'failed';
export interface AccountStatus {
  account_id: string;
  registration: { state: RegState; expires_in_secs?: number; reason?: string; status_code?: number };
  contact: string | null;
}

export interface SipPreset {
  id: string;
  name: string;
  registrar: string;
  transport: 'udp' | 'tcp';
  t38: T38Mode;
  hint_de?: string;
  hint_en?: string;
}

// ---------- Uploads & drafts ----------
export interface Upload {
  id: string;
  filename: string;
  kind: 'pdf' | 'image' | 'text';
  size: number;
  source_pages: number;
  created_at: Ts;
}

export interface Recipient {
  number: string;
  name: string;
  company: string;
  contact_id: string | null;
}

export type Rotation = '0' | '90' | '180' | '270';
export interface DraftItem {
  upload_id: string;
  source_page: number;
  rotation: Rotation;
}

export interface DraftOptions {
  resolution: Resolution;
  dither: Dither;
  threshold: number;
  brightness: number;
  contrast: number;
  fit: Fit;
  auto_rotate: boolean;
  ecm: boolean | null;
  max_speed: MaxSpeed | null;
  header: boolean | null;
}

export interface Draft {
  id: string;
  created_at: Ts;
  updated_at: Ts;
  recipients: Recipient[];
  from_number_id: string | null;
  subject: string;
  cover: { enabled: boolean; message: string };
  items: DraftItem[];
  options: DraftOptions;
  schedule_at: Ts | null;
}

export interface RenderedPage {
  index: number;
  kind: 'cover' | 'page';
  item_index?: number;
  preview_url: string;
}
export interface DraftRender {
  pages: RenderedPage[];
  page_count: number;
}

// ---------- Jobs ----------
export type JobStatus = 'scheduled' | 'queued' | 'sending' | 'retry_wait' | 'sent' | 'failed' | 'cancelled';
export type AttemptResult =
  | 'success'
  | 'busy'
  | 'no_answer'
  | 'rejected'
  | 'not_registered'
  | 'network'
  | 'fax_error'
  | 'hung_up'
  | 'cancelled';

export interface TransmissionInfo {
  remote_id?: string | null;
  bit_rate?: number | null;
  ecm?: boolean | null;
  compression?: string | null;
  resolution?: string | null;
  transport?: 'g711' | 't38' | null;
  /** Negotiated modulation, e.g. "V.17 14400", "V.34 33600". */
  modulation?: string | null;
  /** G.711 codec: "PCMA" | "PCMU". */
  codec?: string | null;
  t38?: T38Info | null;
  /** Sending: the receiver's capabilities (DIS). */
  remote_caps?: RemoteCaps | null;
  /** Super G3 (V.34): used, or the first reason it was not. */
  v34?: V34Status | null;
  /** Slower modulations used after failed training, in order. */
  fallbacks?: string[];
  /** Receiving: per-page details. Only in `GET /faxes/{id}`. */
  pages?: PageDetail[];
  /** Protocol log. Only in `GET /faxes/{id}`. */
  log?: ProtocolLine[];
}

export interface T38Info {
  version: number;
  max_bit_rate: number;
  rate_management: string;
  error_correction: string;
  remote_initiated: boolean;
}

export interface RemoteCaps {
  modulations: string[];
  v8: boolean;
  ecm: boolean;
  compressions: string[];
  resolutions: string[];
  text: string;
}

export type V34Status =
  | 'used'
  | 'disabled'
  | 'ecm_off'
  | 't38_version'
  | 'answer_tone_off'
  | 'remote_no_v8'
  | 'no_ansam'
  | 'no_cm'
  | 'remote_no_v34'
  | 'v8_failed'
  | 'training_failed';

export interface PageDetail {
  number: number;
  width: number;
  height: number;
  bad_rows: number;
}

export interface ProtocolLine {
  t_ms: number;
  warn?: boolean;
  text: string;
}

export interface Attempt {
  number: number;
  started_at: Ts;
  ended_at: Ts | null;
  result: AttemptResult | null;
  detail: { sip_code?: number; fax_error?: string; message?: string };
  info: TransmissionInfo;
  pages_sent: number;
  duration_secs: number;
}

export type Phase = 'dialing' | 'ringing' | 'connected' | 'negotiating' | 'transferring' | 'finishing';
export interface Progress {
  phase: Phase;
  page?: number;
  total_pages?: number;
  info?: TransmissionInfo;
}

export interface Job {
  id: string;
  created_at: Ts;
  updated_at: Ts;
  created_by: string;
  recipient: Recipient;
  from_number_id: string | null;
  subject: string;
  pages: number;
  status: JobStatus;
  scheduled_at: Ts | null;
  next_attempt_at: Ts | null;
  attempts: Attempt[];
  progress: Progress | null;
  pages_sent: number;
  completed_at: Ts | null;
}

// ---------- Inbox ----------
export interface ForwardingStatus {
  rule_id: string;
  rule_name: string;
  status: 'ok' | 'failed' | 'pending';
  message?: string;
  at: Ts;
}

export interface Fax {
  id: string;
  received_at: Ts;
  account_id: string;
  number_id: string | null;
  called_number: string;
  caller_number: string;
  caller_name: string | null;
  contact: { id: string; name: string; company: string } | null;
  remote_id: string | null;
  pages: number;
  status: 'ok' | 'partial' | 'failed';
  failure: { code: string; message: string } | null;
  info: TransmissionInfo;
  duration_secs: number;
  read: boolean;
  archived: boolean;
  starred: boolean;
  label: string | null;
  note: string;
  forwarding: ForwardingStatus[];
}

export interface FaxList extends ListResponse<Fax> {
  unread_count: number;
}

// ---------- Phonebook ----------
export interface ContactNumber {
  label: string;
  number: string;
}
export interface Contact {
  id: string;
  name: string;
  company: string;
  fax_numbers: ContactNumber[];
  phone: string;
  email: string;
  notes: string;
  favorite: boolean;
  created_at: Ts;
  updated_at: Ts;
  last_used_at: Ts | null;
}
export interface ContactSuggestion {
  contact_id: string;
  name: string;
  company: string;
  label: string;
  number: string;
}

// ---------- Forwarding ----------
export type ForwardAction =
  | {
      type: 'folder';
      path: string;
      filename_template: string;
      format: 'pdf' | 'tiff' | 'both';
      create_subdirs: string;
    }
  | {
      type: 'email';
      to: string[];
      subject_template: string;
      attach: 'pdf' | 'tiff' | 'none';
      include_preview: boolean;
    }
  | {
      type: 'webhook';
      url: string;
      method: string;
      include_document: 'none' | 'base64' | 'multipart';
      headers: Record<string, string>;
    };

export interface ForwardRule {
  id: string;
  name: string;
  enabled: boolean;
  applies_to: 'all' | 'numbers';
  number_ids: string[];
  only_successful: boolean;
  action: ForwardAction;
  delete_after_forward: boolean;
  mark_read: boolean;
}

export interface ForwardFolder {
  path: string;
  writable: boolean;
  free_bytes: number;
}

// ---------- Journal ----------
export interface JournalEntry {
  id: string;
  at: Ts;
  direction: 'in' | 'out';
  number: string;
  name: string | null;
  contact_id: string | null;
  local_number: string | null;
  pages: number;
  duration_secs: number;
  result: 'ok' | 'failed' | 'rejected' | 'blocked' | 'partial';
  detail: string | null;
  info: TransmissionInfo;
  job_id?: string;
  fax_id?: string;
}

// ---------- Dashboard & system ----------
export interface DayStat {
  date: string;
  received: number;
  sent: number;
  failed: number;
}
export interface Dashboard {
  unread: number;
  inbox_today: number;
  sent_today: number;
  failed_today: number;
  active: Job[];
  queued: number;
  registrations: AccountStatus[];
  recent_faxes: Fax[];
  recent_jobs: Job[];
  stats_30d: DayStat[];
}

export interface SystemInfo {
  version: string;
  uptime_secs: number;
  data_dir: string;
  disk_free_bytes: number;
  db_size_bytes: number;
  active_calls: number;
  config_file: string | null;
  simulated?: boolean;
  forward_roots?: string[];
}

export interface LogLine {
  at: Ts;
  level: 'trace' | 'debug' | 'info' | 'warn' | 'error';
  target: string;
  message: string;
}

export interface OkMessage {
  ok: boolean;
  message: string;
  info?: Record<string, unknown>;
}

// ---------- Events ----------
export interface FaxReceiving {
  call_id: string;
  caller_number: string;
  caller_name: string | null;
  called_number: string;
  progress: Progress;
}
export interface Counts {
  unread: number;
  queued: number;
  active: number;
}
