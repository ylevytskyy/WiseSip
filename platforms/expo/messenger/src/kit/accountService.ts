// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/Accounts/AccountService.swift. The E2E key and state
// file are wisesip-expo's native store (`addWithEndToEnd`, `forgetEndToEnd`): the native side loads the state, drops a
// state its new key cannot open (`newIdentity`), refuses an unreadable one (`stateUnreadable`, the file kept), and on a
// failed save stops the account, deletes the file (or marks it stale) and reports `stateSaveFailed`. This service keeps
// the app's half: profiles, passwords, statuses, notices, and the order of a removal.
import type { Account, Ice, IceServer, KeyExchange, MediaEncryption, Transport } from 'wisesip-expo/src/types';

import { formErrorText } from './accountForm';
import type { AppEvent, RegistrationState } from './appEvent';
import type { AccountProfile, ChatStore } from './models';
import type { Secrets } from './secrets';

/** What the service needs of the SDK's accounts; the live adapter (3.7) is the app's, a fake the tests'. */
export interface AccountsControlling {
  /**
   * `WiseSipMessaging.addWithEndToEnd(account, namespace)`; `newIdentity`: an old state file was dropped (its key was
   * lost). Rejects `PhoneException('stateUnreadable')` for a state file that cannot be read. `stateSaveFailed` is called
   * when the native side reports this account's `stateSaveFailed` message event (it has stopped the account already).
   */
  add(account: Account, namespace: string, stateSaveFailed: () => void): Promise<{ newIdentity: boolean }>;
  /** `WiseSipIce.setIceServers`: replaces the ICE servers of the running account of `user`. */
  setIceServers(user: string, servers: IceServer[]): Promise<void>;
  /** Stops the account of `user` and takes it out; an unknown user does nothing. */
  remove(user: string): Promise<void>;
  /** `WiseSipMessaging.forgetEndToEnd`: deletes the user's key and state. */
  forgetEndToEnd(namespace: string, user: string): Promise<void>;
}

/** Where the profiles' CA files (`caFileName`) are: `CADirectory` in ./caImport. */
export interface CAFiles {
  /** The file-system path of the stored file `name` (what `Account.caFile` carries). */
  path(name: string): string;
  remove(name: string): Promise<void>;
}

export type AccountServiceErrorKind = 'duplicateUser' | 'stateFileLocked' | 'stateFileUnreadable';

/** Swift `AccountServiceError`. `user`: the account it is about. */
export class AccountServiceError extends Error {
  constructor(
    readonly kind: AccountServiceErrorKind,
    readonly user: string,
  ) {
    super(`${kind}: ${user}`);
    this.name = 'AccountServiceError';
  }
}

/** Swift `AccountNotice`: the native store had lost the key, so the account started as a new identity. */
export type AccountNotice = 'newIdentity';

/**
 * Why an account failed, as the app itself knows it (a `RegistrationState` failed reason). The views localise it; the
 * Swift tables have no texts for these yet. Any other reason is the SDK's (a `PhoneErrorCode` or a server's text).
 */
export type AccountFailureReason = 'stateUnreadable' | 'stateSaveFailed' | 'noPassword';

/** The editor's text for an error of `save`: a duplicate user in the current language, else the error's message. */
export function saveErrorText(error: unknown): string {
  if (error instanceof AccountServiceError && error.kind === 'duplicateUser') return formErrorText('duplicateUser');
  return error instanceof Error ? error.message : String(error);
}

export interface AccountServiceOptions {
  /** The native E2E store's namespace: `secureStoreService(launchOptions)`. */
  namespace: string;
  /** Where the profiles' CA files are; absent means no profile has one. */
  caFiles?: CAFiles;
  /** Told the user of each account `remove` deleted, so the chat service drops what it holds in memory for it. */
  accountRemoved?: (user: string) => void;
  /** Called once by `restoreAtLaunch`, before any account starts: `ChatService.failInterruptedSends`. */
  failInterruptedSends?: () => void;
}

const sameServers = (a: readonly IceServer[], b: readonly IceServer[]): boolean =>
  a.length === b.length && a.every((s, i) =>
    s.kind === b[i].kind && s.host === b[i].host && s.port === b[i].port && s.user === b[i].user && s.password === b[i].password);

const sameAccount = (a: Account, b: Account): boolean =>
  a.user === b.user && a.password === b.password && a.domain === b.domain && a.port === b.port &&
  a.transport === b.transport && a.outboundProxy === b.outboundProxy && a.caFile === b.caFile &&
  a.mediaEncryption === b.mediaEncryption && a.keyExchange === b.keyExchange && a.ice === b.ice &&
  a.followsNetworkChanges === b.followsNetworkChanges &&
  sameServers(a.iceServers ?? [], b.iceServers ?? []);

/** The SDK's reason for a refused start: a `PhoneException`'s code, else the error's message. */
function reasonOf(error: unknown): string {
  if (typeof error === 'object' && error !== null && typeof (error as { error?: unknown }).error === 'string')
    return (error as { error: string }).error;
  return error instanceof Error ? error.message : String(error);
}

/** A `PhoneException` with this code (by shape: the module's classes are not needed at runtime here). */
const isRefusal = (error: unknown, code: string): boolean =>
  typeof error === 'object' && error !== null && (error as { error?: unknown }).error === code;

/** The accounts of the app: profiles in the `ChatStore`, passwords in `Secrets`, running accounts in `AccountsControlling`. The one writer of `AccountProfile`. */
export class AccountService {
  static readonly stateUnreadable: AccountFailureReason = 'stateUnreadable';
  static readonly stateSaveFailed: AccountFailureReason = 'stateSaveFailed';
  static readonly noPassword: AccountFailureReason = 'noPassword';

  /** The media encryption and ICE of every account this service starts from now on (absent: the SDK's own, off). Not in the profiles: the app has no screen for them. */
  mediaEncryption?: MediaEncryption;
  keyExchange?: KeyExchange;
  ice?: Ice;
  iceServers?: IceServer[];
  /** Whether those accounts follow network changes (absent: they do not). */
  followsNetworkChanges?: boolean;
  /** What each account's ICE servers are replaced with once it runs (absent: they stay). */
  laterIceServers?: IceServer[];

  /** The account each user was last added with: what a later edit is compared with. */
  private running = new Map<string, Account>();
  private restored = false;
  /** Users whose remove is in flight. */
  private removing = new Set<string>();
  private statuses = new Map<string, RegistrationState>();
  private notices = new Map<string, AccountNotice>();
  private listeners = new Set<() => void>();

  constructor(
    private readonly accounts: AccountsControlling,
    private readonly secrets: Secrets,
    private readonly store: ChatStore,
    private readonly options: AccountServiceOptions,
  ) {}

  /** A profile as the app makes it: TLS on 5061, registering. */
  static newProfile(user: string, domain: string): AccountProfile {
    return { user, domain, port: 5061, transportRaw: 'tls', caFileName: null, registers: true, profileName: '' };
  }

  /** Calls `listener` after every change of a status or notice. Returns the unsubscribe function. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  // Events

  handle(event: AppEvent): void {
    if (event.type !== 'registration') return;
    this.statuses.set(event.user, event.state);
    this.changed();
  }

  status(user: string): RegistrationState {
    return this.statuses.get(user) ?? { kind: 'stopped' };
  }

  notice(user: string): AccountNotice | null {
    return this.notices.get(user) ?? null;
  }

  dismissNotice(user: string): void {
    this.notices.delete(user);
    this.changed();
  }

  // Profiles

  /**
   * Stores the profile and its password; a registering profile is added to the SDK, and removed first when it runs with
   * other settings (a new domain, port, transport, CA or password). `editing`: the profile is the stored one of its user
   * (the editor locks the user); otherwise a stored profile with the same user rejects `duplicateUser`, because
   * profiles, passwords and E2E state are keyed by user alone.
   */
  async save(profile: AccountProfile, password: string, { editing = false }: { editing?: boolean } = {}): Promise<void> {
    if (!editing && this.store.profiles().some((p) => p.user === profile.user))
      throw new AccountServiceError('duplicateUser', profile.user);
    await this.secrets.setPassword(password, profile.user);
    this.store.saveProfile(profile);
    if (!profile.registers) {
      // Registers was switched off in the editor: a running account stops, and a failed one shows Stopped.
      if (this.running.has(profile.user)) await this.stop(profile.user);
      else this.setStatus(profile.user, { kind: 'stopped' });
      return;
    }
    const account = this.makeAccount(profile, password);
    const current = this.running.get(profile.user);
    if (current) {
      if (sameAccount(current, account)) return;
      await this.stop(profile.user);
    }
    await this.start(account);
  }

  async setRegisters(on: boolean, user: string): Promise<void> {
    const profile = this.store.profiles().find((p) => p.user === user);
    if (!profile) return;
    this.store.saveProfile({ ...profile, registers: on });
    if (!on) return this.stop(user);
    if (this.running.has(user)) return;
    const password = await this.secrets.password(user);
    if (password === null) return;
    await this.start(this.makeAccount(profile, password));
  }

  /**
   * The account first, so nothing writes its state any more; then the password, then the key and state file; last the
   * chats, calls, profile and CA file. The profile goes after the secrets on purpose: when deleting them fails, it is
   * still listed in Settings, so the user can retry the removal. A second remove of a user being removed does nothing.
   */
  async remove(user: string): Promise<void> {
    if (this.removing.has(user)) return;
    this.removing.add(user);
    try {
      await this.stop(user);
      await this.secrets.removeAll(user);
      await this.accounts.forgetEndToEnd(this.options.namespace, user);
      const caFileName = this.store.profiles().find((p) => p.user === user)?.caFileName ?? null;
      this.store.deleteChats(user);
      this.store.deleteCalls(user);
      this.store.deleteProfile(user);
      // A CA file another profile still names stays.
      const caFiles = this.options.caFiles;
      if (caFileName !== null && caFiles && !this.store.profiles().some((p) => p.caFileName === caFileName)) {
        await caFiles.remove(caFileName).catch(() => undefined);
      }
      this.statuses.delete(user);
      this.notices.delete(user);
      this.options.accountRemoved?.(user);
      this.changed();
    } finally {
      this.removing.delete(user);
    }
  }

  /**
   * Adds every profile that registers, after failing the messages a quit left `sending`. Runs once: a second run would
   * re-add running accounts and fail texts that are still in flight.
   */
  async restoreAtLaunch(): Promise<void> {
    if (this.restored) return;
    this.restored = true;
    this.options.failInterruptedSends?.();
    for (const profile of this.store.profiles()) {
      if (!profile.registers || this.running.has(profile.user)) continue;
      const password = await this.secrets.password(profile.user);
      if (password === null) {
        this.setStatus(profile.user, { kind: 'failed', reason: AccountService.noPassword });
        continue;
      }
      await this.start(this.makeAccount(profile, password)).catch(() => undefined); // start recorded the status
    }
  }

  // Inside

  private makeAccount(profile: AccountProfile, password: string): Account {
    const transport: Transport = profile.transportRaw === 'tcp' ? 'tcp' : profile.transportRaw === 'udp' ? 'udp' : 'tls';
    const account: Account = {
      user: profile.user,
      password,
      domain: profile.domain,
      port: profile.port,
      transport,
      outboundProxy: null,
    };
    if (this.mediaEncryption !== undefined) account.mediaEncryption = this.mediaEncryption;
    if (this.keyExchange !== undefined) account.keyExchange = this.keyExchange;
    if (this.ice !== undefined) account.ice = this.ice;
    if (this.iceServers !== undefined) account.iceServers = this.iceServers;
    if (this.followsNetworkChanges !== undefined) account.followsNetworkChanges = this.followsNetworkChanges;
    const caFiles = this.options.caFiles;
    if (profile.caFileName !== null && caFiles) account.caFile = caFiles.path(profile.caFileName);
    return account;
  }

  private async start(account: Account): Promise<void> {
    const user = account.user;
    this.setStatus(user, { kind: 'registering' });
    let newIdentity: boolean;
    try {
      ({ newIdentity } = await this.accounts.add(account, this.options.namespace, () => {
        void this.stateSaveFailedFor(account);
      }));
    } catch (error) {
      if (isRefusal(error, 'stateUnreadable')) {
        this.setStatus(user, { kind: 'failed', reason: AccountService.stateUnreadable });
        throw new AccountServiceError('stateFileUnreadable', user);
      }
      // After a failed save whose delete failed too, the native store refuses while the lagging file cannot be deleted.
      if (isRefusal(error, 'stateFileLocked')) {
        this.setStatus(user, { kind: 'failed', reason: AccountService.stateSaveFailed });
        throw new AccountServiceError('stateFileLocked', user);
      }
      this.setStatus(user, { kind: 'failed', reason: reasonOf(error) });
      throw error;
    }
    if (newIdentity) this.notices.set(user, 'newIdentity');
    this.running.set(user, account);
    this.changed();
    if (this.laterIceServers !== undefined) await this.accounts.setIceServers(user, this.laterIceServers);
  }

  /** A state save failed while `account` ran (a later restart of the same user is not touched). */
  private async stateSaveFailedFor(account: Account): Promise<void> {
    const current = this.running.get(account.user);
    if (current !== account) return;
    await this.stop(account.user);
    this.setStatus(account.user, { kind: 'failed', reason: AccountService.stateSaveFailed });
  }

  private async stop(user: string): Promise<void> {
    await this.accounts.remove(user);
    this.running.delete(user);
    this.setStatus(user, { kind: 'stopped' });
  }

  private setStatus(user: string, state: RegistrationState): void {
    this.statuses.set(user, state);
    this.changed();
  }

  private changed(): void {
    for (const listener of [...this.listeners]) listener();
  }
}
