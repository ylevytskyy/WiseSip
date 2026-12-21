import { createConferenceTrace } from '../conferenceTrace';
import type { CallInfo, CallState, Mode, PhoneEvent } from '../../phone/types';

const userOf = (account: string) => account.split('@')[0];

function info(account: string, state: CallState): CallInfo {
  return {
    id: `${account}/1`, account, direction: 'incoming', remote: 'far', sipCallId: 'sip', state,
    end: state === 'ended' ? { kind: 'remoteHangup', sipStatus: null, reason: '', report: '' } : null,
    hasVideo: false, isOnHold: false, isRemoteOnHold: false, mode: 'idle',
  };
}
const callEvent = (account: string, state: CallState): PhoneEvent => ({ type: 'call', account, call: info(account, state) });
const modeEvent = (account: string, mode: Mode): PhoneEvent => ({ type: 'mode', account, call: `${account}/1`, mode });

/** A trace on a clock the test moves; timers run when the clock passes them. */
function rig() {
  let now = 1000;
  const timers: { at: number; fn: () => void }[] = [];
  const lines: string[] = [];
  const trace = createConferenceTrace({
    userOf,
    now: () => now,
    schedule: (fn, ms) => timers.push({ at: now + ms, fn }),
    emit: (line) => lines.push(line),
  });
  const advance = (ms: number) => {
    const to = now + ms;
    for (;;) {
      const next = timers.filter((t) => t.at <= to).sort((a, b) => a.at - b.at)[0];
      if (!next) break;
      timers.splice(timers.indexOf(next), 1);
      now = next.at;
      next.fn();
    }
    now = to;
  };
  return { trace, lines, advance, set: (t: number) => { now = t; } };
}

describe('conference trace', () => {
  it('says registered with the user and the time', () => {
    const r = rig();
    r.trace.onEvent({ type: 'registration', account: '1151@pbx', registration: { kind: 'registered', expires: 60 } });
    expect(r.lines).toEqual(['CONFERENCE 1000 registered 1151']);
  });

  it('says registration failed with the reason, for a failure and for a loss', () => {
    const r = rig();
    r.trace.onEvent({ type: 'registration', account: '1151@pbx', registration: { kind: 'failed', status: 403, reason: 'Forbidden' } });
    r.trace.onEvent({ type: 'registration', account: '1152@pbx', registration: { kind: 'lost', reason: 'timeout' } });
    expect(r.lines).toEqual(['CONFERENCE 1000 registration failed 1151 Forbidden', 'CONFERENCE 1000 registration failed 1152 timeout']);
  });

  it('ignores registering and stopped', () => {
    const r = rig();
    r.trace.onEvent({ type: 'registration', account: '1151@pbx', registration: { kind: 'registering' } });
    r.trace.onEvent({ type: 'registration', account: '1151@pbx', registration: { kind: 'stopped' } });
    expect(r.lines).toEqual([]);
  });

  it('says call active once per call and ended when it ends', () => {
    const r = rig();
    r.trace.onEvent({ type: 'incoming', account: '1151@pbx', call: info('1151@pbx', 'incoming') });
    r.trace.onEvent(callEvent('1151@pbx', 'active'));
    r.trace.onEvent(callEvent('1151@pbx', 'active'));
    r.trace.onEvent(callEvent('1151@pbx', 'ended'));
    expect(r.lines).toEqual(['CONFERENCE 1000 call 1151 active', 'CONFERENCE 1000 call 1151 ended']);
  });

  it('prints a mode line after the call line it waited for, with the time it was seen', () => {
    const r = rig();
    r.set(2000);
    r.trace.onEvent(modeEvent('1151@pbx', 'held'));
    r.set(2100);
    r.trace.onEvent(callEvent('1152@pbx', 'active'));
    expect(r.lines).toEqual(['CONFERENCE 2100 call 1152 active', 'CONFERENCE 2000 leg 1151 held']);
  });

  it('prints a mode line after 250 ms when no call event comes', () => {
    const r = rig();
    r.trace.onEvent(modeEvent('1151@pbx', 'private'));
    r.advance(249);
    expect(r.lines).toEqual([]);
    r.advance(1);
    expect(r.lines).toEqual(['CONFERENCE 1000 leg 1151 private']);
  });

  it('says merged once, when the first leg goes to merged', () => {
    const r = rig();
    r.trace.onEvent(modeEvent('1151@pbx', 'merged'));
    r.trace.onEvent(modeEvent('1152@pbx', 'merged'));
    r.advance(300);
    expect(r.lines.filter((l) => l === 'CONFERENCE 1000 merged')).toEqual(['CONFERENCE 1000 merged']);
    expect(r.lines).toContain('CONFERENCE 1000 leg 1152 merged');
  });

  it('says split for a leg that goes from merged to private, not for one that goes held to private', () => {
    const r = rig();
    r.trace.onEvent(modeEvent('1151@pbx', 'held'));
    r.trace.onEvent(modeEvent('1152@pbx', 'private'));
    r.trace.onEvent(modeEvent('1151@pbx', 'merged'));
    r.trace.onEvent(modeEvent('1152@pbx', 'merged'));
    r.trace.onEvent(modeEvent('1152@pbx', 'private'));
    r.advance(300);
    expect(r.lines.filter((l) => l.includes(' split '))).toEqual(['CONFERENCE 1000 split 1152']);
  });

  it('says merged again after a split left no merged leg', () => {
    const r = rig();
    r.trace.onEvent(modeEvent('1151@pbx', 'merged'));
    r.trace.onEvent(modeEvent('1151@pbx', 'private'));
    r.trace.onEvent(modeEvent('1151@pbx', 'merged'));
    expect(r.lines.filter((l) => l === 'CONFERENCE 1000 merged')).toHaveLength(2);
  });

  it('says hanging-up once', () => {
    const r = rig();
    r.trace.hangingUp();
    r.trace.hangingUp();
    expect(r.lines).toEqual(['CONFERENCE 1000 hanging-up']);
  });
});
