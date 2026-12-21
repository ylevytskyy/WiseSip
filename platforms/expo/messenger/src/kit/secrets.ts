// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/Store/Secrets.swift, the password half. The end-to-end
// key of an account is made and kept by wisesip-expo's native store (`addWithEndToEnd`, `forgetEndToEnd`), never in JS.
import * as SecureStore from 'expo-secure-store';

/** Swift `SecretStore` without the key. A password is never logged. */
export interface Secrets {
  /** Null when there is none, or when the store cannot be read. */
  password(user: string): Promise<string | null>;
  setPassword(password: string, user: string): Promise<void>;
  /** Deletes the user's password; nothing stored is not an error. */
  removeAll(user: string): Promise<void>;
}

/** In-memory secrets for tests and the web build. */
export class MemorySecrets implements Secrets {
  private passwords = new Map<string, string>();

  async password(user: string): Promise<string | null> {
    return this.passwords.get(user) ?? null;
  }

  async setPassword(password: string, user: string): Promise<void> {
    this.passwords.set(user, password);
  }

  async removeAll(user: string): Promise<void> {
    this.passwords.delete(user);
  }
}

/** The UTF-8 bytes of `text` in lower-case hex: a secure-store key allows only letters, digits, `.`, `-` and `_`. */
function hex(text: string): string {
  return Array.from(new TextEncoder().encode(text), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/**
 * Passwords in expo-secure-store: the iOS Keychain (readable after the first unlock, on this device only) and
 * Keystore-backed storage on Android. `service`: `secureStoreService(options)`, so automated runs never share a password
 * with the app's own.
 */
export class SecureStoreSecrets implements Secrets {
  constructor(private readonly service: string) {}

  private get options(): SecureStore.SecureStoreOptions {
    return { keychainService: this.service, keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY };
  }

  private key(user: string): string {
    return `password.${hex(user)}`;
  }

  async password(user: string): Promise<string | null> {
    try {
      return await SecureStore.getItemAsync(this.key(user), this.options);
    } catch {
      return null;
    }
  }

  async setPassword(password: string, user: string): Promise<void> {
    await SecureStore.setItemAsync(this.key(user), password, this.options);
  }

  async removeAll(user: string): Promise<void> {
    await SecureStore.deleteItemAsync(this.key(user), this.options);
  }
}
