// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/Accounts/AccountForm.swift: the account editor's state,
// the appearance choice and its store. `CAImport` is in ./caImport.
import { t, type L10nKey } from '../l10n/strings';
import type { Appearance } from './launchOptions';
import type { AccountProfile } from './models';

export type { Appearance };

/** The override the view applies; null follows the system. */
export function colorScheme(appearance: Appearance): 'light' | 'dark' | null {
  return appearance === 'system' ? null : appearance;
}

/** What the appearance is kept in: AsyncStorage on a device, localStorage on the web (both fit). */
export interface KeyValueStorage {
  getItem(key: string): Promise<string | null>;
  setItem(key: string, value: string): Promise<void>;
}

/** Swift `AppearanceStore`: the appearance choice, kept so it survives a restart. */
export class AppearanceStore {
  static readonly key = 'appearance';

  constructor(private readonly storage: KeyValueStorage) {}

  /** An unknown stored value reads as `system`. */
  async appearance(): Promise<Appearance> {
    const value = await this.storage.getItem(AppearanceStore.key);
    return value === 'light' || value === 'dark' ? value : 'system';
  }

  async setAppearance(appearance: Appearance): Promise<void> {
    await this.storage.setItem(AppearanceStore.key, appearance);
  }
}

export type FormTransport = 'tls' | 'tcp' | 'udp';

export function defaultPort(transport: FormTransport): number {
  return transport === 'tls' ? 5061 : 5060;
}

export type AccountFormError = 'emptyUser' | 'emptyDomain' | 'emptyPassword' | 'badPort' | 'duplicateUser';

const errorKeys: Record<AccountFormError, L10nKey> = {
  emptyUser: 'editor.error.user',
  emptyDomain: 'editor.error.domain',
  emptyPassword: 'editor.error.password',
  badPort: 'editor.error.port',
  duplicateUser: 'editor.error.duplicate',
};

/** The editor's text for a form error, in the current language. */
export function formErrorText(error: AccountFormError): string {
  return t(errorKeys[error]);
}

const transports: readonly string[] = ['tls', 'tcp', 'udp'];

/** Swift's `.whitespaces` (spaces and tabs, not newlines) around the port. */
const trimSpaces = (text: string): string => text.replace(/^[ \t]+|[ \t]+$/g, '');

/** The account editor's state: defaults, validation and the copy to and from an `AccountProfile`. */
export class AccountForm {
  user: string;
  domain: string;
  password: string;
  portText: string;
  caFileName: string | null = null;
  registers = true;
  profileName = '';
  private currentTransport: FormTransport = 'tls';

  /** A new form: TLS on 5061, registering. */
  constructor(user = '', domain = '', password = '') {
    this.user = user;
    this.domain = domain;
    this.password = password;
    this.portText = String(defaultPort('tls'));
  }

  /** Editing: the form holds the profile's own settings, port included. */
  static fromProfile(profile: AccountProfile, password = ''): AccountForm {
    const form = new AccountForm(profile.user, profile.domain, password);
    form.currentTransport = transports.includes(profile.transportRaw) ? (profile.transportRaw as FormTransport) : 'tls';
    form.portText = String(profile.port);
    form.caFileName = profile.caFileName;
    form.registers = profile.registers;
    form.profileName = profile.profileName;
    return form;
  }

  get transport(): FormTransport {
    return this.currentTransport;
  }

  /** Changes the transport; the port follows when it was still the old transport's default. */
  setTransport(transport: FormTransport): void {
    if (this.portText === String(defaultPort(this.currentTransport))) this.portText = String(defaultPort(transport));
    this.currentTransport = transport;
  }

  /** UDP is not recommended for chat (a large encrypted text can pass what a datagram carries). */
  get showsUDPWarning(): boolean {
    return this.currentTransport === 'udp';
  }

  /** 1–65535, else null. */
  get port(): number | null {
    const text = trimSpaces(this.portText);
    if (!/^\+?\d+$/.test(text)) return null;
    const value = Number(text);
    return value > 0 && value <= 65535 ? value : null;
  }

  /**
   * The first thing wrong with the form, or null. `otherUsers`: the users of the other stored accounts (every domain); a
   * profile and its secrets are keyed by user alone, so the same user twice is refused.
   */
  validate(otherUsers: Iterable<string> = []): AccountFormError | null {
    const user = this.user.trim();
    if (user === '') return 'emptyUser';
    if (this.domain.trim() === '') return 'emptyDomain';
    if (this.port === null) return 'badPort';
    if (this.password === '') return 'emptyPassword';
    if (new Set(otherUsers).has(user)) return 'duplicateUser';
    return null;
  }

  /** Copies the form's fields to `profile` (the form must be valid). */
  apply(profile: AccountProfile): void {
    profile.user = this.user.trim();
    profile.domain = this.domain.trim();
    profile.port = this.port ?? defaultPort(this.currentTransport);
    profile.transportRaw = this.currentTransport;
    profile.caFileName = this.caFileName;
    profile.registers = this.registers;
    profile.profileName = this.profileName;
  }

  makeProfile(): AccountProfile {
    const profile: AccountProfile = {
      user: '', domain: '', port: 0, transportRaw: '', caFileName: null, registers: true, profileName: '',
    };
    this.apply(profile);
    return profile;
  }
}
