import { createPhone, type NativeWiseSip } from '../phone';
import type { PhoneEvent } from '../types';
import { PhoneException } from '../types';

type Listener = (payload: any) => void;

/** A fake of the native module (the system boundary): records calls and lets a test emit native events. */
function fakeNative() {
  const listeners = new Map<string, Set<Listener>>();
  const calls: Array<[string, unknown[]]> = [];
  const native: NativeWiseSip = {
    createAccounts: async (...a) => void calls.push(['createAccounts', a]),
    stop: async () => null,
    list: async () => [],
    add: async (account) => { calls.push(['add', [account]]); return `${account.user}@${account.domain}`; },
    remove: async (...a) => void calls.push(['remove', a]),
    calls: async () => [],
    startCall: async (...a) => { calls.push(['startCall', a]); return '1001@127.0.0.1/1'; },
    answer: async (...a) => void calls.push(['answer', a]),
    decline: async (...a) => void calls.push(['decline', a]),
    hangUp: async (...a) => void calls.push(['hangUp', a]),
    hold: async (...a) => void calls.push(['hold', a]),
    resume: async (...a) => void calls.push(['resume', a]),
    sendDtmf: async (...a) => void calls.push(['sendDtmf', a]),
    merge: async (...a) => void calls.push(['merge', a]),
    split: async (...a) => void calls.push(['split', a]),
    focus: async (...a) => void calls.push(['focus', a]),
    setMuted: async (...a) => void calls.push(['setMuted', a]),
    setCameraEnabled: async (...a) => void calls.push(['setCameraEnabled', a]),
    stats: async () => null,
    addListener: (name, listener) => {
      if (!listeners.has(name)) listeners.set(name, new Set());
      listeners.get(name)!.add(listener);
      return { remove: () => void listeners.get(name)!.delete(listener) };
    },
  };
  return { native, calls, emit: (name: string, payload: unknown) => listeners.get(name)?.forEach((l) => l(payload)), listenerCount: (name: string) => listeners.get(name)?.size ?? 0 };
}

describe('registration events', () => {
  it('turns a native registered change into a registration PhoneEvent', () => {
    const f = fakeNative();
    const seen: PhoneEvent[] = [];
    createPhone(f.native).subscribe((e) => seen.push(e));
    f.emit('onRegistrationChanged', { phone: '1001@127.0.0.1', kind: 'registered', expires: 60 });
    expect(seen).toEqual([{ type: 'registration', account: '1001@127.0.0.1', registration: { kind: 'registered', expires: 60 } }]);
  });

  it('turns a native failed change without a status into status null and keeps the reason', () => {
    const f = fakeNative();
    const seen: PhoneEvent[] = [];
    createPhone(f.native).subscribe((e) => seen.push(e));
    f.emit('onRegistrationChanged', { phone: '1001@127.0.0.1', kind: 'failed', reason: 'timeout' });
    f.emit('onRegistrationChanged', { phone: '1001@127.0.0.1', kind: 'failed', status: 403, reason: 'Forbidden' });
    expect(seen.map((e) => (e as Extract<PhoneEvent, { type: 'registration' }>).registration)).toEqual([
      { kind: 'failed', status: null, reason: 'timeout' },
      { kind: 'failed', status: 403, reason: 'Forbidden' },
    ]);
  });

  it('turns lost, registering and stopped changes into their registrations', () => {
    const f = fakeNative();
    const seen: PhoneEvent[] = [];
    createPhone(f.native).subscribe((e) => seen.push(e));
    f.emit('onRegistrationChanged', { phone: 'a@h', kind: 'lost', reason: 'network' });
    f.emit('onRegistrationChanged', { phone: 'a@h', kind: 'registering' });
    f.emit('onRegistrationChanged', { phone: 'a@h', kind: 'stopped' });
    expect(seen.map((e) => (e as Extract<PhoneEvent, { type: 'registration' }>).registration)).toEqual([
      { kind: 'lost', reason: 'network' }, { kind: 'registering' }, { kind: 'stopped' },
    ]);
  });
});

describe('commands', () => {
  it('passes the media mode to the native createAccounts and the account to add, and returns the phone id', async () => {
    const f = fakeNative();
    const phone = createPhone(f.native);
    await phone.createAccounts({ media: 'synthetic' });
    const account = { user: '1001', password: 'test1001', domain: '127.0.0.1', port: 5070, transport: 'udp' as const, outboundProxy: null };
    expect(await phone.add(account)).toBe('1001@127.0.0.1');
    await phone.remove('1001@127.0.0.1');
    expect(f.calls).toEqual([['createAccounts', ['synthetic', 0]], ['add', [account]], ['remove', ['1001@127.0.0.1']]]);
  });

  it('passes the microphone tone to the native createAccounts as the second argument, 0 when there is none', async () => {
    const f = fakeNative();
    const phone = createPhone(f.native);
    await phone.createAccounts({ media: 'automatic', microphoneToneHz: 1000 });
    await phone.createAccounts({ media: 'synthetic' });
    expect(f.calls).toEqual([['createAccounts', ['automatic', 1000]], ['createAccounts', ['synthetic', 0]]]);
  });

  it('rejects with a PhoneException named after the native error code', async () => {
    const f = fakeNative();
    f.native.add = async () => { throw Object.assign(new Error('x'), { code: 'invalidArgument' }); };
    const phone = createPhone(f.native);
    const failure = await phone.add({ user: 'a', password: '', domain: 'h', port: 5060, transport: 'udp', outboundProxy: null }).catch((e) => e);
    expect(failure).toBeInstanceOf(PhoneException);
    expect(failure.error).toBe('invalidArgument');
  });

  it('leaves an error that is not a PhoneError code as it is', async () => {
    const f = fakeNative();
    const boom = Object.assign(new Error('boom'), { code: 'ERR_SOMETHING' });
    f.native.remove = async () => { throw boom; };
    await expect(createPhone(f.native).remove('a@h')).rejects.toBe(boom);
  });

  it('stops listening to the native event when the subscription is cancelled', () => {
    const f = fakeNative();
    const seen: PhoneEvent[] = [];
    const cancel = createPhone(f.native).subscribe((e) => seen.push(e));
    expect(f.listenerCount('onRegistrationChanged')).toBe(1);
    cancel();
    f.emit('onRegistrationChanged', { phone: 'a@h', kind: 'stopped' });
    expect(f.listenerCount('onRegistrationChanged')).toBe(0);
    expect(seen).toEqual([]);
  });
});

describe('call commands', () => {
  it('starts a call from a phone to a target and returns the call id the native module minted', async () => {
    const f = fakeNative();
    expect(await createPhone(f.native).startCall('1001@127.0.0.1', '1003', true)).toBe('1001@127.0.0.1/1');
    expect(f.calls).toEqual([['startCall', ['1001@127.0.0.1', '1003', true]]]);
  });

  it('forwards every call command with its arguments, in the order given', async () => {
    const f = fakeNative();
    const phone = createPhone(f.native);
    const id = '1001@127.0.0.1/1';
    await phone.answer(id, false);
    await phone.decline(id);
    await phone.hangUp(id);
    await phone.hold(id);
    await phone.resume(id);
    await phone.sendDtmf(id, '123#');
    await phone.merge([id, '1002@127.0.0.1/1']);
    await phone.split(id);
    await phone.focus(id);
    await phone.setMuted('1001@127.0.0.1', true);
    await phone.setCameraEnabled('1001@127.0.0.1', false);
    expect(f.calls).toEqual([
      ['answer', [id, false]], ['decline', [id]], ['hangUp', [id]], ['hold', [id]], ['resume', [id]],
      ['sendDtmf', [id, '123#']], ['merge', [[id, '1002@127.0.0.1/1']]], ['split', [id]], ['focus', [id]],
      ['setMuted', ['1001@127.0.0.1', true]], ['setCameraEnabled', ['1001@127.0.0.1', false]],
    ]);
  });

  it.each(['startCall', 'answer', 'hold', 'sendDtmf', 'merge', 'setMuted', 'stats'] as const)(
    'rejects %s with a PhoneException named after the native error code', async (name) => {
      const f = fakeNative();
      (f.native as any)[name] = async () => { throw Object.assign(new Error('x'), { code: 'noSuchCall' }); };
      const phone = createPhone(f.native) as any;
      const failure = await phone[name]('1001@127.0.0.1/9', 'x', true).catch((e: unknown) => e);
      expect(failure).toBeInstanceOf(PhoneException);
      expect(failure.error).toBe('noSuchCall');
    });
});

describe('call events', () => {
  const nativeCall = {
    id: '1001@127.0.0.1/3', account: '1001@127.0.0.1', direction: 'incoming', remote: '1003', sipCallId: 'abc@host',
    state: 'incoming', hasVideo: true, isOnHold: false, isRemoteOnHold: false, mode: 'idle',
  };

  it('turns a native incoming event into an incoming PhoneEvent whose call has end null', () => {
    const f = fakeNative();
    const seen: PhoneEvent[] = [];
    createPhone(f.native).subscribe((e) => seen.push(e));
    f.emit('onCallEvent', { type: 'incoming', account: '1001@127.0.0.1', call: nativeCall });
    expect(seen).toEqual([{
      type: 'incoming', account: '1001@127.0.0.1', call: { ...nativeCall, audioPath: 'normal', videoPath: 'normal', end: null },
    }]);
  });

  it('turns an ended call event into a CallEnd with sipStatus null when the native side sent none', () => {
    const f = fakeNative();
    const seen: PhoneEvent[] = [];
    createPhone(f.native).subscribe((e) => seen.push(e));
    f.emit('onCallEvent', {
      type: 'call', account: '1001@127.0.0.1',
      call: { ...nativeCall, state: 'ended', end: { kind: 'remoteHangup', reason: 'BYE', report: '' } },
    });
    f.emit('onCallEvent', {
      type: 'call', account: '1001@127.0.0.1',
      call: { ...nativeCall, state: 'ended', end: { kind: 'busy', sipStatus: 486, reason: 'Busy Here', report: 'r' } },
    });
    expect(seen.map((e) => (e as any).call.end)).toEqual([
      { kind: 'remoteHangup', sipStatus: null, reason: 'BYE', report: '' },
      { kind: 'busy', sipStatus: 486, reason: 'Busy Here', report: 'r' },
    ]);
  });

  it('turns a native mode event into a mode PhoneEvent naming the call id', () => {
    const f = fakeNative();
    const seen: PhoneEvent[] = [];
    createPhone(f.native).subscribe((e) => seen.push(e));
    f.emit('onCallEvent', { type: 'mode', account: '1001@127.0.0.1', callId: '1001@127.0.0.1/3', mode: 'held' });
    expect(seen).toEqual([{ type: 'mode', account: '1001@127.0.0.1', call: '1001@127.0.0.1/3', mode: 'held' }]);
  });

  it('delivers registration and call events to one listener in the order they came, and stops both when cancelled', () => {
    const f = fakeNative();
    const seen: string[] = [];
    const cancel = createPhone(f.native).subscribe((e) => seen.push(e.type));
    f.emit('onRegistrationChanged', { phone: 'a@h', kind: 'registered', expires: 60 });
    f.emit('onCallEvent', { type: 'call', account: 'a@h', call: nativeCall });
    expect(seen).toEqual(['registration', 'call']);
    expect(f.listenerCount('onCallEvent')).toBe(1);
    cancel();
    expect(f.listenerCount('onCallEvent')).toBe(0);
    expect(f.listenerCount('onRegistrationChanged')).toBe(0);
  });
});

describe('queries', () => {
  it('lists the calls that are not over with end null for each', async () => {
    const f = fakeNative();
    f.native.calls = async () => [{
      id: 'a@h/1', account: 'a@h', direction: 'outgoing', remote: '1003', sipCallId: 's', state: 'active', hasVideo: false,
      isOnHold: true, isRemoteOnHold: false, mode: 'held',
    } as any];
    const [call] = await createPhone(f.native).calls();
    expect(call).toMatchObject({ id: 'a@h/1', state: 'active', isOnHold: true, mode: 'held', end: null });
  });

  it('returns stats as the native module gave them, and null when there are none', async () => {
    const f = fakeNative();
    const counters = {
      hasVideo: true, durationMs: 2000, audioRtpSent: 100, audioRtpReceived: 101, audioRtpLost: 0, videoRtpSent: 5,
      videoRtpReceived: 6, videoFramesEncoded: 7, videoFramesDecoded: 8, videoKeyframesSent: 1, videoPliSent: 0,
      videoPliReceived: 0, videoBytesSent: 900,
    };
    f.native.stats = async (call) => (call === 'a@h/1' ? counters : null);
    const phone = createPhone(f.native);
    expect(await phone.stats('a@h/1')).toEqual(counters);
    expect(await phone.stats('a@h/2')).toBeNull();
  });
});
