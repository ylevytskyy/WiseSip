// The live adapters (ports of platforms/swift/Examples/Messenger/Sources/MessengerKit/Live/{LiveAccounts,LiveCalls}.swift)
// over the module's JS and a fake native module. Swift proves these only live; the mapping is locked here. Ported case:
// EndedCallTests `theAdapterDropsTheSdkCallWhenItIsReleased` (the SDK call is dropped on `release`).
import type { NativeCallInfo } from 'wisesip-expo/src/phone';
import { type Account, MessageFailure, PhoneException } from 'wisesip-expo/src/types';

import type { AppEvent } from '../../kit/appEvent';
import { SendError } from '../../kit/appEvent';
import { LiveAccounts } from '../liveAccounts';
import { LiveCalls } from '../liveCalls';
import { FakeNative } from './fakes/fakeNative';

const account = (user: string, domain = 'pbx.test'): Account => ({
  user, password: `test${user}`, domain, port: 5061, transport: 'tls', outboundProxy: null,
});

interface Rig {
  native: FakeNative;
  live: LiveAccounts;
  calls: LiveCalls;
  events: AppEvent[];
}

async function rig(...users: string[]): Promise<Rig> {
  const native = new FakeNative();
  native.results.set('addWithEndToEnd', (a: Account) => ({ phone: `${a.user}@${a.domain}`, newIdentity: false }));
  const live = await LiveAccounts.create(native.phone, { media: 'synthetic' });
  const events: AppEvent[] = [];
  live.run((event) => events.push(event));
  for (const user of users) await live.add(account(user), 'ns', () => undefined);
  return { native, live, calls: new LiveCalls(live), events };
}

const callInfo = (id: string, state: NativeCallInfo['state'], fields: Partial<NativeCallInfo> = {}): NativeCallInfo => ({
  id, account: id.split('/')[0], direction: 'incoming', remote: 'sip:1222@pbx.test', sipCallId: 'x', state, hasVideo: false,
  isOnHold: false, isRemoteOnHold: false, mode: 'idle', audioPath: 'normal', videoPath: 'normal', end: null, ...fields,
});

describe('LiveAccounts', () => {
  it('makes the Accounts with the media it was given', async () => {
    const { native } = await rig();
    expect(native.argsOf('createAccounts')).toEqual([['synthetic', 0]]);
  });

  it('adds an account with end-to-end text under the namespace and tells a new identity', async () => {
    const native = new FakeNative();
    native.results.set('addWithEndToEnd', { phone: '1221@pbx.test', newIdentity: true });
    const live = await LiveAccounts.create(native.phone, { media: 'automatic' });
    await expect(live.add(account('1221'), 'org.wisesip.messenger.expo', () => undefined)).resolves.toEqual({ newIdentity: true });
    expect(native.argsOf('addWithEndToEnd')).toEqual([[account('1221'), 'org.wisesip.messenger.expo']]);
  });

  it('rejects an unreadable state as the module does', async () => {
    const native = new FakeNative();
    native.rejections.set('addWithEndToEnd', FakeNative.refusal('stateUnreadable'));
    const live = await LiveAccounts.create(native.phone, { media: 'automatic' });
    await expect(live.add(account('1221'), 'ns', () => undefined)).rejects.toEqual(new PhoneException('stateUnreadable'));
  });

  it('removes the phone of a user and does nothing for an unknown one', async () => {
    const { native, live } = await rig('1221');
    await live.remove('1299');
    await live.remove('1221');
    await live.remove('1221');
    expect(native.argsOf('remove')).toEqual([['1221@pbx.test']]);
  });

  it('forgets the end-to-end key and state of a user', async () => {
    const { native, live } = await rig();
    await live.forgetEndToEnd('ns', '1221');
    expect(native.argsOf('forgetEndToEnd')).toEqual([['ns', '1221']]);
  });

  it('maps the registration states, a lost one to failed', async () => {
    const { native, events } = await rig('1221');
    for (const change of [
      { kind: 'registering' }, { kind: 'registered', expires: 60 }, { kind: 'failed', status: 403, reason: 'Forbidden' },
      { kind: 'lost', reason: 'timeout' }, { kind: 'stopped' },
    ] as const) native.emit('onRegistrationChanged', { phone: '1221@pbx.test', ...change });
    expect(events).toEqual([
      { type: 'registration', user: '1221', state: { kind: 'registering' } },
      { type: 'registration', user: '1221', state: { kind: 'registered' } },
      { type: 'registration', user: '1221', state: { kind: 'failed', reason: 'Forbidden' } },
      { type: 'registration', user: '1221', state: { kind: 'failed', reason: 'timeout' } },
      { type: 'registration', user: '1221', state: { kind: 'stopped' } },
    ]);
  });

  it('maps the events that come while the add is on its way', async () => {
    const native = new FakeNative();
    const live = await LiveAccounts.create(native.phone, { media: 'automatic' });
    const events: AppEvent[] = [];
    live.run((event) => events.push(event));
    native.results.set('addWithEndToEnd', () => {
      native.emit('onRegistrationChanged', { phone: '1221@pbx.test', kind: 'registered', expires: 60 });
      return { phone: '1221@pbx.test', newIdentity: false };
    });
    await live.add(account('1221'), 'ns', () => undefined);
    expect(events).toEqual([{ type: 'registration', user: '1221', state: { kind: 'registered' } }]);
  });

  it('maps the message events, peers reduced to their user part', async () => {
    const { native, events } = await rig('1221');
    const phone = '1221@pbx.test';
    native.emit('onMessageEvent', { phone, kind: 'received', from: 'sip:1222@pbx.test', text: 'привіт', encrypted: true });
    native.emit('onMessageEvent', { phone, kind: 'received', from: '1223@pbx.test', text: 'plain', encrypted: false });
    native.emit('onMessageEvent', { phone, kind: 'delivered', id: '1221@pbx.test/4' });
    native.emit('onMessageEvent', { phone, kind: 'trusted', peer: 'sips:1222@pbx.test;transport=tls', safetyNumber: '1 2' });
    native.emit('onMessageEvent', { phone, kind: 'keyChanged', peer: '<sip:1222@pbx.test>', safetyNumber: '3 4' });
    native.emit('onMessageEvent', { phone, kind: 'undecryptable', peer: 'sip:1224@pbx.test' });
    expect(events).toEqual([
      { type: 'received', user: '1221', from: '1222', text: 'привіт', encrypted: true },
      { type: 'received', user: '1221', from: '1223', text: 'plain', encrypted: false },
      { type: 'delivered', user: '1221', id: '1221@pbx.test/4' },
      { type: 'trusted', user: '1221', peer: '1222', safetyNumber: '1 2' },
      { type: 'keyChanged', user: '1221', peer: '1222', safetyNumber: '3 4' },
      { type: 'undecryptable', user: '1221', peer: '1224' },
    ]);
  });

  it('drops a received message that has no text', async () => {
    const { native, events } = await rig('1221');
    native.emit('onMessageEvent', { phone: '1221@pbx.test', kind: 'received', from: 'sip:1222@pbx.test', encrypted: false });
    expect(events).toEqual([]);
  });

  it('drops the modes of calls', async () => {
    const { native, events } = await rig('1221');
    native.emit('onCallEvent', { type: 'mode', account: '1221@pbx.test', callId: '1221@pbx.test/1', mode: 'private' });
    expect(events).toEqual([]);
  });

  it('tells a failed state save to the latest add of that account only, as no event', async () => {
    const { native, live, events } = await rig();
    const told: string[] = [];
    await live.add(account('1221'), 'ns', () => told.push('first'));
    await live.remove('1221');
    native.emit('onMessageEvent', { phone: '1221@pbx.test', kind: 'stateSaveFailed' });
    await live.add(account('1221'), 'ns', () => told.push('second'));
    native.emit('onMessageEvent', { phone: '1221@pbx.test', kind: 'stateSaveFailed' });
    expect(told).toEqual(['second']);
    expect(events).toEqual([]);
  });

  it('maps an incoming call and its changes to phases, ended answered only after it was active', async () => {
    const { native, events } = await rig('1221');
    const id = '1221@pbx.test/1';
    native.emit('onCallEvent', { type: 'incoming', account: '1221@pbx.test', call: callInfo(id, 'incoming') });
    native.emit('onCallEvent', { type: 'call', account: '1221@pbx.test', call: callInfo(id, 'active') });
    native.emit('onCallEvent', { type: 'call', account: '1221@pbx.test', call: callInfo(id, 'ended') });
    const handle = (events[0] as Extract<AppEvent, { type: 'incoming' }>).call;
    expect(events).toEqual([
      { type: 'incoming', user: '1221', call: handle },
      { type: 'callChanged', user: '1221', call: handle, phase: { kind: 'active' } },
      { type: 'callChanged', user: '1221', call: handle, phase: { kind: 'ended', answered: true } },
    ]);
  });

  it('maps an outgoing call: calling connects, ringing rings, an end before the answer is not answered', async () => {
    const { native, events } = await rig('1221');
    const id = '1221@pbx.test/2';
    for (const state of ['calling', 'ringing', 'ended'] as const)
      native.emit('onCallEvent', { type: 'call', account: '1221@pbx.test', call: callInfo(id, state, { direction: 'outgoing' }) });
    expect(events.map((e) => (e as Extract<AppEvent, { type: 'callChanged' }>).phase)).toEqual([
      { kind: 'connecting' }, { kind: 'ringing' }, { kind: 'ended', answered: false },
    ]);
  });

  it('gives a call of a re-added account a new handle, though the Core numbers it as a late call of the removed one', async () => {
    const { native, live, events } = await rig('1221');
    const id = '1221@pbx.test/1';
    await live.remove('1221');
    // A late event of the removed phone: its call is held again.
    native.emit('onCallEvent', { type: 'call', account: '1221@pbx.test', call: callInfo(id, 'active') });
    await live.add(account('1221'), 'ns', () => undefined);
    native.emit('onCallEvent', { type: 'incoming', account: '1221@pbx.test', call: callInfo(id, 'incoming') });
    const [late, fresh] = events.map((e) => (e as { call: string }).call);
    expect(fresh).not.toEqual(late);
  });

  it('drops the calls of an account whose registration stopped', async () => {
    const { native, events, calls } = await rig('1221');
    native.emit('onCallEvent', { type: 'incoming', account: '1221@pbx.test', call: callInfo('1221@pbx.test/1', 'incoming') });
    const handle = (events[0] as Extract<AppEvent, { type: 'incoming' }>).call;
    native.emit('onRegistrationChanged', { phone: '1221@pbx.test', kind: 'stopped' });
    expect(calls.call(handle)).toBeNull();
  });

  it('sends a text from the account of the user and resolves the receipt id', async () => {
    const { native, live } = await rig('1221');
    native.results.set('sendText', '1221@pbx.test/9');
    await expect(live.sendText('1221', '1222', 'hi')).resolves.toBe('1221@pbx.test/9');
    expect(native.argsOf('sendText')).toEqual([['1221@pbx.test', '1222', 'hi']]);
  });

  it('turns a refused send into its SendError', async () => {
    const { native, live } = await rig('1221');
    const sendError = async (): Promise<unknown> => live.sendText('1221', '1222', 'hi').catch((e: unknown) => e);
    native.results.set('sendText', { failure: { reason: 'Not Found', status: 404 } });
    expect(await sendError()).toEqual(new SendError({ kind: 'failed', status: 404, reason: 'Not Found' }));
    expect(((await sendError()) as SendError).detail).toEqual({ kind: 'failed', status: 404, reason: 'Not Found' });
    native.results.set('sendText', { failure: { reason: 'timeout' } });
    expect(((await sendError()) as SendError).detail).toEqual({ kind: 'failed', reason: 'timeout' });
    native.rejections.set('sendText', FakeNative.refusal('wrongState'));
    expect(((await sendError()) as SendError).detail).toEqual({ kind: 'wrongState' });
    native.rejections.set('sendText', FakeNative.refusal('invalidArgument'));
    expect(((await sendError()) as SendError).detail).toEqual({ kind: 'invalidArgument' });
    native.rejections.set('sendText', FakeNative.refusal('notRegistered'));
    expect(((await sendError()) as SendError).detail).toEqual({ kind: 'other', reason: 'notRegistered' });
    native.rejections.set('sendText', new TypeError('bridge gone'));
    expect(((await sendError()) as SendError).detail).toEqual({ kind: 'other', reason: 'TypeError' });
  });

  it('refuses a send from an unknown user as invalidArgument', async () => {
    const { live } = await rig();
    const error = await live.sendText('1299', '1222', 'hi').catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SendError);
    expect((error as SendError).detail).toEqual({ kind: 'invalidArgument' });
    expect(error).not.toBeInstanceOf(MessageFailure);
  });

  it('asks the phone of the user for identity decisions and safety numbers', async () => {
    const { native, live } = await rig('1221');
    native.results.set('safetyNumber', '12345 67890');
    await live.acceptIdentity('1221', '1222', 'a');
    await live.rejectIdentity('1221', '1223', 'b');
    await expect(live.safetyNumber('1221', '1222')).resolves.toBe('12345 67890');
    expect(native.argsOf('acceptIdentity')).toEqual([['1221@pbx.test', '1222', 'a']]);
    expect(native.argsOf('rejectIdentity')).toEqual([['1221@pbx.test', '1223', 'b']]);
    expect(native.argsOf('safetyNumber')).toEqual([['1221@pbx.test', '1222']]);
  });

  it('refuses identity calls for an unknown user as invalidArgument', async () => {
    const { live } = await rig();
    const refused = new PhoneException('invalidArgument');
    await expect(live.acceptIdentity('1299', '1222', 'a')).rejects.toEqual(refused);
    await expect(live.rejectIdentity('1299', '1222', 'a')).rejects.toEqual(refused);
    await expect(live.safetyNumber('1299', '1222')).rejects.toEqual(refused);
  });

  it('stops the Accounts and maps nothing after the loop ends', async () => {
    const { native, live, events } = await rig('1221');
    await live.stop();
    native.emit('onRegistrationChanged', { phone: '1221@pbx.test', kind: 'stopped' });
    expect(native.argsOf('stop')).toEqual([[]]);
    expect(events).toEqual([]);
  });

  it('reduces an address to its user part', () => {
    expect(['sip:1002@host', 'sips:1002@host;x=y', '1002@host', 'SIP:1002@host', '1002'].map(LiveAccounts.user)).toEqual([
      '1002', '1002', '1002', '1002', '1002',
    ]);
  });
});

describe('LiveCalls', () => {
  it('dials with startCall and gives the handle the call events carry, also when they come first', async () => {
    const { native, calls, events } = await rig('1221');
    native.results.set('startCall', () => {
      native.emit('onCallEvent', {
        type: 'call', account: '1221@pbx.test', call: callInfo('1221@pbx.test/3', 'calling', { direction: 'outgoing' }),
      });
      return '1221@pbx.test/3';
    });
    const handle = await calls.dial('1221', '1222', true);
    native.emit('onCallEvent', {
      type: 'call', account: '1221@pbx.test', call: callInfo('1221@pbx.test/3', 'ringing', { direction: 'outgoing' }),
    });
    expect(native.argsOf('startCall')).toEqual([['1221@pbx.test', '1222', true]]);
    expect(events.map((e) => (e as Extract<AppEvent, { type: 'callChanged' }>).call)).toEqual([handle, handle]);
  });

  it('knows a dialled call before its first event: the peer and the kind asked for', async () => {
    const { native, calls } = await rig('1221');
    native.results.set('startCall', '1221@pbx.test/3');
    const handle = await calls.dial('1221', 'sip:1222@pbx.test', true);
    expect(calls.details(handle)).toEqual({ peer: '1222', video: true });
    expect(calls.call(handle)?.id).toBe('1221@pbx.test/3');
  });

  it('refuses to dial from an unknown user as invalidArgument', async () => {
    const { calls } = await rig();
    await expect(calls.dial('1299', '1222', false)).rejects.toEqual(new PhoneException('invalidArgument'));
  });

  it('describes a call by the user part of its remote and its video', async () => {
    const { native, calls, events } = await rig('1221');
    native.emit('onCallEvent', {
      type: 'incoming', account: '1221@pbx.test', call: callInfo('1221@pbx.test/1', 'incoming', { hasVideo: true }),
    });
    const handle = (events[0] as Extract<AppEvent, { type: 'incoming' }>).call;
    expect(calls.details(handle)).toEqual({ peer: '1222', video: true });
    expect(calls.details('1221#99')).toBeNull();
  });

  it('answers a call, declines one that still rings and hangs up one that does not', async () => {
    const { native, calls, events } = await rig('1221');
    const id = '1221@pbx.test/1';
    native.emit('onCallEvent', { type: 'incoming', account: '1221@pbx.test', call: callInfo(id, 'incoming') });
    const handle = (events[0] as Extract<AppEvent, { type: 'incoming' }>).call;
    await calls.hangUp(handle);
    await calls.answer(handle, true);
    native.emit('onCallEvent', { type: 'call', account: '1221@pbx.test', call: callInfo(id, 'active') });
    await calls.hangUp(handle);
    expect(native.argsOf('decline')).toEqual([[id]]);
    expect(native.argsOf('answer')).toEqual([[id, true]]);
    expect(native.argsOf('hangUp')).toEqual([[id]]);
  });

  it('refuses commands for an unknown call as noSuchCall', async () => {
    const { calls } = await rig('1221');
    await expect(calls.answer('1221#9', false)).rejects.toEqual(new PhoneException('noSuchCall'));
    await expect(calls.hangUp('1221#9')).rejects.toEqual(new PhoneException('noSuchCall'));
  });

  // EndedCallTests.theAdapterDropsTheSdkCallWhenItIsReleased
  it('theAdapterDropsTheSdkCallWhenItIsReleased', async () => {
    const { native, live, calls, events } = await rig('1221');
    native.emit('onCallEvent', { type: 'incoming', account: '1221@pbx.test', call: callInfo('1221@pbx.test/1', 'active') });
    const handle = (events[0] as Extract<AppEvent, { type: 'incoming' }>).call;
    expect(calls.call(handle)?.id).toBe('1221@pbx.test/1');
    expect(live.heldCalls).toBe(1);
    calls.release(handle);
    expect(calls.call(handle)).toBeNull();
    expect(live.heldCalls).toBe(0);
  });
});
