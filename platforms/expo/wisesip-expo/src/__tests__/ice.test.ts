import { createPhone, type NativeWiseSip, type NativeWiseSipIce, type NativeWiseSipMessaging } from '../phone';
import { type Account, type IceServer, type PhoneEvent, PhoneException } from '../types';

const servers: IceServer[] = [
  { kind: 'stun', host: 'stun.example.org' },
  { kind: 'turnTls', host: '192.0.2.7', port: 443, user: 'anna', password: 'turn-secret' },
];
const plain: Account = { user: '1271', password: 'pw', domain: 'h', port: 5070, transport: 'udp', outboundProxy: null };

/** A fake of the native module (the system boundary): it records the calls, and `ice: false` is a module older than ICE. */
function fakeNative({ ice }: { ice: boolean }) {
  const calls: [string, unknown[]][] = [];
  const listeners = new Map<string, (payload: any) => void>();
  const record = (name: string, result?: unknown) => async (...a: unknown[]) => {
    calls.push([name, a]);
    return result;
  };
  const native = {
    add: record('add', '1271@h'),
    addWithEndToEnd: record('addWithEndToEnd', { phone: '1271@h', newIdentity: false }),
    calls: async () => [nativeCall],
    addListener: (name: string, listener: (payload: any) => void) => {
      listeners.set(name, listener);
      return { remove: () => void listeners.delete(name) };
    },
    ...(ice ? { setIceServers: record('setIceServers') } : {}),
  } as unknown as NativeWiseSip & NativeWiseSipMessaging & Partial<NativeWiseSipIce>;
  return { native, calls, emit: (name: string, payload: unknown) => listeners.get(name)?.(payload) };
}

const nativeCall = {
  id: '1271@h/1', account: '1271@h', direction: 'outgoing', remote: '1272', sipCallId: 's', state: 'active', hasVideo: true,
  isOnHold: false, isRemoteOnHold: false, mode: 'idle',
};

describe('ICE', () => {
  it('gives the account to the native module with its ICE setting and servers as they are', async () => {
    const f = fakeNative({ ice: true });
    const account: Account = { ...plain, ice: 'relayOnly', iceServers: servers };
    await createPhone(f.native).add(account);
    await createPhone(f.native).addWithEndToEnd(account, 'ns');
    expect(f.calls).toEqual([['add', [account]], ['addWithEndToEnd', [account, 'ns']]]);
  });

  it('refuses an account with ICE on a native module that has none, and never adds it without', async () => {
    for (const ice of ['on', 'relayOnly'] as const) {
      const f = fakeNative({ ice: false });
      const phone = createPhone(f.native);
      await expect(phone.add({ ...plain, ice, iceServers: servers })).rejects.toEqual(new PhoneException('unsupported'));
      await expect(phone.addWithEndToEnd({ ...plain, ice }, 'ns')).rejects.toEqual(new PhoneException('unsupported'));
      expect(f.calls).toEqual([]);
    }
  });

  it('adds an account without ICE on a native module that has none', async () => {
    const f = fakeNative({ ice: false });
    const phone = createPhone(f.native);
    expect(await phone.add(plain)).toBe('1271@h');
    expect(await phone.add({ ...plain, ice: 'off', iceServers: servers })).toBe('1271@h');
    expect((await phone.addWithEndToEnd(plain, 'ns')).phone).toBe('1271@h');
    expect(f.calls.map(([name]) => name)).toEqual(['add', 'add', 'addWithEndToEnd']);
  });

  it('replaces the servers of a running phone, also with an empty list', async () => {
    const f = fakeNative({ ice: true });
    const phone = createPhone(f.native);
    await phone.setIceServers('1271@h', servers);
    await phone.setIceServers('1271@h', []);
    expect(f.calls).toEqual([['setIceServers', ['1271@h', servers]], ['setIceServers', ['1271@h', []]]]);
  });

  it('turns a refused list into a PhoneException, and says unsupported for a native module that has no ICE', async () => {
    const f = fakeNative({ ice: true });
    f.native.setIceServers = async () => { throw Object.assign(new Error('x'), { code: 'invalidArgument' }); };
    await expect(createPhone(f.native).setIceServers('1271@h', servers)).rejects.toEqual(new PhoneException('invalidArgument'));
    await expect(createPhone(fakeNative({ ice: false }).native).setIceServers('1271@h', servers)).rejects.toEqual(new PhoneException('unsupported'));
  });

  it('shows the way of the audio and of the video as the native module tells it, in events and in the list of calls', async () => {
    const f = fakeNative({ ice: true });
    const seen: PhoneEvent[] = [];
    const phone = createPhone(f.native);
    phone.subscribe((e) => seen.push(e));
    f.emit('onCallEvent', { type: 'call', account: '1271@h', call: { ...nativeCall, audioPath: 'interrupted', videoPath: 'normal' } });
    f.emit('onCallEvent', { type: 'call', account: '1271@h', call: { ...nativeCall, audioPath: 'normal', videoPath: 'failed' } });
    expect(seen.map((e) => (e.type === 'call' ? [e.call.audioPath, e.call.videoPath] : null))).toEqual([
      ['interrupted', 'normal'], ['normal', 'failed'],
    ]);
    f.native.calls = async () => [{ ...nativeCall, audioPath: 'failed', videoPath: 'interrupted' } as any];
    expect(await phone.calls()).toMatchObject([{ audioPath: 'failed', videoPath: 'interrupted' }]);
  });

  it('shows both ways as normal when the native module tells none', async () => {
    const f = fakeNative({ ice: false });
    expect(await createPhone(f.native).calls()).toMatchObject([{ audioPath: 'normal', videoPath: 'normal' }]);
  });
});
