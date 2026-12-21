import { ManualClock, SimulatedPhone, type SimulatedOptions } from '../simulated';
import {
  PhoneException, phoneIdOf, type Account, type CallId, type CallInfo, type PhoneError, type PhoneEvent, type PhoneId,
} from '../types';

// Every case names its Swift twin in .logs/expo-sample/slice9-mapping.md.

const acct = (user: string, domain = 'pbx.test', password = 'x'): Account => ({
  user, password, domain, port: 5060, transport: 'udp', outboundProxy: null,
});

function rig(options: SimulatedOptions = {}) {
  const clock = new ManualClock();
  const sim = new SimulatedPhone({ clock, registerDelayMs: 300, ringDelayMs: 500, answerDelayMs: 1500, ...options });
  const events: PhoneEvent[] = [];
  sim.subscribe((event) => events.push(event));
  return { clock, sim, events };
}
type Rig = ReturnType<typeof rig>;

/** An Accounts with these users (domain pbx.test), all registered. */
async function start(r: Rig, ...users: string[]): Promise<PhoneId[]> {
  await r.sim.createAccounts({ media: 'synthetic' });
  const ids: PhoneId[] = [];
  for (const user of users) ids.push(await r.sim.add(acct(user)));
  r.clock.advance(300);
  return ids;
}

/** Dials `target` from `phone` and lets the simulated far end answer (500 ms of ringing, 1500 ms to the answer). */
async function dialAnswered(r: Rig, phone: PhoneId, target = '1003', video = true): Promise<CallId> {
  const call = await r.sim.startCall(phone, target, video);
  r.clock.advance(2000);
  return call;
}

async function infos(r: Rig): Promise<Record<CallId, CallInfo>> {
  return Object.fromEntries((await r.sim.calls()).map((c) => [c.id, c]));
}
const modeOf = async (r: Rig, call: CallId) => (await infos(r))[call]?.mode;

/** "call:1111:active", "mode:1111:private", "incoming:1111:incoming", "registration:1111:registered". */
function summary(e: PhoneEvent): string {
  const user = e.account.split('@')[0];
  if (e.type === 'mode') return 'mode:' + user + ':' + e.mode;
  if (e.type === 'registration') return 'registration:' + user + ':' + e.registration.kind;
  return e.type + ':' + user + ':' + e.call.state;
}
const names = (events: PhoneEvent[]) => events.map(summary);

async function refused(promise: Promise<unknown>, error: PhoneError) {
  await expect(promise).rejects.toBeInstanceOf(PhoneException);
  await expect(promise).rejects.toMatchObject({ error });
}

describe('registration', () => {
  it('registers a phone after the configured delay and says so once', async () => {
    const r = rig({ expires: 3599 });
    await r.sim.createAccounts({ media: 'automatic' });
    const id = await r.sim.add(acct('1001'));
    expect(id).toBe('1001@pbx.test');
    r.clock.advance(299);
    expect(r.events).toEqual([]);
    r.clock.advance(1);
    expect(r.events).toEqual([
      { type: 'registration', account: '1001@pbx.test', registration: { kind: 'registered', expires: 3599 } },
    ]);
    r.clock.advance(60_000);
    expect(r.events).toHaveLength(1);
  });

  it('shows a registered phone stopped after it is removed', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    r.events.length = 0;
    await r.sim.remove(a);
    expect(r.events).toEqual([{ type: 'registration', account: a, registration: { kind: 'stopped' } }]);
  });

  it('keeps the failure when the stop that follows a failed registration comes', async () => {
    const r = rig({ registrar: () => ({ status: 403, reason: 'Forbidden' }) });
    const [a] = await start(r, '1001');
    expect(r.events).toEqual([
      { type: 'registration', account: a, registration: { kind: 'failed', status: 403, reason: 'Forbidden' } },
    ]);
    await r.sim.remove(a);
    expect(r.events).toHaveLength(1);
  });

  it('keeps the loss when the stop that follows a lost registration comes', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    r.sim.loseRegistration(a, 'timeout');
    expect(r.events.at(-1)).toEqual({ type: 'registration', account: a, registration: { kind: 'lost', reason: 'timeout' } });
    const before = r.events.length;
    await r.sim.remove(a);
    expect(r.events).toHaveLength(before);
  });

  it('ends the calls of a phone whose registration is lost with registrationLost', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a);
    r.sim.loseRegistration(a, 'timeout');
    expect((await r.sim.calls())).toEqual([]);
    const ended = r.events.find((e) => e.type === 'call' && e.call.id === call && e.call.state === 'ended');
    expect(ended && ended.type === 'call' && ended.call.end?.kind).toBe('registrationLost');
  });

  it('refuses a call from a phone that is not registered with notRegistered', async () => {
    const r = rig();
    await r.sim.createAccounts({ media: 'synthetic' });
    const a = await r.sim.add(acct('1001'));
    await refused(r.sim.startCall(a, '1003', true), 'notRegistered');
  });
});

describe('outgoing calls', () => {
  it('rings and is then answered by the simulated far end', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    r.events.length = 0;
    const call = await r.sim.startCall(a, '1003', true);
    expect(call).toBe('1001@pbx.test/1');
    const first = r.events[0];
    expect(first.type === 'call' && first.call).toMatchObject({
      id: call, account: a, direction: 'outgoing', remote: '1003', state: 'calling', hasVideo: true, mode: 'idle', end: null,
    });
    r.clock.advance(499);
    expect(names(r.events)).toEqual(['call:1001:calling']);
    r.clock.advance(1);
    expect(names(r.events)).toEqual(['call:1001:calling', 'call:1001:ringing']);
    r.clock.advance(1499);
    expect(names(r.events)).toHaveLength(2);
    r.clock.advance(1);
    expect(names(r.events)).toEqual(['call:1001:calling', 'call:1001:ringing', 'call:1001:active', 'mode:1001:private']);
    expect((await infos(r))[call]).toMatchObject({ state: 'active', mode: 'private', hasVideo: true });
  });

  it('refuses an empty target with invalidArgument', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    await refused(r.sim.startCall(a, '', true), 'invalidArgument');
  });

  it('ends the call as the far end decides when the far end refuses', async () => {
    const r = rig({ farEnd: (target) => (target === '1099' ? { end: 'busy' } : 'answer') });
    const [a] = await start(r, '1001');
    r.events.length = 0;
    const call = await r.sim.startCall(a, '1099', false);
    r.clock.advance(5000);
    const last = r.events.at(-1);
    expect(last && last.type === 'call' && last.call).toMatchObject({
      id: call, state: 'ended', end: { kind: 'busy', sipStatus: 486, reason: 'Busy Here', report: '' },
    });
    expect(await r.sim.calls()).toEqual([]);
  });

  it('ends a call that is hung up before the answer as cancelled', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await r.sim.startCall(a, '1003', true);
    r.clock.advance(500);
    await r.sim.hangUp(call);
    const last = r.events.at(-1);
    expect(last && last.type === 'call' && last.call.end).toMatchObject({ kind: 'cancelled', sipStatus: null });
    r.clock.advance(10_000);
    expect(r.events.at(-1)).toBe(last);
  });

  it('ends an answered call as localHangup when we hang up and as remoteHangup when the far end does', async () => {
    const r = rig();
    const [a, b] = await start(r, '1001', '1002');
    const mine = await dialAnswered(r, a);
    const theirs = await dialAnswered(r, b);
    await r.sim.hangUp(mine);
    r.sim.farHangUp(theirs);
    const ends = r.events.flatMap((e) => (e.type === 'call' && e.call.state === 'ended' ? [[e.call.id, e.call.end?.kind]] : []));
    expect(ends).toEqual([[mine, 'localHangup'], [theirs, 'remoteHangup']]);
  });

  it('puts the end of a call that was answered into a report line', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a, '1003', false);
    r.clock.advance(1000);
    await r.sim.hangUp(call);
    const last = r.events.at(-1);
    expect(last && last.type === 'call' && last.call.end?.report).toBe(
      'ENDED reason=local-bye duration=1.0 rtp_sent=50 rtp_received=50 rtp_lost=0',
    );
  });
});

describe('incoming calls', () => {
  it('rings an injected call until it is answered, declined or hung up, however long it takes', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    r.events.length = 0;
    const call = r.sim.injectIncoming(a, 'Alice Moreau', true);
    r.clock.advance(3_600_000);
    expect(names(r.events)).toEqual(['incoming:1001:incoming']);
    expect((await infos(r))[call]).toMatchObject({
      direction: 'incoming', remote: 'Alice Moreau', state: 'incoming', hasVideo: true, mode: 'idle',
    });
  });

  it('answers an injected call and gives it the focus', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    r.events.length = 0;
    const call = r.sim.injectIncoming(a, '1003', true);
    await r.sim.answer(call, true);
    expect(names(r.events)).toEqual(['incoming:1001:incoming', 'call:1001:active', 'mode:1001:private']);
    expect((await infos(r))[call]).toMatchObject({ state: 'active', hasVideo: true, mode: 'private' });
  });

  it('answers a video call without video when asked, and cannot add video to an audio call', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const video = r.sim.injectIncoming(a, '1003', true);
    const audio = r.sim.injectIncoming(a, '1004', false);
    await r.sim.answer(video, false);
    await r.sim.answer(audio, true);
    const all = await infos(r);
    expect(all[video].hasVideo).toBe(false);
    expect(all[audio].hasVideo).toBe(false);
  });

  it('declines an injected call as localDeclined', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    r.events.length = 0;
    const call = r.sim.injectIncoming(a, '1003', true);
    await r.sim.decline(call);
    expect(names(r.events)).toEqual(['incoming:1001:incoming', 'call:1001:ended']);
    const last = r.events.at(-1);
    expect(last && last.type === 'call' && last.call.end).toMatchObject({ kind: 'localDeclined', sipStatus: null });
    expect(await r.sim.calls()).toEqual([]);
  });

  it('counts a hang up of a ringing call as localDeclined and a caller who gives up as missed', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const one = r.sim.injectIncoming(a, '1003', true);
    const two = r.sim.injectIncoming(a, '1004', true);
    await r.sim.hangUp(one);
    r.sim.farHangUp(two);
    const ends = r.events.flatMap((e) => (e.type === 'call' && e.call.state === 'ended' ? [e.call.end?.kind] : []));
    expect(ends).toEqual(['localDeclined', 'missed']);
  });

  it('refuses to answer or decline a call that is not ringing with wrongState', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = r.sim.injectIncoming(a, '1003', true);
    await r.sim.answer(call, true);
    await refused(r.sim.answer(call, true), 'wrongState');
    await refused(r.sim.decline(call), 'wrongState');
    const outgoing = await r.sim.startCall(a, '1004', true);
    await refused(r.sim.answer(outgoing, true), 'wrongState');
  });

  it('gives one incoming event and then one call event for each later change of a ringing call', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    r.events.length = 0;
    const call = r.sim.injectIncoming(a, '1003', true);
    await r.sim.answer(call, true);
    await r.sim.hangUp(call);
    const calls = names(r.events.filter((e) => e.type !== 'mode'));
    expect(calls).toEqual(['incoming:1111:incoming', 'call:1111:active', 'call:1111:ended']);
  });

  it('tags the events with their own account and tells two calls with the same number apart', async () => {
    const r = rig({ registrar: (account) => (account.user === '1112' ? { status: 403, reason: 'Forbidden' } : null) });
    const [a, b] = await start(r, '1111', '1112');
    const one = r.sim.injectIncoming(a, '1003', true);
    const two = r.sim.injectIncoming(b, '1004', true);

    const registrations = r.events.filter((e) => e.type === 'registration');
    expect(registrations).toEqual([
      { type: 'registration', account: a, registration: { kind: 'registered', expires: 3599 } },
      { type: 'registration', account: b, registration: { kind: 'failed', status: 403, reason: 'Forbidden' } },
    ]);
    const incoming = r.events.filter((e) => e.type === 'incoming');
    expect(incoming.map((e) => e.account)).toEqual([a, b]);
    expect(r.events.filter((e) => e.type === 'call')).toEqual([]);
    expect(one).not.toBe(two);
    expect(one.endsWith('/1') && two.endsWith('/1')).toBe(true);
    expect((await r.sim.list()).map(phoneIdOf)).toEqual([a, b]);
  });
});

describe('hold, mute, DTMF and stats', () => {
  it('holds and resumes a call and says so with its mode and its hold flag', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a);
    r.events.length = 0;
    await r.sim.hold(call);
    expect(names(r.events)).toEqual(['mode:1001:held', 'call:1001:active']);
    expect((await infos(r))[call]).toMatchObject({ mode: 'held', isOnHold: true });
    await r.sim.hold(call); // held again with success (it retries SIP after a failed hold)
    r.events.length = 0;
    await r.sim.resume(call);
    expect(names(r.events)).toEqual(['mode:1001:private', 'call:1001:active']);
    expect((await infos(r))[call]).toMatchObject({ mode: 'private', isOnHold: false });
    await refused(r.sim.resume(call), 'wrongState');
  });

  it('shows the far end holding us as a call event with isRemoteOnHold', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a);
    r.events.length = 0;
    r.sim.setRemoteHold(call, true);
    expect(names(r.events)).toEqual(['call:1001:active']);
    expect((await infos(r))[call].isRemoteOnHold).toBe(true);
    r.sim.setRemoteHold(call, false);
    expect((await infos(r))[call].isRemoteOnHold).toBe(false);
  });

  it('records the digits sent and refuses others', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a);
    await r.sim.sendDtmf(call, '12#*A');
    await r.sim.sendDtmf(call, 'D0');
    expect(r.sim.sentDigits(call)).toBe('12#*AD0');
    await refused(r.sim.sendDtmf(call, '1x'), 'invalidArgument');
    await refused(r.sim.sendDtmf(call, ''), 'invalidArgument');
    const ringing = await r.sim.startCall(a, '1004', true);
    await refused(r.sim.sendDtmf(ringing, '1'), 'wrongState');
  });

  it('keeps the mute and camera switches of a phone and refuses an unknown phone', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    expect(r.sim.isMuted(a)).toBe(false);
    expect(r.sim.isCameraEnabled(a)).toBe(true);
    await r.sim.setMuted(a, true);
    await r.sim.setCameraEnabled(a, false);
    expect(r.sim.isMuted(a)).toBe(true);
    expect(r.sim.isCameraEnabled(a)).toBe(false);
    await refused(r.sim.setMuted('9@pbx.test', true), 'invalidArgument');
    await refused(r.sim.setCameraEnabled('9@pbx.test', true), 'invalidArgument');
  });

  it('grows the counters of a video call at 50 audio and 15 video packets a second', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a, '1003', true);
    r.clock.advance(2000);
    expect(await r.sim.stats(call)).toEqual({
      hasVideo: true, durationMs: 2000, audioRtpSent: 100, audioRtpReceived: 100, audioRtpLost: 0,
      videoRtpSent: 30, videoRtpReceived: 30, videoFramesEncoded: 30, videoFramesDecoded: 30, videoKeyframesSent: 1,
      videoPliSent: 0, videoPliReceived: 0, videoBytesSent: 30 * 800,
    });
    r.clock.advance(500);
    const later = await r.sim.stats(call);
    expect([later?.durationMs, later?.audioRtpSent, later?.videoRtpSent]).toEqual([2500, 125, 37]);
  });

  it('has no video counters on an audio call', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a, '1003', false);
    r.clock.advance(1000);
    expect(await r.sim.stats(call)).toMatchObject({
      hasVideo: false, durationMs: 1000, audioRtpSent: 50, videoRtpSent: 0, videoFramesEncoded: 0, videoKeyframesSent: 0, videoBytesSent: 0,
    });
  });

  it('has no counters before the answer, after the end and for a call that is not here', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await r.sim.startCall(a, '1003', true);
    expect(await r.sim.stats(call)).toBeNull();
    r.clock.advance(2000);
    expect(await r.sim.stats(call)).not.toBeNull();
    await r.sim.hangUp(call);
    expect(await r.sim.stats(call)).toBeNull();
    expect(await r.sim.stats('nobody@pbx.test/9')).toBeNull();
  });

  it('runs without real time: nothing moves until the injected clock does', async () => {
    jest.useFakeTimers();
    try {
      const r = rig();
      const [a] = await start(r, '1001');
      const call = await r.sim.startCall(a, '1003', true);
      jest.advanceTimersByTime(60_000);
      expect((await infos(r))[call].state).toBe('calling');
    } finally {
      jest.useRealTimers();
    }
  });
});

describe('a media profile for the counters', () => {
  it('starts the media late, lags what is received and counts packets per frame and bytes per packet', async () => {
    const r = rig({
      media: {
        startDelayMs: 800, audioLagMs: 100, videoLagMs: 60, videoPacketsPerFrame: 5.44, videoBytesPerPacket: 1071, keyframesSent: 2, pliSent: 1,
      },
    });
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a, '1003', true);
    r.clock.advance(4000);
    // 4 s after the answer, 3.2 s of media: 160 audio packets and 48 frames sent; 3.1 s and 3.14 s arrived.
    expect(await r.sim.stats(call)).toEqual({
      hasVideo: true, durationMs: 4000, audioRtpSent: 160, audioRtpReceived: 155, audioRtpLost: 0,
      videoRtpSent: 261, videoRtpReceived: 256, videoFramesEncoded: 48, videoFramesDecoded: 47, videoKeyframesSent: 2,
      videoPliSent: 1, videoPliReceived: 0, videoBytesSent: 261 * 1071,
    });
  });

  it('stops the counters while the call is held, when asked to, and goes on after it is resumed', async () => {
    const r = rig({ media: { pauseOnHold: true } });
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a, '1003', false);
    r.clock.advance(2000);
    await r.sim.hold(call);
    r.clock.advance(3000);
    expect(await r.sim.stats(call)).toMatchObject({ durationMs: 5000, audioRtpSent: 100 });
    await r.sim.resume(call);
    r.clock.advance(1000);
    expect(await r.sim.stats(call)).toMatchObject({ durationMs: 6000, audioRtpSent: 150 });
  });

  it('keeps counting while held when not asked to stop', async () => {
    const r = rig();
    const [a] = await start(r, '1001');
    const call = await dialAnswered(r, a, '1003', false);
    await r.sim.hold(call);
    r.clock.advance(2000);
    expect(await r.sim.stats(call)).toMatchObject({ audioRtpSent: 100 });
  });
});

describe('the Bridge: modes, merge, split, focus', () => {
  it('holds the first call when a second becomes active and gives the second the focus', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    const first = await dialAnswered(r, a);
    r.events.length = 0;
    const second = await dialAnswered(r, b);
    expect(names(r.events.filter((e) => e.type === 'mode'))).toEqual(['mode:1111:held', 'mode:1112:private']);
    expect(await infos(r)).toMatchObject({
      [first]: { mode: 'held', isOnHold: true },
      [second]: { mode: 'private', isOnHold: false },
    });
  });

  it('merges calls of two phones with a mode event for each, and a call that ends leaves the other private', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    const first = await dialAnswered(r, a);
    const second = await dialAnswered(r, b);
    r.events.length = 0;
    await r.sim.merge([first, second]);
    expect(names(r.events.filter((e) => e.type === 'mode'))).toEqual(['mode:1111:merged', 'mode:1112:merged']);
    expect(await infos(r)).toMatchObject({ [first]: { mode: 'merged', isOnHold: false }, [second]: { mode: 'merged' } });

    r.events.length = 0;
    r.sim.farHangUp(first);
    expect(names(r.events)).toEqual(['mode:1111:idle', 'call:1111:ended', 'mode:1112:private']);
    expect(await modeOf(r, second)).toBe('private');
  });

  it('holds the active legs outside the merge group when two others are merged', async () => {
    const r = rig();
    const [a, b, c] = await start(r, '1111', '1112', '1113');
    const first = await dialAnswered(r, a);
    const second = await dialAnswered(r, b);
    const third = await dialAnswered(r, c);
    expect(await modeOf(r, third)).toBe('private');
    r.events.length = 0;
    await r.sim.merge([first, second]);
    expect(names(r.events.filter((e) => e.type === 'mode'))).toEqual(['mode:1111:merged', 'mode:1112:merged', 'mode:1113:held']);
    expect(await infos(r)).toMatchObject({
      [first]: { mode: 'merged', isOnHold: false },
      [second]: { mode: 'merged', isOnHold: false },
      [third]: { mode: 'held', isOnHold: true },
    });
  });

  it('sends merge, split, focus and hold to the Bridge and throws its refusals unchanged', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    const first = await dialAnswered(r, a);
    const second = await dialAnswered(r, b);

    await r.sim.merge([first, second]);
    await refused(r.sim.hold(second), 'merged');
    await r.sim.split(first);
    expect([await modeOf(r, first), await modeOf(r, second)]).toEqual(['private', 'held']);
    await refused(r.sim.split(first), 'notMerged');
    await r.sim.focus(second);
    expect([await modeOf(r, first), await modeOf(r, second)]).toEqual(['held', 'private']);
    await r.sim.hold(second);
    expect([await modeOf(r, first), await modeOf(r, second)]).toEqual(['held', 'held']);
    await refused(r.sim.merge([first]), 'notMerged');
    await refused(r.sim.merge([]), 'notMerged');
    await refused(r.sim.merge([first, first]), 'notMerged');
    const ringing = await r.sim.startCall(a, '1099', true);
    // A dialled call that is not the phone's current one (its newest active call is) is noSuchCall, not wrongState.
    await refused(r.sim.hold(ringing), 'noSuchCall');
    await refused(r.sim.merge([ringing, second]), 'noSuchCall');
  });

  it('gives a mode to the newest active call of a phone only and calls the others idle', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const first = r.sim.injectIncoming(a, '1003', true);
    await r.sim.answer(first, true);
    const second = r.sim.injectIncoming(a, '1004', true);
    expect(await infos(r)).toMatchObject({ [first]: { mode: 'private' }, [second]: { mode: 'idle' } });
    r.events.length = 0;
    await r.sim.answer(second, true);
    expect(await infos(r)).toMatchObject({ [first]: { state: 'active', mode: 'idle' }, [second]: { mode: 'private' } });
    expect(names(r.events.filter((e) => e.type === 'mode'))).toEqual(['mode:1111:idle', 'mode:1111:private']);
  });

  it('ends a mode with its call and does not hand it to the next call', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const first = r.sim.injectIncoming(a, '1003', true);
    await r.sim.answer(first, true);
    r.sim.farHangUp(first);
    const next = r.sim.injectIncoming(a, '1004', true);
    expect((await infos(r))[next]).toMatchObject({ state: 'incoming', mode: 'idle' });
    await r.sim.answer(next, true);
    expect((await infos(r))[next].mode).toBe('private');
  });

  it('makes a call idle before its ended event, which is its last event, and says idle only once', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const call = r.sim.injectIncoming(a, '1003', true);
    await r.sim.answer(call, true);
    r.events.length = 0;
    r.sim.farHangUp(call);
    r.clock.advance(1000);
    const own = r.events.flatMap((e) =>
      e.type === 'mode' && e.call === call ? ['mode ' + e.mode] : e.type === 'call' && e.call.id === call ? [e.call.state + ' ' + e.call.mode] : []);
    expect(own).toEqual(['mode idle', 'ended idle']);
  });

  it('keeps the private mode of a new call when the call before it ends right away', async () => {
    for (let round = 0; round < 3; round++) {
      const r = rig();
      const [a] = await start(r, '1111');
      const one = r.sim.injectIncoming(a, '1003', true);
      await r.sim.answer(one, true);
      const two = r.sim.injectIncoming(a, '1004', true);
      r.sim.farHangUp(one);
      await r.sim.answer(two, true);
      expect(await modeOf(r, two)).toBe('private');
      const last = r.events.filter((e) => e.type === 'call' && e.call.id === one).at(-1);
      expect(last && last.type === 'call' && last.call.state).toBe('ended');
    }
  });

  it('refuses a command on a call that ended with noSuchCall and changes nothing, also when a new call runs on the phone', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    const old = await dialAnswered(r, a);
    const other = await dialAnswered(r, b);
    r.sim.farHangUp(old);
    const fresh = r.sim.injectIncoming(a, '1005', true);
    await r.sim.answer(fresh, true);
    const before = r.events.length;
    const modes = async () => [await modeOf(r, fresh), await modeOf(r, other)];
    const start0 = await modes();

    await refused(r.sim.hold(old), 'noSuchCall');
    await refused(r.sim.focus(old), 'noSuchCall');
    await refused(r.sim.split(old), 'noSuchCall');
    await refused(r.sim.merge([old]), 'noSuchCall');
    await refused(r.sim.merge([other, old]), 'noSuchCall');
    await refused(r.sim.merge([old, other]), 'noSuchCall');
    expect(r.events).toHaveLength(before);
    expect(await modes()).toEqual(start0);

    await r.sim.merge([fresh, other]);
    expect(await modes()).toEqual(['merged', 'merged']);
  });

  it('refuses a command on a call of a phone that was removed and added again with noSuchCall', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const old = r.sim.injectIncoming(a, '1003', true);
    await r.sim.remove(a);
    await r.sim.add(acct('1111'));
    await refused(r.sim.hold(old), 'noSuchCall');
    await refused(r.sim.focus(old), 'noSuchCall');
    await refused(r.sim.split(old), 'noSuchCall');
    await refused(r.sim.merge([old]), 'noSuchCall');
  });

  it('lets a command name the current call of a phone and no other call of it', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const first = r.sim.injectIncoming(a, '1003', true);
    await r.sim.answer(first, true);
    const second = r.sim.injectIncoming(a, '1004', true);
    await r.sim.answer(second, true);
    await refused(r.sim.hold(first), 'noSuchCall');
    expect(await modeOf(r, second)).toBe('private');
    await r.sim.hold(second);
    expect(await modeOf(r, second)).toBe('held');
  });

  it('passes a call that is not active yet on as wrongState and an older call of the phone is noSuchCall', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const calling = await r.sim.startCall(a, '1002', true);
    await refused(r.sim.hold(calling), 'wrongState');
    r.sim.injectIncoming(a, '1007', true);
    await refused(r.sim.hold(calling), 'noSuchCall');
  });

  it('gives the same merge error whichever order calls with several causes stand in', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    const ended = await dialAnswered(r, a);
    const other = await dialAnswered(r, b);
    r.sim.farHangUp(ended);
    const good = r.sim.injectIncoming(a, '1005', true);
    await r.sim.answer(good, true);
    const foreign = 'nobody@elsewhere/1';
    const lists: CallId[][] = [
      [foreign, ended], [ended, foreign], [good, foreign, ended], [foreign, good, ended], [ended, good, foreign],
      [ended, foreign, good], [other, ended, foreign], [foreign, ended, other],
    ];
    for (const list of lists) await refused(r.sim.merge(list), 'invalidArgument');
    for (const list of [[ended, good], [good, ended], [other, ended, good]]) await refused(r.sim.merge(list), 'noSuchCall');
  });

  it('gives each phone own mode event after a merge, in the order the phones were added', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    const one = r.sim.injectIncoming(a, '1003', true);
    const two = r.sim.injectIncoming(b, '1004', true);
    await r.sim.answer(two, true);
    await r.sim.answer(one, true);
    r.events.length = 0;
    await r.sim.merge([one, two]);
    const merged = r.events.filter((e) => e.type === 'mode' && e.mode === 'merged');
    expect(merged.map((e) => e.account)).toEqual([a, b]);
  });
});

describe('accounts and stopping', () => {
  it('refuses unknown accounts and foreign calls as invalid and a duplicate user and domain, whatever its password', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    await refused(r.sim.startCall('9999@pbx.test', '1002', true), 'invalidArgument');
    await refused(r.sim.add(acct('1111')), 'invalidArgument');
    await refused(r.sim.add({ ...acct('1111'), password: 'another', port: 5070 }), 'invalidArgument');
    await refused(r.sim.merge(['x@y/1', 'x@y/1']), 'invalidArgument');
    expect((await r.sim.list()).map(phoneIdOf)).toEqual([a, b]);
    const call = await r.sim.startCall(b, '1002', false);
    expect((await infos(r))[call]).toMatchObject({ account: b, hasVideo: false });
  });

  it('removes that phone only and ends its calls while the others go on', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    const mine = await dialAnswered(r, a);
    const theirs = await dialAnswered(r, b);
    r.events.length = 0;
    await r.sim.remove(a);
    expect((await r.sim.list()).map(phoneIdOf)).toEqual([b]);
    const end = r.events.find((e) => e.type === 'call' && e.call.id === mine && e.call.state === 'ended');
    expect(end && end.type === 'call' && end.call.end?.kind).toBe('phoneStopped');
    expect((await infos(r))[theirs].state).toBe('active');
    expect(await r.sim.stop()).toBeNull();
    expect(await r.sim.stop()).toBeNull();
  });

  it('refuses a call of a removed phone with noSuchCall and not invalidArgument', async () => {
    const r = rig();
    const [a, b] = await start(r, '1111', '1112');
    const call = r.sim.injectIncoming(a, '1003', true);
    r.sim.injectIncoming(b, '1004', true);
    await r.sim.remove(a);
    expect((await r.sim.list()).map(phoneIdOf)).toEqual([b]);
    for (const command of [() => r.sim.hold(call), () => r.sim.focus(call), () => r.sim.split(call), () => r.sim.merge([call])]) {
      await refused(command(), 'noSuchCall');
    }
  });

  it('refuses every command with stopped once the stop has begun', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const call = await r.sim.startCall(a, '1002', true);
    await r.sim.stop();
    await refused(r.sim.add(acct('9')), 'stopped');
    await refused(r.sim.startCall(a, '1002', true), 'stopped');
    await refused(r.sim.merge([call]), 'stopped');
    await refused(r.sim.split(call), 'stopped');
    await refused(r.sim.focus(call), 'stopped');
    await refused(r.sim.hold(call), 'stopped');
    await refused(r.sim.resume(call), 'stopped');
    await refused(r.sim.answer(call, true), 'stopped');
    await refused(r.sim.hangUp(call), 'stopped');
    await refused(r.sim.setMuted(a, true), 'stopped');
  });

  it('empties the list after a good stop after delivering what was decided before it', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const call = r.sim.injectIncoming(a, '1003', true);
    await r.sim.answer(call, true);
    expect(await r.sim.stop()).toBeNull();
    expect(await r.sim.list()).toEqual([]);
    expect(await r.sim.calls()).toEqual([]);
    expect(r.events.some((e) => e.type === 'mode' && e.mode === 'private')).toBe(true);
    const ended = r.events.find((e) => e.type === 'call' && e.call.state === 'ended');
    expect(ended && ended.type === 'call' && ended.call.end?.kind).toBe('phoneStopped');
    r.clock.advance(60_000);
  });

  it('makes a new Accounts possible after a stop and refuses a second while one runs', async () => {
    const r = rig();
    await start(r, '1111');
    await refused(r.sim.createAccounts({ media: 'synthetic' }), 'invalidArgument');
    await r.sim.stop();
    await r.sim.createAccounts({ media: 'automatic' });
    await r.sim.add(acct('1111'));
    expect((await r.sim.list()).map(phoneIdOf)).toEqual(['1111@pbx.test']);
  });

  it('refuses every command with stopped before the Accounts is made', async () => {
    const r = rig();
    await refused(r.sim.add(acct('1')), 'stopped');
    expect(await r.sim.list()).toEqual([]);
  });

  it('never puts a password in an event or a call', async () => {
    const r = rig();
    await r.sim.createAccounts({ media: 'synthetic' });
    const a = await r.sim.add(acct('1111', 'pbx.test', 'hunter2'));
    r.clock.advance(300);
    await dialAnswered(r, a);
    expect(JSON.stringify(r.events)).not.toContain('hunter2');
  });
});

describe('what the native module can carry', () => {
  it('has only JSON values in every event, call and counter', async () => {
    const r = rig({ registrar: (account) => (account.user === '1113' ? { status: 403, reason: 'Forbidden' } : null) });
    const [a, b] = await start(r, '1111', '1112', '1113');
    const one = await dialAnswered(r, a);
    const two = await dialAnswered(r, b);
    r.sim.injectIncoming(a, 'Alice Moreau', false);
    await r.sim.merge([one, two]);
    await r.sim.sendDtmf(one, '1');
    r.sim.farHangUp(one);
    await r.sim.remove(b);
    const values = [r.events, await r.sim.calls(), await r.sim.list(), await r.sim.stats(two)];
    for (const value of values) expect(JSON.parse(JSON.stringify(value))).toEqual(value);
    expect(r.events.length).toBeGreaterThan(10);
  });

  it('gives a listener the events in order even when it sends a command from inside an event', async () => {
    const r = rig();
    const [a] = await start(r, '1111');
    const seen: string[] = [];
    r.sim.subscribe((e) => {
      seen.push(summary(e));
      if (e.type === 'incoming') void r.sim.answer(e.call.id, true);
    });
    r.sim.injectIncoming(a, '1003', true);
    expect(seen).toEqual(['incoming:1111:incoming', 'call:1111:active', 'mode:1111:private']);
  });

  it('stops delivering to a listener that unsubscribed', async () => {
    const r = rig();
    const seen: PhoneEvent[] = [];
    const off = r.sim.subscribe((e) => seen.push(e));
    await start(r, '1111');
    const count = seen.length;
    off();
    r.sim.injectIncoming('1111@pbx.test', '1003', true);
    expect(seen).toHaveLength(count);
  });
});

describe('the preview calls of PhoneModel.installPreviewTiles', () => {
  const people = ['Alice Moreau', 'Bohdan Kovalenko', 'Chen Wei', 'Dana Okafor'];

  async function preview(count: number) {
    const r = rig();
    await r.sim.createAccounts({ media: 'synthetic' });
    const calls = await r.sim.installPreviewCalls(count);
    const all = await infos(r);
    return { r, calls, rows: calls.map((id) => all[id]) };
  }

  it('shows the two calls state: two active incoming calls, both merged, with a picture', async () => {
    const { rows } = await preview(2);
    expect(rows.map((c) => [c.account, c.remote, c.direction, c.state, c.mode, c.hasVideo, c.isOnHold])).toEqual([
      ['1171@127.0.0.1', 'Alice Moreau', 'incoming', 'active', 'merged', true, false],
      ['1172@127.0.0.1', 'Bohdan Kovalenko', 'incoming', 'active', 'merged', true, false],
    ]);
  });

  it('shows the merged state: four calls, the third held with a picture and the fourth merged without one', async () => {
    const { rows } = await preview(4);
    expect(rows.map((c) => [c.account, c.remote, c.mode, c.hasVideo, c.isOnHold])).toEqual([
      ['1171@127.0.0.1', people[0], 'merged', true, false],
      ['1172@127.0.0.1', people[1], 'merged', true, false],
      ['1173@127.0.0.1', people[2], 'held', true, true],
      ['1174@127.0.0.1', people[3], 'merged', false, false],
    ]);
  });

  it('gives three calls with the third held', async () => {
    const { rows } = await preview(3);
    expect(rows.map((c) => c.mode)).toEqual(['merged', 'merged', 'held']);
  });

  it('answered the calls 20, 27, 34 and 41 seconds ago', async () => {
    const { r, calls } = await preview(4);
    const ages = [];
    for (const id of calls) ages.push((await r.sim.stats(id))?.durationMs);
    expect(ages).toEqual([20_000, 27_000, 34_000, 41_000]);
  });

  it('makes no call for a count outside 2 to 4', async () => {
    for (const count of [0, 1, 5]) {
      const { r, calls } = await preview(count);
      expect(calls).toEqual([]);
      expect(await r.sim.calls()).toEqual([]);
    }
  });

  it('reaches the same states by a script of commands: two calls, then a merge', async () => {
    const r = rig();
    const [a, b] = await start(r, '1171', '1172');
    const one = await dialAnswered(r, a, '1173');
    const two = await dialAnswered(r, b, '1174');
    expect([await modeOf(r, one), await modeOf(r, two)]).toEqual(['held', 'private']);
    await r.sim.merge([one, two]);
    expect([await modeOf(r, one), await modeOf(r, two)]).toEqual(['merged', 'merged']);
  });
});
