import { InMemorySecretStore, createSecretStore } from '../secrets';

describe('secrets', () => {
  it('the memory store loads, saves, overwrites and deletes', async () => {
    const s = new InMemorySecretStore();
    expect(await s.load('a')).toBeNull();
    await s.save('pw', 'a');
    await s.save('pw2', 'a');
    expect(await s.load('a')).toBe('pw2');
    await s.delete('a');
    await s.delete('a');
    expect(await s.load('a')).toBeNull();
    expect(s.allSecrets).toEqual({});
  });

  it('on the web the store is the memory one, and the native module is never loaded', () => {
    const loadNative = jest.fn();
    expect(createSecretStore('web', loadNative)).toBeInstanceOf(InMemorySecretStore);
    expect(loadNative).not.toHaveBeenCalled();
  });

  it('on iOS and Android the store is backed by expo-secure-store under the WiseSipDemo service', async () => {
    const items = new Map<string, { v: string; service?: string }>();
    const native = {
      getItemAsync: async (k: string, o?: { keychainService?: string }) => (items.get(k) && items.get(k)!.service === o?.keychainService ? items.get(k)!.v : null),
      setItemAsync: async (k: string, v: string, o?: { keychainService?: string }) => void items.set(k, { v, service: o?.keychainService }),
      deleteItemAsync: async (k: string) => void items.delete(k),
    };
    for (const os of ['ios', 'android']) {
      items.clear();
      const s = createSecretStore(os, () => native);
      await s.save('pw', 'ABC-1@x.y');
      expect(await s.load('ABC-1@x.y')).toBe('pw');
      expect([...items.values()].map((i) => i.service)).toEqual(['WiseSipDemo']);
      expect([...items.keys()].every((k) => /^[A-Za-z0-9._-]+$/.test(k))).toBe(true);
      await s.delete('ABC-1@x.y');
      expect(await s.load('ABC-1@x.y')).toBeNull();
    }
  });
});
