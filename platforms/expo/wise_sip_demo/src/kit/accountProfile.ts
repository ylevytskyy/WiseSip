export type Transport = 'udp' | 'tcp';

/** A saved SIP account configuration in the sample app; its register switch says whether it is registered. */
export interface AccountProfile {
  /** A UUID string, upper case as Swift's `uuidString`; the key of its secret. */
  id: string;
  label: string;
  user: string;
  domain: string;
  port: number;
  transport: Transport;
  outboundProxy: string | null;
  /** The register switch: the account is registered while it is on, and again at launch. */
  register: boolean;
}

/** A version-4 UUID, upper case. */
export function newProfileId(): string {
  const c = (globalThis as { crypto?: { randomUUID?: () => string } }).crypto;
  if (c?.randomUUID) return c.randomUUID().toUpperCase();
  return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'
    .replace(/[xy]/g, (ch) => {
      const r = Math.floor(Math.random() * 16);
      return (ch === 'x' ? r : (r & 3) | 8).toString(16);
    })
    .toUpperCase();
}

export function makeProfile(p: Partial<AccountProfile> & { user: string; domain: string }): AccountProfile {
  return {
    id: newProfileId(),
    label: '',
    port: 5060,
    transport: 'udp',
    outboundProxy: null,
    register: false,
    ...p,
  };
}

/** Writes both register keys: older builds read `autoRegister`. */
export function profileToJSON(p: AccountProfile): Record<string, unknown> {
  const json: Record<string, unknown> = {
    id: p.id,
    label: p.label,
    user: p.user,
    domain: p.domain,
    port: p.port,
    transport: p.transport,
  };
  if (p.outboundProxy !== null) json.outboundProxy = p.outboundProxy;
  json.register = p.register;
  json.autoRegister = p.register;
  return json;
}

/** Reads `register`, else `autoRegister`, else false. Throws when a required field is missing or of a wrong type. */
export function profileFromJSON(json: unknown): AccountProfile {
  const o = json as Record<string, unknown> | null;
  const str = (k: string): string => {
    const v = o?.[k];
    if (typeof v !== 'string') throw new Error(`profile: ${k} is not a string`);
    return v;
  };
  const port = o?.port;
  if (typeof port !== 'number' || !Number.isInteger(port) || port < 0 || port > 65535) throw new Error('profile: bad port');
  const transport = o?.transport;
  if (transport !== 'udp' && transport !== 'tcp') throw new Error('profile: bad transport');
  const proxy = o?.outboundProxy;
  if (proxy !== undefined && proxy !== null && typeof proxy !== 'string') throw new Error('profile: bad outboundProxy');
  const flag = (k: string) => (typeof o?.[k] === 'boolean' ? (o[k] as boolean) : undefined);
  return {
    id: str('id'),
    label: str('label'),
    user: str('user'),
    domain: str('domain'),
    port,
    transport,
    outboundProxy: proxy ?? null,
    register: flag('register') ?? flag('autoRegister') ?? false,
  };
}

export function profileDisplayName(p: AccountProfile): string {
  const trimmed = p.label.trim();
  return trimmed === '' ? `${p.user}@${p.domain}` : trimmed;
}

/** Swift `Phone.Account`. */
export interface PhoneAccount {
  user: string;
  password: string;
  domain: string;
  port: number;
  transport: Transport;
  outboundProxy: string | null;
}

export function makePhoneAccount(p: AccountProfile, password: string): PhoneAccount {
  return { user: p.user, password, domain: p.domain, port: p.port, transport: p.transport, outboundProxy: p.outboundProxy };
}

export type AccountValidationError = 'emptyUser' | 'emptyDomain' | 'invalidPort';

export class AccountValidationFailure extends Error {
  constructor(readonly errors: AccountValidationError[]) {
    super(`invalid account: ${errors.join(', ')}`);
    this.name = 'AccountValidationFailure';
  }
}

/** Editable form state for creating or modifying an `AccountProfile`. */
export interface AccountDraft {
  id: string | null;
  label: string;
  user: string;
  password: string;
  domain: string;
  portText: string;
  transport: Transport;
  outboundProxyText: string;
  register: boolean;
}

export function makeDraft(d: Partial<AccountDraft> = {}): AccountDraft {
  return {
    id: null,
    label: '',
    user: '',
    password: '',
    domain: '',
    portText: '5060',
    transport: 'udp',
    outboundProxyText: '',
    register: false,
    ...d,
  };
}

export function draftFromProfile(p: AccountProfile, password = ''): AccountDraft {
  return {
    id: p.id,
    label: p.label,
    user: p.user,
    password,
    domain: p.domain,
    portText: String(p.port),
    transport: p.transport,
    outboundProxyText: p.outboundProxy ?? '',
    register: p.register,
  };
}

export type ValidationResult =
  | { ok: true; profile: AccountProfile; password: string }
  | { ok: false; errors: AccountValidationError[] };

export function validateDraft(d: AccountDraft): ValidationResult {
  const user = d.user.trim();
  const domain = d.domain.trim();
  const portText = d.portText.trim();
  const label = d.label.trim();
  const proxy = d.outboundProxyText.trim();

  const errors: AccountValidationError[] = [];
  if (user === '') errors.push('emptyUser');
  if (domain === '') errors.push('emptyDomain');
  // Swift UInt16(text), at least 1.
  const port = /^[+]?\d+$/.test(portText) ? Number(portText) : NaN;
  if (!(port >= 1 && port <= 65535)) errors.push('invalidPort');
  if (errors.length > 0) return { ok: false, errors };

  return {
    ok: true,
    profile: {
      id: d.id ?? newProfileId(),
      label,
      user,
      domain,
      port,
      transport: d.transport,
      outboundProxy: proxy === '' ? null : proxy,
      register: d.register,
    },
    password: d.password,
  };
}
