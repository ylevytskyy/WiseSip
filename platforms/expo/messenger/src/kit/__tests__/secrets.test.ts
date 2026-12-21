// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/SecretsTests.swift (case names kept). The app keeps
// only the password: the end-to-end key lives in the native store of wisesip-expo, so the Swift key checks and the four
// Keychain cases are the native store tests (plan 2.2, 2.3). The secure-store cases are new: expo-secure-store is mocked.
import * as SecureStore from 'expo-secure-store';

import { MemorySecrets, SecureStoreSecrets, type Secrets } from '../secrets';

jest.mock('expo-secure-store', () => {
  const items = new Map<string, string>();
  return {
    AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY: 7,
    items,
    getItemAsync: jest.fn(async (key: string, options?: { keychainService?: string }) =>
      items.get(`${options?.keychainService}|${key}`) ?? null),
    setItemAsync: jest.fn(async (key: string, value: string, options?: { keychainService?: string }) => {
      if (!/^[\w.-]+$/.test(key)) throw new Error('Invalid key');
      items.set(`${options?.keychainService}|${key}`, value);
    }),
    deleteItemAsync: jest.fn(async (key: string, options?: { keychainService?: string }) => {
      items.delete(`${options?.keychainService}|${key}`);
    }),
  };
});

const mocked = SecureStore as unknown as {
  items: Map<string, string>;
  getItemAsync: jest.Mock;
  setItemAsync: jest.Mock;
  deleteItemAsync: jest.Mock;
};

beforeEach(() => {
  mocked.items.clear();
  jest.clearAllMocks();
});

async function exercise(secrets: Secrets, user: string): Promise<void> {
  await secrets.setPassword('pw-1', user);
  expect(await secrets.password(user)).toBe('pw-1');
  await secrets.setPassword('pw-2', user);
  expect(await secrets.password(user)).toBe('pw-2');
  await secrets.removeAll(user);
  expect(await secrets.password(user)).toBeNull();
  await secrets.removeAll(user); // nothing left: still fine
}

describe('Secrets', () => {
  it('memorySecretsKeepOneKeyAndForgetOnRemove', async () => {
    await exercise(new MemorySecrets(), '1211');
  });

  it('memorySecretsKeepUsersApart', async () => {
    const secrets = new MemorySecrets();
    await secrets.setPassword('a', '1');
    expect(await secrets.password('2')).toBeNull();
  });

  // new: the secure store
  it('secureStoreSecretsBehaveLikeMemorySecrets', async () => {
    await exercise(new SecureStoreSecrets('org.wisesip.messenger.expo'), '1211');
  });

  it('aPasswordIsStoredUnderTheServiceAfterFirstUnlockOnThisDeviceOnly', async () => {
    await new SecureStoreSecrets('svc').setPassword('pw', '1211');
    expect(mocked.setItemAsync).toHaveBeenCalledTimes(1);
    const [, value, options] = mocked.setItemAsync.mock.calls[0];
    expect(value).toBe('pw');
    expect(options).toEqual({ keychainService: 'svc', keychainAccessible: 7 });
  });

  it('aUserWithCharactersTheSecureStoreRefusesInAKeyStillGetsAPassword', async () => {
    const secrets = new SecureStoreSecrets('svc');
    await secrets.setPassword('pw', 'jan kowalski+1@x');
    expect(await secrets.password('jan kowalski+1@x')).toBe('pw');
    expect(await secrets.password('jan_kowalski_1_x')).toBeNull();
  });

  it('servicesKeepTheirPasswordsApart', async () => {
    await new SecureStoreSecrets('a').setPassword('pw', '1211');
    expect(await new SecureStoreSecrets('b').password('1211')).toBeNull();
  });

  it('aSecureStoreThatCannotBeReadReadsAsNoPassword', async () => {
    mocked.getItemAsync.mockRejectedValueOnce(new Error('User interaction is not allowed'));
    expect(await new SecureStoreSecrets('svc').password('1211')).toBeNull();
  });

  it('aFailedWriteOrDeleteIsThrown', async () => {
    const secrets = new SecureStoreSecrets('svc');
    mocked.setItemAsync.mockRejectedValueOnce(new Error('locked'));
    await expect(secrets.setPassword('pw', '1211')).rejects.toThrow('locked');
    mocked.deleteItemAsync.mockRejectedValueOnce(new Error('locked'));
    await expect(secrets.removeAll('1211')).rejects.toThrow('locked');
  });
});
