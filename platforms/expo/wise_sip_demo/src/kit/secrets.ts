import { Platform } from 'react-native';

/** Abstraction over secret storage (the keychain on iOS and Android, memory elsewhere and in tests). */
export interface SecretStore {
  load(account: string): Promise<string | null>;
  save(secret: string, account: string): Promise<void>;
  delete(account: string): Promise<void>;
}

/** Keeps secrets in memory only (ephemeral sessions, the web, tests). */
export class InMemorySecretStore implements SecretStore {
  private storage: Record<string, string>;

  constructor(initial: Record<string, string> = {}) {
    this.storage = { ...initial };
  }

  async load(account: string): Promise<string | null> {
    return Object.prototype.hasOwnProperty.call(this.storage, account) ? this.storage[account] : null;
  }

  async save(secret: string, account: string): Promise<void> {
    this.storage[account] = secret;
  }

  async delete(account: string): Promise<void> {
    delete this.storage[account];
  }

  get allSecrets(): Record<string, string> {
    return { ...this.storage };
  }
}

/** The part of `expo-secure-store` used here. */
export interface NativeSecureStore {
  getItemAsync(key: string, options?: { keychainService?: string }): Promise<string | null>;
  setItemAsync(key: string, value: string, options?: { keychainService?: string }): Promise<void>;
  deleteItemAsync(key: string, options?: { keychainService?: string }): Promise<void>;
}

/** The keychain service of the Swift sample's `Keychain`. */
export const KEYCHAIN_SERVICE = 'WiseSipDemo';

/** expo-secure-store keys allow only letters, digits, ".", "-" and "_". */
const secureKey = (account: string) => account.replace(/[^A-Za-z0-9._-]/g, '_');

export class SecureStoreSecretStore implements SecretStore {
  constructor(private readonly native: NativeSecureStore) {}

  private readonly options = { keychainService: KEYCHAIN_SERVICE };

  load(account: string) {
    return this.native.getItemAsync(secureKey(account), this.options);
  }

  save(secret: string, account: string) {
    return this.native.setItemAsync(secureKey(account), secret, this.options);
  }

  delete(account: string) {
    return this.native.deleteItemAsync(secureKey(account), this.options);
  }
}

// eslint-disable-next-line @typescript-eslint/no-require-imports -- loaded only on a native platform
const loadExpoSecureStore = (): NativeSecureStore => require('expo-secure-store') as NativeSecureStore;

/**
 * The secret store of this platform: `expo-secure-store` on iOS and Android, memory on the web, so that
 * no password ever reaches `localStorage`. `loadNative` is loaded only on a native platform.
 */
export function createSecretStore(
  os: string = Platform.OS,
  loadNative: () => NativeSecureStore = loadExpoSecureStore,
): SecretStore {
  return os === 'ios' || os === 'android' ? new SecureStoreSecretStore(loadNative()) : new InMemorySecretStore();
}
