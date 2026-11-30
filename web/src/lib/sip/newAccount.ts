import type { FaxNumber, SipAccount, SipPreset } from '../api/types';

/** A fresh, unsaved SIP account with sensible defaults (optionally from a provider preset). */
export function newAccount(preset?: SipPreset): SipAccount {
  return {
    id: '',
    name: preset && preset.id !== 'generic' ? preset.name.replace(/\s*\(.*\)\s*$/, '') : '',
    enabled: true,
    registrar: preset?.registrar ?? '',
    outbound_proxy: null,
    transport: preset?.transport ?? 'udp',
    username: '',
    auth_username: null,
    password_set: false,
    password: '',
    domain: null,
    register: true,
    register_expires: 300,
    codecs: ['pcma', 'pcmu'],
    t38: preset?.t38 ?? 'accept',
    numbers: [],
    managed: false,
  };
}

/** A fresh number row. */
export function newNumber(isFirstOverall = false): FaxNumber {
  return {
    number: '',
    label: '',
    receive: true,
    send: true,
    default_send: isFirstOverall,
    outgoing_caller_id: null,
    dial_prefix: null,
    station_id: null,
    inbox_label: null,
    forward_rule_ids: [],
  };
}

/** Applies a preset to an existing (possibly edited) account. */
export function applyPreset(acc: SipAccount, preset: SipPreset): void {
  acc.registrar = preset.registrar;
  acc.transport = preset.transport;
  acc.t38 = preset.t38;
  if (!acc.name || acc.name === 'FRITZ!Box' || /^(Telekom|sipgate|easybell)/i.test(acc.name)) {
    acc.name = preset.id === 'generic' ? acc.name : preset.name.replace(/\s*\(.*\)\s*$/, '');
  }
}

/** Guess which preset an account was made from (by registrar). */
export function detectPreset(acc: SipAccount, presets: SipPreset[]): string {
  const p = presets.find((x) => x.id !== 'generic' && x.registrar && x.registrar.toLowerCase() === acc.registrar.toLowerCase());
  if (p) return p.id;
  if (/fritz\.box|192\.168\.178\.1$/i.test(acc.registrar)) return 'fritzbox';
  return acc.registrar ? 'generic' : '';
}
