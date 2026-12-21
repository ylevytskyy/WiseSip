import {
  AccountValidationFailure,
  makeProfile,
  profileFromJSON,
  profileToJSON,
  validateDraft,
  type AccountDraft,
  type AccountProfile,
} from './accountProfile';
import { InMemorySecretStore, type SecretStore } from './secrets';

/** AsyncStorage-like key-value storage; Swift's `UserDefaults`. Values are strings: a bool is "true"/"false". */
export interface KeyValueStorage {
  getItem(key: string): Promise<string | null>;
  setItem(key: string, value: string): Promise<void>;
  removeItem(key: string): Promise<void>;
}

/** Memory implementation, for tests and the web without storage. */
export class MemoryStorage implements KeyValueStorage {
  private map = new Map<string, string>();

  async getItem(key: string) {
    return this.map.get(key) ?? null;
  }

  async setItem(key: string, value: string) {
    this.map.set(key, value);
  }

  async removeItem(key: string) {
    this.map.delete(key);
  }

  entries(): [string, string][] {
    return [...this.map.entries()];
  }
}

/** The browser's `localStorage` (or any `Storage`) behind the interface. */
export function webStorage(storage: Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>): KeyValueStorage {
  return {
    getItem: async (k) => storage.getItem(k),
    setItem: async (k, v) => storage.setItem(k, v),
    removeItem: async (k) => storage.removeItem(k),
  };
}

/** Why `AccountStore.save` refused a draft that is valid by itself. */
export class AccountStoreError extends Error {
  /** `duplicateAccount`: another saved profile already has this `user@domain`. */
  constructor(readonly kind: 'duplicateAccount') {
    super(kind);
    this.name = 'AccountStoreError';
  }
}

const Keys = {
  profiles: 'accountProfiles',
  /** Written by versions that had one selected profile; read once by the register-switch migration. */
  legacySelectedID: 'selectedAccountProfileID',
  didMigrateLegacy: 'didMigrateLegacyAccount',
  didMigrateRegisterSwitch: 'didMigrateRegisterSwitch',
  legacyUser: 'user',
  legacyServer: 'server',
  legacyPort: 'port',
  legacyTCP: 'tcp',
};

/**
 * Owns saved `AccountProfile` persistence, the register switches, validation, and secret delegation. Passwords go
 * only to the `SecretStore`, never to the storage. Swift's initialiser is `AccountStore.open` here, since both
 * stores are asynchronous.
 */
export class AccountStore {
  private list: AccountProfile[] = [];
  private listeners = new Set<() => void>();
  /** The tail of the queue every mutation runs through, so a check and its write never interleave with another mutation. */
  private queue: Promise<unknown> = Promise.resolve();

  private constructor(
    /** Null for an ephemeral store: nothing is loaded, migrated, or persisted. */
    private readonly storage: KeyValueStorage | null,
    private readonly secrets: SecretStore,
  ) {}

  static async open(o: { storage: KeyValueStorage | null; secrets: SecretStore }): Promise<AccountStore> {
    const store = new AccountStore(o.storage, o.secrets);
    if (o.storage) {
      await store.loadPersisted();
      await store.migrateLegacyIfNeeded();
      await store.migrateRegisterSwitchIfNeeded();
    }
    return store;
  }

  /** An account store for an ephemeral session: in memory only, no storage and no keychain. */
  static ephemeral(): AccountStore {
    return new AccountStore(null, new InMemorySecretStore());
  }

  get profiles(): readonly AccountProfile[] {
    return this.list;
  }

  /** Calls `listener` after each change; returns the unsubscribe. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  /** Profiles whose register switch is on, in list order. */
  get switchedOn(): AccountProfile[] {
    return this.list.filter((p) => p.register);
  }

  isSwitchedOn(id: string): boolean {
    return this.list.some((p) => p.id === id && p.register);
  }

  /** Runs `work` after every earlier mutation has finished (success or failure); its result or error is its own. */
  private serialised<T>(work: () => Promise<T>): Promise<T> {
    const run = this.queue.then(work, work);
    this.queue = run.catch(() => undefined);
    return run;
  }

  /** Turns a profile's register switch on or off and persists it; an unknown id does nothing. */
  setRegister(on: boolean, id: string): Promise<void> {
    return this.serialised(async () => {
      if (!this.list.some((p) => p.id === id)) return;
      this.list = this.list.map((p) => (p.id === id ? { ...p, register: on } : p));
      await this.persist();
    });
  }

  /**
   * True when an earlier profile has the same `user@domain`: such a profile (stored by an older build) is kept,
   * but cannot be switched on, since its account is already the earlier one's.
   */
  isDuplicateOfEarlier(id: string): boolean {
    const index = this.list.findIndex((p) => p.id === id);
    if (index < 0) return false;
    const profile = this.list[index];
    return this.list.slice(0, index).some((p) => p.user === profile.user && p.domain === profile.domain);
  }

  /**
   * The profiles that register at launch: the ones switched on, else with `autoRegister` the first one, for this
   * launch only (its stored switch does not change).
   */
  profilesToRegisterAtLaunch(autoRegister: boolean): AccountProfile[] {
    const on = this.switchedOn;
    if (on.length > 0 || !autoRegister) return on;
    return this.list.length > 0 ? [this.list[0]] : [];
  }

  save(draft: AccountDraft): Promise<AccountProfile> {
    return this.serialised(() => this.saveNow(draft));
  }

  private async saveNow(draft: AccountDraft): Promise<AccountProfile> {
    const result = validateDraft(draft);
    if (!result.ok) throw new AccountValidationFailure(result.errors);
    const { profile, password } = result;
    const existing = this.list.find((p) => p.id === profile.id);
    const movesOntoAnother = existing ? existing.user !== profile.user || existing.domain !== profile.domain : true;
    if (
      movesOntoAnother &&
      this.list.some((p) => p.id !== profile.id && p.user === profile.user && p.domain === profile.domain)
    ) {
      throw new AccountStoreError('duplicateAccount');
    }
    // An empty password never overwrites a stored secret: the editor saves before its async password load
    // lands, and a failed keychain read must not wipe it.
    if (password !== '') await this.secrets.save(password, profile.id);
    const index = this.list.findIndex((p) => p.id === profile.id);
    this.list = index >= 0 ? this.list.map((p, i) => (i === index ? profile : p)) : [...this.list, profile];
    await this.persist();
    return profile;
  }

  delete(id: string): Promise<void> {
    return this.serialised(async () => {
      if (!this.list.some((p) => p.id === id)) return;
      await this.secrets.delete(id);
      this.list = this.list.filter((p) => p.id !== id);
      await this.persist();
    });
  }

  password(id: string): Promise<string | null> {
    return this.secrets.load(id);
  }

  migrateLegacyIfNeeded(): Promise<void> {
    return this.serialised(() => this.migrateLegacyNow());
  }

  private async migrateLegacyNow(): Promise<void> {
    const storage = this.storage;
    if (!storage) return;
    if ((await storage.getItem(Keys.didMigrateLegacy)) === 'true') return;
    try {
      if (this.list.length > 0) return;
      const rawUser = (await storage.getItem(Keys.legacyUser)) ?? '';
      const user = rawUser.trim();
      const server = ((await storage.getItem(Keys.legacyServer)) ?? '').trim();
      if (user === '' || server === '') return;

      // Swift: an Int in 1...65535, else 5060.
      const rawPort = await storage.getItem(Keys.legacyPort);
      const n = rawPort !== null && /^[+-]?\d+$/.test(rawPort) ? Number(rawPort) : NaN;
      const port = n >= 1 && n <= 65535 ? n : 5060;
      const transport = (await storage.getItem(Keys.legacyTCP)) === 'true' ? 'tcp' : 'udp';

      const profile = makeProfile({ label: '', user, domain: server, port, transport, outboundProxy: null, register: false });

      const attempt = async (account: string) => {
        try {
          return await this.secrets.load(account);
        } catch {
          return null;
        }
      };
      const legacyPassword = (await attempt(rawUser)) ?? (rawUser !== user ? await attempt(user) : null);
      if (legacyPassword !== null) {
        try {
          await this.secrets.save(legacyPassword, profile.id);
        } catch {
          // best effort, as Swift's `try?`
        }
      }

      this.list = [profile];
      await this.persist();
    } finally {
      await storage.setItem(Keys.didMigrateLegacy, 'true');
    }
  }

  /**
   * Before the switch only the selected profile (the stored one, else the first) registered at launch, and only
   * with `autoRegister`: keep exactly that one on, once. The stored selection is dropped after it.
   */
  private migrateRegisterSwitchIfNeeded(): Promise<void> {
    return this.serialised(() => this.migrateRegisterSwitchNow());
  }

  private async migrateRegisterSwitchNow(): Promise<void> {
    const storage = this.storage;
    if (!storage) return;
    if ((await storage.getItem(Keys.didMigrateRegisterSwitch)) === 'true') return;
    const stored = await storage.getItem(Keys.legacySelectedID);
    const selectedID =
      stored !== null && this.list.some((p) => p.id.toUpperCase() === stored.toUpperCase())
        ? this.list.find((p) => p.id.toUpperCase() === stored.toUpperCase())!.id
        : this.list[0]?.id;
    this.list = this.list.map((p) => ({ ...p, register: p.id === selectedID && p.register }));
    await storage.removeItem(Keys.legacySelectedID);
    await storage.setItem(Keys.didMigrateRegisterSwitch, 'true');
    await this.persist();
  }

  private async loadPersisted(): Promise<void> {
    const text = await this.storage?.getItem(Keys.profiles);
    if (text == null) return;
    try {
      const raw: unknown = JSON.parse(text);
      if (Array.isArray(raw)) this.list = raw.map(profileFromJSON);
    } catch {
      // unreadable data: start empty, as Swift's `try?`
    }
  }

  private async persist(): Promise<void> {
    if (this.storage) await this.storage.setItem(Keys.profiles, JSON.stringify(this.list.map(profileToJSON)));
    for (const l of this.listeners) l();
  }
}
