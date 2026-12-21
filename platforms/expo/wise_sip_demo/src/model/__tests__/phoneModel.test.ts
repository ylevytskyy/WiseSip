import { ManualClock, SimulatedPhone } from '../../phone/simulated';
import { PhoneException, type WiseSipPhone } from '../../phone/types';
import { makeRig, type Rig } from '../testing/rig';

const lines = (log: { time: string; kind: string; text: string }[]) => log.map((e) => [e.time, e.kind, e.text]);

describe('registering the launch accounts', () => {
  it('lists each account as Offline, with the registering lines in the log, until the registrar answers', async () => {
    const { view } = await makeRig();
    const v = view();
    expect(v.isRegistered).toBe(false);
    expect(v.registration).toEqual({ kind: 'idle' });
    expect(v.accounts).toEqual([
      { id: '1001@127.0.0.1', label: '1001@127.0.0.1', user: '1001', domain: '127.0.0.1', port: 5070, transport: 'UDP', subtitle: '1001 · UDP', registration: { kind: 'idle' } },
      { id: '1003@127.0.0.1', label: '1003@127.0.0.1', user: '1003', domain: '127.0.0.1', port: 5070, transport: 'UDP', subtitle: '1003 · UDP', registration: { kind: 'idle' } },
    ]);
    expect(lines(v.log)).toEqual([
      ['07:05:13', 'info', 'WiseSipDemo started'],
      ['07:05:13', 'info', 'registering 1001@127.0.0.1:5070 over UDP'],
      ['07:05:13', 'info', 'registering 1003@127.0.0.1:5070 over UDP'],
    ]);
  });

  it('shows both accounts registered, online, once the registrar answers', async () => {
    const { view, advance } = await makeRig();
    await advance(300);
    const v = view();
    expect(v.isRegistered).toBe(true);
    expect(v.registration).toEqual({ kind: 'registered', expires: 3599 });
    expect(v.accounts.map((a) => [a.id, a.registration, a.registeredAt])).toEqual([
      ['1001@127.0.0.1', { kind: 'registered', expires: 3599 }, '07:05:13'],
      ['1003@127.0.0.1', { kind: 'registered', expires: 3599 }, '07:05:13'],
    ]);
    expect(lines(v.log).slice(3)).toEqual([
      ['07:05:13', 'registration', '1001: registered, expires in 3599 s'],
      ['07:05:13', 'registration', '1003: registered, expires in 3599 s'],
    ]);
    expect(v.dialer.fromAccountId).toBe('1001@127.0.0.1');
  });
});

const K1 = '1001@127.0.0.1';
const K3 = '1003@127.0.0.1';

/** Both accounts registered; the clock is 300 ms on. */
async function registered(): Promise<Rig> {
  const rig = await makeRig();
  await rig.advance(300);
  return rig;
}

/** 1001 dials 1003 with video, as the Video button does. */
async function dialVideo(rig: Rig, target = '1003') {
  rig.model.actions.setTarget(target);
  rig.model.actions.call(true);
  await rig.advance(0);
}

describe('a call made from the dialer', () => {
  it('shows dialing with a Cancel-only call row and the calling line once Video is pressed', async () => {
    const rig = await registered();
    await dialVideo(rig);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'dialing', target: '1003' });
    expect(v.call.peer).toBe('1003');
    expect(v.call.rows).toEqual([
      { id: K1, callId: K1 + '/1', accountLabel: K1, peer: '1003', direction: 'outgoing', phase: 'dialing', mode: 'idle', remoteHeld: false, video: true, actions: ['hangUp'] },
    ]);
    expect(v.call.focusId).toBe(K1);
    expect(v.call.canMerge).toBe(false);
    expect(v.dialer.canCall).toBe(false);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:13', 'call', '1001: calling 1003 (video)']]);
  });

  it('shows ringing out once the far end rings', async () => {
    const rig = await registered();
    await dialVideo(rig);
    await rig.advance(500);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'ringingOut' });
    expect(v.call.rows.map((r) => [r.phase, r.mode, r.actions])).toEqual([['ringingOut', 'idle', ['hangUp']]]);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:13', 'call', '1001: ringing at the far end']]);
  });

  it('shows an active private call with Hold and End once the far end answers, and its clock at 0', async () => {
    const rig = await registered();
    await dialVideo(rig);
    await rig.advance(2000);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'active', video: true, held: false, remoteHeld: false });
    expect(v.call.elapsedSeconds).toBe(0);
    expect(v.call.rows).toEqual([
      { id: K1, callId: K1 + '/1', accountLabel: K1, peer: '1003', direction: 'outgoing', phase: 'active', mode: 'private', remoteHeld: false, video: true, elapsedSeconds: 0, actions: ['hold', 'hangUp'] },
    ]);
    expect(v.call.syntheticCall).toBe(true);
    expect(v.stats).toBeUndefined();
    expect(lines(v.log).slice(-1)).toEqual([['07:05:15', 'call', '1001: call answered (video)']]);
  });

  it('counts the call clock in whole seconds from the answer', async () => {
    const rig = await registered();
    await dialVideo(rig);
    await rig.advance(2000 + 3999);
    expect(rig.view().call.elapsedSeconds).toBe(3);
    expect(rig.view().call.rows[0].elapsedSeconds).toBe(3);
  });
});

/** 1001 has dialed 1003 with video and been answered; the clock is at the answer. */
async function inCall(): Promise<Rig> {
  const rig = await registered();
  await dialVideo(rig);
  await rig.advance(2000);
  return rig;
}

describe('the statistics of a running call', () => {
  it('polls the phone every second: counters at once, rates from the second sample, and the far end'+"'"+'s picture once frames decode', async () => {
    const rig = await inCall();
    expect(rig.view().stats).toBeUndefined();
    expect(rig.view().call.hasRemotePicture).toBe(false);
    await rig.advance(1000);
    const first = rig.view();
    // 1 s at 50 audio and 15 video packets a second, 800 bytes a video packet.
    expect(first.stats).toEqual({
      rates: [],
      totalLossPercent: 0,
      counters: {
        audioRtpSent: 50, audioRtpReceived: 50, audioRtpLost: 0, videoRtpSent: 15, videoRtpReceived: 15, videoFramesEncoded: 15,
        videoFramesDecoded: 15, videoKeyframesSent: 1, videoPliSent: 0, videoPliReceived: 0, videoBytesSent: 12000,
      },
    });
    expect(first.call.hasRemotePicture).toBe(true);
    await rig.advance(1000);
    const second = rig.view();
    expect(second.stats?.rates).toEqual([
      { second: 2, videoKbitOut: 96, fpsOut: 15, fpsIn: 15, audioPacketsIn: 50, lossPercent: 0 },
    ]);
    expect(second.stats?.counters?.audioRtpReceived).toBe(100);
  });
});

describe('holding and resuming', () => {
  it('holds the call: status held, the row held with Resume and End, one hold line in the log', async () => {
    const rig = await inCall();
    rig.model.actions.toggleHold();
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'active', video: true, held: true, remoteHeld: false });
    expect(v.call.rows.map((r) => [r.mode, r.actions])).toEqual([['held', ['resume', 'hangUp']]]);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:15', 'hold', '1001: call on hold']]);
  });

  it('resumes the held call: private again with Hold and End, a resumed line in the log', async () => {
    const rig = await inCall();
    rig.model.actions.toggleHold();
    await rig.advance(0);
    rig.model.actions.toggleHold();
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'active', video: true, held: false, remoteHeld: false });
    expect(v.call.rows.map((r) => [r.mode, r.actions])).toEqual([['private', ['hold', 'hangUp']]]);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:15', 'hold', '1001: call resumed']]);
  });
});

describe('tones, mute and camera', () => {
  it('sends each keypad key of a running call as a tone, shows them in the dialer and logs each', async () => {
    const rig = await inCall();
    rig.model.actions.typeKey('5');
    rig.model.actions.typeKey('#');
    await rig.advance(0);
    const v = rig.view();
    expect(v.dialer.sentDigits).toBe('5#');
    expect(v.dialer.target).toBe('1003');
    expect(rig.sim.sentDigits(K1 + '/1')).toBe('5#');
    expect(lines(v.log).slice(-2)).toEqual([
      ['07:05:15', 'call', 'sent the tone 5'],
      ['07:05:15', 'call', 'sent the tone #'],
    ]);
  });

  it('types a key of an idle dialer onto the number line', async () => {
    const rig = await registered();
    rig.model.actions.typeKey('1');
    rig.model.actions.typeKey('0');
    await rig.advance(0);
    expect(rig.view().dialer.target).toBe('10');
    expect(rig.view().dialer.canCall).toBe(true);
  });

  it('mutes every phone and shows the muted call', async () => {
    const rig = await inCall();
    rig.model.actions.toggleMute();
    await rig.advance(0);
    expect(rig.view().call.muted).toBe(true);
    expect([rig.sim.isMuted(K1), rig.sim.isMuted(K3)]).toEqual([true, true]);
    rig.model.actions.toggleMute();
    await rig.advance(0);
    expect(rig.view().call.muted).toBe(false);
    expect(rig.sim.isMuted(K1)).toBe(false);
  });

  it('turns the camera of every phone off and shows it', async () => {
    const rig = await inCall();
    rig.model.actions.toggleCamera();
    await rig.advance(0);
    expect(rig.view().call.cameraEnabled).toBe(false);
    expect([rig.sim.isCameraEnabled(K1), rig.sim.isCameraEnabled(K3)]).toEqual([false, false]);
  });

  it('gives a phone made after the switch was set the switch as it is', async () => {
    const rig = await makeRig({ noSettle: true });
    rig.model.actions.toggleMute();
    await rig.advance(300);
    expect(rig.sim.isMuted(K1)).toBe(true);
  });
});

const FROM_1003 = 'sip:1003@172.20.0.2';

describe('ending a call', () => {
  it('hangs up the running call: idle again, the report in the log, the call in the recents with its length', async () => {
    const rig = await inCall();
    await rig.advance(3000);
    rig.model.actions.hangUp();
    await rig.advance(0);
    const v = rig.view();
    const report = 'ENDED reason=local-bye duration=3.0 rtp_sent=150 rtp_received=150 rtp_lost=0';
    expect(v.call.status).toEqual({ kind: 'idle' });
    expect(v.call.rows).toEqual([]);
    expect(v.call.focusId).toBeUndefined();
    expect(v.call.peer).toBeUndefined();
    expect(v.call.lastReport).toBe(report);
    expect(v.stats).toBeUndefined();
    expect(lines(v.log).slice(-1)).toEqual([['07:05:18', 'call', '1001: call ended (localHangUp): ' + report]]);
    expect(v.recents).toEqual({
      records: [{ id: 0, peer: '1003', direction: 'outgoing', video: true, time: '07:05:13', outcome: { kind: 'answered', seconds: 3 } }],
      missedCount: 0,
    });
    expect(v.dialer.canCall).toBe(true);
  });

  it('stops polling the phone for statistics once the call is over', async () => {
    const rig = await inCall();
    await rig.advance(2000);
    rig.model.actions.hangUp();
    await rig.advance(0);
    const spy = jest.spyOn(rig.sim, 'stats');
    await rig.advance(5000);
    expect(spy).not.toHaveBeenCalled();
  });

  it('cancels a call that still rings out: a cancelled record and no report', async () => {
    const rig = await registered();
    await dialVideo(rig);
    await rig.advance(500);
    rig.model.actions.hangUp();
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'idle' });
    expect(lines(v.log).slice(-1)).toEqual([['07:05:13', 'error', '1001: call failed: ' + 'cancelled']]);
    expect(v.recents.records.map((r) => [r.peer, r.outcome])).toEqual([['1003', { kind: 'cancelled' }]]);
    expect(v.call.lastReport).toBeUndefined();
  });
});

describe('a call that comes in', () => {
  async function ringing(rig: Rig, key = K1) {
    rig.sim.injectIncoming(key, FROM_1003, true);
    await rig.advance(0);
  }

  it('rings: an incoming status, a row with Answer and Decline, the incoming line', async () => {
    const rig = await registered();
    await ringing(rig);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'incoming', from: FROM_1003, video: true });
    expect(v.call.peer).toBe(FROM_1003);
    expect(v.call.rows).toEqual([
      { id: K1, callId: K1 + '/1', accountLabel: K1, peer: FROM_1003, direction: 'incoming', phase: 'incoming', mode: 'idle', remoteHeld: false, video: true, actions: ['answer', 'decline'] },
    ]);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:13', 'call', '1001: incoming call from sip:1003@172.20.0.2 (video)']]);
    expect(v.dialer.canCall).toBe(false);
  });

  it('declines the ringing call: idle again, a declined record, the declined line, nothing else from the phone', async () => {
    const rig = await registered();
    await ringing(rig);
    rig.model.actions.decline(K1);
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'idle' });
    expect(v.call.rows).toEqual([]);
    expect(lines(v.log).slice(-2)).toEqual([
      ['07:05:13', 'call', '1001: incoming call from sip:1003@172.20.0.2 (video)'],
      ['07:05:13', 'call', 'call declined on 1001@127.0.0.1'],
    ]);
    expect(v.recents).toEqual({
      records: [{ id: 0, peer: FROM_1003, direction: 'incoming', video: true, time: '07:05:13', outcome: { kind: 'declined' } }],
      missedCount: 0,
    });
  });

  it('answers with audio only: an active audio call, its row private with Hold and End', async () => {
    const rig = await registered();
    await ringing(rig);
    rig.model.actions.answer(K1, false);
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'active', video: false, held: false, remoteHeld: false });
    expect(v.call.rows).toEqual([
      { id: K1, callId: K1 + '/1', accountLabel: K1, peer: FROM_1003, direction: 'incoming', phase: 'active', mode: 'private', remoteHeld: false, video: false, elapsedSeconds: 0, actions: ['hold', 'hangUp'] },
    ]);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:13', 'call', '1001: call answered']]);
  });

  it('records a call the caller gave up on as missed, tells it with a toast that leaves after 4 seconds', async () => {
    const rig = await registered();
    await ringing(rig);
    const [call] = await rig.sim.calls();
    rig.sim.farHangUp(call.id);
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'idle' });
    expect(lines(v.log).slice(-1)).toEqual([['07:05:13', 'warning', '1001: call from sip:1003@172.20.0.2 cancelled']]);
    expect(v.recents).toEqual({
      records: [{ id: 0, peer: FROM_1003, direction: 'incoming', video: true, time: '07:05:13', outcome: { kind: 'missed' } }],
      missedCount: 1,
    });
    expect(v.toast).toEqual({ key: 'toastMissedCall', args: [], symbol: 'phone.arrow.down.left' });
    await rig.advance(3999);
    expect(rig.view().toast).toBeDefined();
    await rig.advance(1);
    expect(rig.view().toast).toBeUndefined();
  });
});

/** 1001 is in a call with 1003 (video), then 1003 calls 1005 (video) from the "Call from" choice and is answered. */
async function twoCalls(): Promise<Rig> {
  const rig = await inCall();
  rig.model.actions.setDialFrom(K3);
  rig.model.actions.setTarget('1005');
  rig.model.actions.call(true);
  await rig.advance(0);
  await rig.advance(2000);
  return rig;
}

describe('two accounts', () => {
  it('calls from the account chosen in "Call from"', async () => {
    const rig = await registered();
    expect(rig.view().dialer.fromAccountId).toBe(K1);
    rig.model.actions.setDialFrom(K3);
    rig.model.actions.setTarget('1005');
    rig.model.actions.call(true);
    await rig.advance(0);
    const v = rig.view();
    expect(v.dialer.fromAccountId).toBe(K3);
    expect(v.call.rows.map((r) => [r.id, r.accountLabel, r.peer, r.phase])).toEqual([[K3, K3, '1005', 'dialing']]);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:13', 'call', '1003: calling 1005 (video)']]);
  });

  it('answering a second call gives it the focus and holds the first; both video calls get a tile once they show pictures', async () => {
    const rig = await twoCalls();
    const v = rig.view();
    expect(v.call.rows.map((r) => [r.id, r.mode, r.actions])).toEqual([
      [K1, 'held', ['resume', 'hangUp']],
      [K3, 'private', ['hold', 'hangUp']],
    ]);
    expect(v.call.focusId).toBe(K3);
    expect(v.call.peer).toBe('1005');
    expect(v.call.canMerge).toBe(true);
    expect(v.call.tiles).toEqual([{ id: K1, hasPicture: false }, { id: K3, hasPicture: false }]);
    await rig.advance(1000);
    expect(rig.view().call.tiles).toEqual([{ id: K1, hasPicture: true }, { id: K3, hasPicture: true }]);
  });

  it('merges the two calls: both merged with Split and End, nothing left to merge, the first call resumed in the log', async () => {
    const rig = await twoCalls();
    rig.model.actions.merge();
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.rows.map((r) => [r.id, r.mode, r.actions])).toEqual([
      [K1, 'merged', ['split', 'hangUp']],
      [K3, 'merged', ['split', 'hangUp']],
    ]);
    expect(v.call.canMerge).toBe(false);
    expect(v.call.focusId).toBe(K1);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:17', 'hold', '1001: call resumed']]);
  });

  it('splits a call out of the conference: it is private and the other one is held', async () => {
    const rig = await twoCalls();
    rig.model.actions.merge();
    await rig.advance(0);
    rig.model.actions.split(K1);
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.rows.map((r) => [r.id, r.mode, r.actions])).toEqual([
      [K1, 'private', ['hold', 'hangUp']],
      [K3, 'held', ['resume', 'hangUp']],
    ]);
    expect(v.call.focusId).toBe(K1);
    expect(v.call.canMerge).toBe(true);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:17', 'hold', '1003: call on hold']]);
  });

  it('tells that a call in a conference cannot be held: an error line and a toast with the reason', async () => {
    const rig = await twoCalls();
    rig.model.actions.merge();
    await rig.advance(0);
    rig.model.actions.toggleHold();
    await rig.advance(0);
    const v = rig.view();
    expect(lines(v.log).slice(-1)).toEqual([['07:05:17', 'error', 'hold refused on 1001@127.0.0.1: merged']]);
    expect(v.toast).toEqual({ key: 'toastHoldRefused', args: ['merged'], symbol: 'exclamationmark.triangle.fill' });
  });

  it('shows a call that comes in on the other account while one runs, and keeps the running call in focus', async () => {
    const rig = await inCall();
    rig.sim.injectIncoming(K3, FROM_1003, false);
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.rows.map((r) => [r.id, r.phase, r.mode, r.actions])).toEqual([
      [K1, 'active', 'private', ['hold', 'hangUp']],
      [K3, 'incoming', 'idle', ['answer', 'decline']],
    ]);
    expect(v.call.focusId).toBe(K1);
    expect(v.call.status).toEqual({ kind: 'active', video: true, held: false, remoteHeld: false });
    expect(v.call.canMerge).toBe(false);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:15', 'call', '1003: incoming call from sip:1003@172.20.0.2']]);
  });

  it('declines the second call without touching the running one', async () => {
    const rig = await inCall();
    rig.sim.injectIncoming(K3, FROM_1003, false);
    await rig.advance(0);
    rig.model.actions.decline(K3);
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.rows.map((r) => [r.id, r.phase, r.mode])).toEqual([[K1, 'active', 'private']]);
    expect(v.recents.records.map((r) => [r.peer, r.outcome])).toEqual([[FROM_1003, { kind: 'declined' }]]);
  });
});

describe('what the far end does', () => {
  it('shows that the far end holds the call, and that it resumed', async () => {
    const rig = await inCall();
    rig.sim.setRemoteHold(K1 + '/1', true);
    await rig.advance(0);
    let v = rig.view();
    expect(v.call.status).toEqual({ kind: 'active', video: true, held: false, remoteHeld: true });
    expect(v.call.rows[0].remoteHeld).toBe(true);
    expect(lines(v.log).slice(-1)).toEqual([['07:05:15', 'hold', '1001: the far end holds the call']]);
    rig.sim.setRemoteHold(K1 + '/1', false);
    await rig.advance(0);
    v = rig.view();
    expect(v.call.status).toEqual({ kind: 'active', video: true, held: false, remoteHeld: false });
    expect(lines(v.log).slice(-1)).toEqual([['07:05:15', 'hold', '1001: the far end resumed the call']]);
  });

  it('records a call the far end hung up as answered, with the far end as the reason', async () => {
    const rig = await inCall();
    await rig.advance(2000);
    rig.sim.farHangUp(K1 + '/1');
    await rig.advance(0);
    const v = rig.view();
    const report = 'ENDED reason=remote-bye duration=2.0 rtp_sent=100 rtp_received=100 rtp_lost=0';
    expect(lines(v.log).slice(-1)).toEqual([['07:05:17', 'call', '1001: call ended (remoteHangUp): ' + report]]);
    expect(v.recents.records.map((r) => r.outcome)).toEqual([{ kind: 'answered', seconds: 2 }]);
    expect(v.call.lastReport).toBe(report);
  });

  it('shows a refused call as failed, with the status, in the log and the recents', async () => {
    const rig = await makeRig({ sim: { farEnd: () => ({ end: 'busy' }) } });
    await rig.advance(300);
    await dialVideo(rig);
    await rig.advance(500);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'idle' });
    expect(lines(v.log).slice(-1)).toEqual([['07:05:13', 'error', '1001: call failed: Busy Here (486)']]);
    expect(v.recents.records.map((r) => [r.peer, r.outcome])).toEqual([['1003', { kind: 'failed', why: 'Busy Here (486)' }]]);
  });

  it('shows a refused registration as failed, with the reason and status', async () => {
    const rig = await makeRig({ sim: { registrar: () => ({ status: 403, reason: 'Forbidden' }) } });
    await rig.advance(300);
    const v = rig.view();
    expect(v.isRegistered).toBe(false);
    expect(v.registration).toEqual({ kind: 'failed', reason: 'Forbidden (403)' });
    expect(v.accounts.map((a) => a.registration)).toEqual([{ kind: 'failed', reason: 'Forbidden (403)' }, { kind: 'failed', reason: 'Forbidden (403)' }]);
    expect(lines(v.log).slice(3)).toEqual([
      ['07:05:13', 'error', '1001: registration failed: Forbidden (403)'],
      ['07:05:13', 'error', '1003: registration failed: Forbidden (403)'],
    ]);
  });
});

describe('the camera and microphone', () => {
  it('tells a refused microphone and camera in the log and a toast, and calls on without them', async () => {
    const rig = await makeRig({ synthetic: false, model: { requestAccess: async () => false } });
    await rig.advance(300);
    await dialVideo(rig);
    const v = rig.view();
    expect(lines(v.log).slice(-3)).toEqual([
      ['07:05:13', 'warning', 'microphone access denied: sending silence for this call'],
      ['07:05:13', 'warning', 'camera access denied: sending no picture for this call'],
      ['07:05:13', 'call', '1001: calling 1003 (video)'],
    ]);
    expect(v.toast).toEqual({ key: 'toastNoCameraAccess', args: [], symbol: 'video.slash.fill' });
    expect(v.call.syntheticCall).toBe(false);
  });
});

describe('switching accounts off', () => {
  it('unregisters every account: the list empties, the lines are logged, the phone is stopped', async () => {
    const rig = await registered();
    rig.model.unregister();
    await rig.advance(0);
    const v = rig.view();
    expect(v.accounts).toEqual([]);
    expect(v.isRegistered).toBe(false);
    expect(v.registration).toEqual({ kind: 'idle' });
    expect(lines(v.log).slice(-2)).toEqual([
      ['07:05:13', 'info', 'unregistering 1001@127.0.0.1'],
      ['07:05:13', 'info', 'unregistering 1003@127.0.0.1'],
    ]);
    await expect(rig.sim.add({ user: 'x', password: '', domain: 'd', port: 5060, transport: 'udp', outboundProxy: null })).rejects.toMatchObject({ error: 'stopped' });
  });

  it('keeps an account that has a call, and says so in a toast', async () => {
    const rig = await inCall();
    rig.model.unregister();
    await rig.advance(0);
    const v = rig.view();
    expect(v.accounts.map((a) => a.id)).toEqual([K1]);
    expect(v.call.status.kind).toBe('active');
    expect(v.toast).toEqual({ key: 'accountEditorRegisterBusy', args: [], symbol: 'phone.fill' });
  });

  it('tells when the phone cannot be started: an error line each, a toast, a failed registration', async () => {
    const failing = Object.create(new SimulatedPhone({ clock: new ManualClock() })) as WiseSipPhone;
    failing.createAccounts = async () => {
      throw new PhoneException('abiMismatch');
    };
    const rig = await makeRig({ model: { phone: failing } });
    const v = rig.view();
    expect(lines(v.log).slice(1)).toEqual([
      ['07:05:13', 'error', 'could not start the phone of 1001@127.0.0.1: abiMismatch'],
      ['07:05:13', 'error', 'could not start the phone of 1003@127.0.0.1: abiMismatch'],
    ]);
    expect(v.toast).toEqual({ key: 'toastCouldNotStartPhone', args: [], symbol: 'exclamationmark.triangle.fill' });
    expect(v.registration).toEqual({ kind: 'failed', reason: 'could not start the phone' });
    expect(v.accounts).toEqual([]);
  });
});

describe('the dialer', () => {
  it('removes the last digit of the number line', async () => {
    const rig = await registered();
    rig.model.actions.setTarget('1003');
    rig.model.actions.backspace();
    await rig.advance(0);
    expect(rig.view().dialer.target).toBe('100');
  });

  it('does not call a blank number', async () => {
    const rig = await registered();
    rig.model.actions.setTarget('  ');
    rig.model.actions.call(true);
    await rig.advance(0);
    expect(rig.view().call.status).toEqual({ kind: 'idle' });
    expect(rig.view().dialer.canCall).toBe(false);
  });

  it('calls the far end of an earlier outgoing call again, with the same media', async () => {
    const rig = await inCall();
    rig.model.actions.hangUp();
    await rig.advance(0);
    rig.model.actions.setTarget('');
    rig.model.actions.redial(0);
    await rig.advance(0);
    const v = rig.view();
    expect(v.dialer.target).toBe('1003');
    expect(v.call.status).toEqual({ kind: 'dialing', target: '1003' });
    expect(v.call.rows[0].video).toBe(true);
  });

  it('calls back the user of an earlier incoming call', async () => {
    const rig = await registered();
    rig.sim.injectIncoming(K1, FROM_1003, false);
    await rig.advance(0);
    rig.model.actions.decline(K1);
    await rig.advance(0);
    rig.model.actions.redial(0);
    await rig.advance(0);
    const v = rig.view();
    expect(v.dialer.target).toBe('1003');
    expect(v.call.status).toEqual({ kind: 'dialing', target: '1003' });
    expect(v.call.rows[0].video).toBe(false);
  });

  it('makes the phone with the test pattern and tone when launched with --synthetic, with the camera and microphone otherwise', async () => {
    const spy = jest.spyOn(SimulatedPhone.prototype, 'createAccounts');
    try {
      await makeRig();
      await makeRig({ synthetic: false });
      expect(spy.mock.calls).toEqual([[{ media: 'synthetic' }], [{ media: 'automatic' }]]);
    } finally {
      spy.mockRestore();
    }
  });

  it('gives the microphone tone of the launch (tone-hz) to the phone, and none when it was not given', async () => {
    const spy = jest.spyOn(SimulatedPhone.prototype, 'createAccounts');
    try {
      await makeRig({ synthetic: false, extraArgs: ['--tone-hz', '1000'] });
      await makeRig({ synthetic: false });
      expect(spy.mock.calls).toEqual([[{ media: 'automatic', microphoneToneHz: 1000 }], [{ media: 'automatic' }]]);
      expect('microphoneToneHz' in (spy.mock.calls[1][0] as object)).toBe(false);
    } finally {
      spy.mockRestore();
    }
  });

  it('refuses the source switch once the accounts are made: the media source is theirs', async () => {
    const rig = await registered();
    expect(rig.view().dialer).toMatchObject({ syntheticSource: true, canChangeSource: false });
    rig.model.actions.setSyntheticSource(false);
    expect(rig.view().dialer.syntheticSource).toBe(true);
  });

  it('hides and shows the sidebar and the inspector', async () => {
    const rig = await registered();
    rig.model.actions.toggleSidebar();
    rig.model.actions.toggleInspector();
    expect(rig.view().window).toEqual({ showSidebar: false, showInspector: false });
    rig.model.actions.toggleSidebar();
    expect(rig.view().window).toEqual({ showSidebar: true, showInspector: false });
  });
});

describe('the launch flags', () => {
  it('answers a call that comes in by itself with --auto-answer, with video', async () => {
    const rig = await makeRig({ extraArgs: ['--auto-answer'] });
    await rig.advance(300);
    rig.sim.injectIncoming(K1, FROM_1003, true);
    await rig.advance(0);
    const v = rig.view();
    expect(v.call.status).toEqual({ kind: 'active', video: true, held: false, remoteHeld: false });
    expect(lines(v.log).slice(-2)).toEqual([
      ['07:05:13', 'call', '1001: incoming call from sip:1003@172.20.0.2 (video)'],
      ['07:05:13', 'call', '1001: call answered (video)'],
    ]);
  });

  it('calls the --auto-call target 2 seconds after the dialer account registers', async () => {
    const rig = await makeRig({ extraArgs: ['--auto-call', '1003'] });
    await rig.advance(300);
    expect(rig.view().dialer.target).toBe('1003');
    await rig.advance(1999);
    expect(rig.view().call.status).toEqual({ kind: 'idle' });
    await rig.advance(1);
    expect(rig.view().call.status).toEqual({ kind: 'dialing', target: '1003' });
    expect(lines(rig.view().log).slice(-1)).toEqual([['07:05:15', 'call', '1001: calling 1003 (video)']]);
  });
});

describe('shutting the model down (a JavaScript reload or an unmount)', () => {
  it('stops the phone, so no account stays registered and the phone takes a new Accounts', async () => {
    const { model, sim, advance } = await registered();
    await expect(sim.list()).resolves.toHaveLength(2);
    await model.shutdown();
    await expect(sim.list()).resolves.toEqual([]);
    await advance(5000);
    await expect(sim.createAccounts({ media: 'synthetic' })).resolves.toBeUndefined();
  });

  it('is harmless to ask twice', async () => {
    const { model } = await registered();
    await model.shutdown();
    await expect(model.shutdown()).resolves.toBeUndefined();
  });
});
