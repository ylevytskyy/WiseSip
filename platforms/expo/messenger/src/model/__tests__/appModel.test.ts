// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/AppModelTests.swift (case names kept), plus
// ContactNameTests `theSeededContactsHaveTheirNames` (DemoSeed through the model's store) and the model's loop over the
// simulated phone.
import type { AppEvent } from '../../kit/appEvent';
import { AccountService } from '../../kit/accountService';
import { AppearanceStore, type KeyValueStorage } from '../../kit/accountForm';
import { CallCenterError } from '../../kit/callCenter';
import { DemoSeed } from '../../kit/demoSeed';
import { MemoryChatStore } from '../../kit/memoryStore';
import { MemorySecrets } from '../../kit/secrets';
import { ManualTime, SimulatedPhone } from '../../phone/simulated';
import { AppModel } from '../appModel';

interface Rig {
  time: ManualTime;
  phone: SimulatedPhone;
  store: MemoryChatStore;
  model: AppModel;
}

async function rig(): Promise<Rig> {
  const time = new ManualTime(1_800_000_000_000);
  const phone = new SimulatedPhone({ now: time.now, schedule: time.schedule });
  const store = new MemoryChatStore();
  const model = await AppModel.create({
    dataDirectory: '/data/messenger', phone, media: 'synthetic', store, secrets: new MemorySecrets(), namespace: 'ns',
    now: time.now, after: (seconds, action) => void time.schedule(seconds * 1000, action),
  });
  return { time, phone, store, model };
}

/** Lets the promises and the scheduled events run, `ms` of simulated time and then until nothing is left. */
async function pass(time: ManualTime, ms = 0): Promise<void> {
  time.advance(ms);
  for (let i = 0; i < 50; i += 1) {
    await Promise.resolve();
    time.advance(0);
  }
}

async function withAccounts(r: Rig, ...users: string[]): Promise<void> {
  for (const user of users) await r.model.accounts.save({ ...AccountService.newProfile(user, 'sim.test') }, `test${user}`);
  await pass(r.time, 1_000);
}

describe('AppModel', () => {
  it('theModelNamesTheDataDirectoryItWasGiven', async () => {
    const { model } = await rig();
    expect(model.dataDirectory).toBe('/data/messenger');
    expect(model.callCenter.ringing).toBeNull();
    expect(model.callCenter.active).toBeNull();
    await model.stop();
  });

  // Swift: the services write through the container's main context, which the views read. Here: the one store.
  it('theServicesWriteThroughTheStoreTheViewsRead', async () => {
    const r = await rig();
    await withAccounts(r, '1221');
    r.phone.receiveText('1212', '1221', 'hello');
    await pass(r.time, 1_000);
    expect(r.model.store).toBe(r.store);
    const chat = r.store.chat('1221', '1212');
    expect(chat).not.toBeNull();
    expect(r.store.messages(chat!.id).map((m) => m.text)).toEqual(['hello']);
    await r.model.stop();
  });

  // ContactNameTests.theSeededContactsHaveTheirNames
  it('theSeededContactsHaveTheirNames', async () => {
    const { model, time } = await rig();
    DemoSeed.apply(model.store, '1211', time.now());
    expect(['1212', '1213', '1214'].map((peer) => model.store.name('1211', peer))).toEqual(['Alex', 'Sam', 'Robin']);
    await model.stop();
  });

  it('hands each event to the chat, the accounts, the calls and then the observer', async () => {
    const r = await rig();
    const order: string[] = [];
    r.model.chat.subscribe(() => order.push('chat'));
    r.model.accounts.subscribe(() => order.push('accounts'));
    r.model.callCenter.subscribe(() => order.push('calls'));
    r.model.eventObserver = (event: AppEvent) => order.push(`observer ${event.type}`);
    await r.model.accounts.save(AccountService.newProfile('1221', 'sim.test'), 'test1221');
    order.length = 0;
    await pass(r.time, 1_000);
    expect(order).toEqual(['chat', 'accounts', 'calls', 'observer registration']);
    expect(r.model.accounts.status('1221')).toEqual({ kind: 'registered' });
    await r.model.stop();
  });

  it('carries a text between two accounts: sent, delivered, received, both sides trusted', async () => {
    const r = await rig();
    await withAccounts(r, '1221', '1222');
    await r.model.chat.send('привіт', '1222', '1221');
    await pass(r.time, 1_000);
    const sent = r.store.messages(r.store.chat('1221', '1222')!.id);
    const received = r.store.messages(r.store.chat('1222', '1221')!.id);
    expect(sent.map((m) => [m.text, m.stateRaw])).toEqual([['привіт', 'delivered']]);
    expect(received.map((m) => [m.text, m.encrypted])).toEqual([['привіт', true]]);
    expect(r.model.chat.trust('1221', '1222').kind).toBe('trusted');
    expect(r.model.chat.trust('1222', '1221').kind).toBe('trusted');
    await r.model.stop();
  });

  it('rings an incoming call, answers it and records it when it ends', async () => {
    const r = await rig();
    await withAccounts(r, '1221');
    r.phone.ring('1212', '1221', false);
    await pass(r.time);
    const ringing = r.model.callCenter.ringing;
    expect(ringing).not.toBeNull();
    expect(r.model.calls.details(ringing!)).toEqual({ peer: '1212', video: false });
    await r.model.callCenter.answer(ringing!, false);
    await pass(r.time, 65_000);
    expect(r.model.callCenter.active).toBe(ringing);
    r.phone.farEndHangUp();
    await pass(r.time);
    expect(r.model.callCenter.ended).toBe(ringing);
    expect(r.store.calls().map((c) => [c.peer, c.directionRaw, c.duration])).toEqual([['1212', 'incoming', 65]]);
    await pass(r.time, 3_000);
    expect(r.model.callCenter.ended).toBeNull();
    expect(r.model.calls.call(ringing!)).toBeNull();
    await r.model.stop();
  });

  it('tells a subscriber of every change of its services until it unsubscribes', async () => {
    const r = await rig();
    let changes = 0;
    const unsubscribe = r.model.subscribe(() => (changes += 1));
    await withAccounts(r, '1221');
    expect(changes).toBeGreaterThan(0);
    unsubscribe();
    const seen = changes;
    r.phone.receiveText('1212', '1221', 'hello');
    await pass(r.time, 1_000);
    expect(changes).toBe(seen);
    await r.model.stop();
  });

  it('stops the phone and hears nothing after', async () => {
    const r = await rig();
    await withAccounts(r, '1221');
    const seen: AppEvent[] = [];
    r.model.eventObserver = (event) => seen.push(event);
    await r.model.stop();
    await pass(r.time, 1_000);
    await expect(r.phone.list()).rejects.toThrow('stopped');
    expect(seen).toEqual([]);
  });
});

describe('AppModel dialling', () => {
  it('a second dial while the first is pending places no second call', async () => {
    const r = await rig();
    await withAccounts(r, '1221');
    const started = jest.spyOn(r.phone, 'startCall');
    const first = r.model.dial('1212', '1221', false);
    const second = r.model.dial('1212', '1221', true);
    await Promise.all([first, second]);
    expect(started).toHaveBeenCalledTimes(1);
    expect(r.model.callCenter.active).not.toBeNull();
    await r.model.stop();
  });

  it('says a dial is pending until it returns, and tells the subscribers both times', async () => {
    const r = await rig();
    await withAccounts(r, '1221');
    const seen: boolean[] = [];
    r.model.subscribe(() => seen.push(r.model.dialing));
    const dial = r.model.dial('1212', '1221', false);
    expect(r.model.dialing).toBe(true);
    await dial;
    expect(r.model.dialing).toBe(false);
    expect(seen).toContain(true);
    expect(seen[seen.length - 1]).toBe(false);
    await r.model.stop();
  });

  it('a refused dial rejects and leaves no dial pending', async () => {
    const r = await rig();
    await withAccounts(r, '1221');
    await r.model.dial('1212', '1221', false);
    await expect(r.model.dial('1213', '1221', false)).rejects.toBeInstanceOf(CallCenterError);
    expect(r.model.dialing).toBe(false);
    await r.model.stop();
  });

  it('call back dials the peer of a record from its account with its kind', async () => {
    const r = await rig();
    await withAccounts(r, '1221');
    const started = jest.spyOn(r.phone, 'startCall');
    await r.model.callBack({ accountUser: '1221', peer: '1214', video: true });
    expect(started).toHaveBeenCalledWith(expect.stringContaining('1221'), '1214', true);
    await r.model.stop();
  });
});

class MemoryStorage implements KeyValueStorage {
  values = new Map<string, string>();
  async getItem(key: string): Promise<string | null> {
    return this.values.get(key) ?? null;
  }
  async setItem(key: string, value: string): Promise<void> {
    this.values.set(key, value);
  }
}

async function modelWith(storage: MemoryStorage, appearance?: 'system' | 'light' | 'dark'): Promise<AppModel> {
  return AppModel.create({
    dataDirectory: '/d', phone: new SimulatedPhone(), media: 'synthetic', store: new MemoryChatStore(),
    secrets: new MemorySecrets(), namespace: 'ns', appearanceStore: new AppearanceStore(storage), appearance,
  });
}

describe('AppModel appearance', () => {
  it('starts with the stored appearance', async () => {
    const storage = new MemoryStorage();
    storage.values.set('appearance', 'dark');
    const model = await modelWith(storage);
    expect(model.appearance).toBe('dark');
    await model.stop();
  });

  it('follows the system when nothing is stored', async () => {
    const model = await modelWith(new MemoryStorage());
    expect(model.appearance).toBe('system');
    await model.stop();
  });

  it('a launch appearance wins for this run and is not stored', async () => {
    const storage = new MemoryStorage();
    storage.values.set('appearance', 'dark');
    const model = await modelWith(storage, 'light');
    expect(model.appearance).toBe('light');
    expect(storage.values.get('appearance')).toBe('dark');
    await model.stop();
  });

  it('a chosen appearance is stored and told to the subscribers', async () => {
    const storage = new MemoryStorage();
    const model = await modelWith(storage);
    let told = 0;
    model.subscribe(() => (told += 1));
    await model.setAppearance('dark');
    expect(model.appearance).toBe('dark');
    expect(storage.values.get('appearance')).toBe('dark');
    expect(told).toBeGreaterThan(0);
    await model.stop();
  });
});

describe('AppModel CA import', () => {
  const base = { dataDirectory: '/d', media: 'synthetic' as const, store: new MemoryChatStore(), secrets: new MemorySecrets(), namespace: 'ns' };

  it('imports a picked CA file into the CA files it was given', async () => {
    const picked: unknown[] = [];
    const caFiles = {
      path: (name: string) => `/d/ca/${name}`,
      remove: async () => undefined,
      import: async (source: { uri: string; name?: string | null }) => {
        picked.push(source);
        return 'ca 2.pem';
      },
    };
    const model = await AppModel.create({ ...base, phone: new SimulatedPhone(), caFiles });
    expect(model.importCA).not.toBeNull();
    await expect(model.importCA!({ uri: 'file:///tmp/ca.pem', name: 'ca.pem' })).resolves.toBe('ca 2.pem');
    expect(picked).toEqual([{ uri: 'file:///tmp/ca.pem', name: 'ca.pem' }]);
    await model.stop();
  });

  it('cannot import without CA files (the web build)', async () => {
    const model = await AppModel.create({ ...base, phone: new SimulatedPhone() });
    expect(model.importCA).toBeNull();
    await model.stop();
  });
});
