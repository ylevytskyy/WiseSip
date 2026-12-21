import type { PhoneEvent } from '../phoneEvent';
import { PhoneStatus, logLine } from '../phoneStatus';

const run = (events: PhoneEvent[], from: PhoneStatus = new PhoneStatus()): PhoneStatus => {
  const s = from.copy();
  for (const e of events) s.apply(e);
  return s;
};

describe('PhoneStatus', () => {
  it('registration', () => {
    expect(run([{ kind: 'registered', expires: 300 }]).registration).toEqual({ kind: 'registered', expires: 300 });
    expect(run([{ kind: 'registrationFailed', status: 403, reason: 'denied' }, { kind: 'stopped' }]).registration).toEqual({ kind: 'failed', reason: 'denied (403)' });
    expect(run([{ kind: 'registrationFailed', status: null, reason: 'timeout' }]).registration).toEqual({ kind: 'failed', reason: 'timeout' });
    expect(run([{ kind: 'registrationLost', reason: 'gone' }, { kind: 'stopped' }]).registration).toEqual({ kind: 'failed', reason: 'gone' });
    expect(run([{ kind: 'registered', expires: 60 }, { kind: 'stopped' }]).registration).toEqual({ kind: 'idle' });
  });

  it('outgoing call that is answered and hung up', () => {
    const s = run([{ kind: 'calling', target: '1002', video: true }]);
    expect(s.call).toEqual({ kind: 'dialing', target: '1002' });
    s.apply({ kind: 'ringing' });
    expect(s.call).toEqual({ kind: 'ringingOut' });
    s.apply({ kind: 'answered', video: true });
    expect(s.call).toEqual({ kind: 'active', video: true, held: false, remoteHeld: false });
    s.apply({ kind: 'held' });
    expect(s.call).toEqual({ kind: 'active', video: true, held: true, remoteHeld: false });
    s.apply({ kind: 'resumed' });
    s.apply({ kind: 'remoteHold' });
    expect(s.call).toEqual({ kind: 'active', video: true, held: false, remoteHeld: true });
    s.apply({ kind: 'remoteResume' });
    expect(s.call).toEqual({ kind: 'active', video: true, held: false, remoteHeld: false });
    s.apply({ kind: 'ended', reason: 'localHangUp', report: '10 s' });
    expect(s.call).toEqual({ kind: 'idle' });
    expect(s.lastEnded).toBe('Call ended: you hung up (10 s)');
  });

  it('end reasons', () => {
    const base = run([{ kind: 'answered', video: false }]);
    expect(run([{ kind: 'ended', reason: 'remoteHangUp', report: 'r' }], base).lastEnded).toBe('Call ended: the far end hung up (r)');
    expect(run([{ kind: 'ended', reason: 'other', report: 'r' }], base).lastEnded).toBe('Call ended: r');
  });

  it('declining an incoming call returns to idle', () => {
    const s = run([{ kind: 'registered', expires: 300 }, { kind: 'incoming', from: 'sip:1001@h', video: true }]);
    s.declined();
    expect(s.call).toEqual({ kind: 'idle' });
    expect(s.lastEnded).toBe('Declined the call from sip:1001@h');
    expect(s.registration).toEqual({ kind: 'registered', expires: 300 });
    // With no call ringing it changes nothing.
    const active = run([{ kind: 'incoming', from: 'a', video: false }, { kind: 'answered', video: false }]);
    const before = active.copy();
    active.declined();
    expect(active).toEqual(before);
  });

  it('incoming call', () => {
    const s = run([{ kind: 'incoming', from: 'sip:1001@h', video: true }]);
    expect(s.call).toEqual({ kind: 'incoming', from: 'sip:1001@h', video: true });
    s.apply({ kind: 'cancelled', from: 'sip:1001@h' });
    expect(s.call).toEqual({ kind: 'idle' });
    expect(s.lastEnded).toBe('Missed call from sip:1001@h');
  });

  it('failed call keeps reason', () => {
    const s = run([{ kind: 'calling', target: '9', video: false }, { kind: 'failed', status: 486, reason: 'busy' }]);
    expect(s.call).toEqual({ kind: 'idle' });
    expect(s.lastEnded).toBe('Call failed: busy (486)');
    expect(run([{ kind: 'failed', status: null, reason: 'no answer' }]).lastEnded).toBe('Call failed: no answer');
  });

  it('new call clears last ended', () => {
    const s = run([{ kind: 'failed', status: null, reason: 'x' }, { kind: 'calling', target: '1', video: false }]);
    expect(s.lastEnded).toBeNull();
  });

  it('events out of state are ignored', () => {
    expect(run([{ kind: 'held' }, { kind: 'remoteHold' }, { kind: 'ringing' }, { kind: 'resumed' }]).call).toEqual({ kind: 'idle' });
    expect(run([{ kind: 'holdFailed', status: 488 }]).call).toEqual({ kind: 'idle' });
  });

  it('log lines', () => {
    expect(logLine({ kind: 'registered', expires: 300 })).toBe('registered, expires in 300 s');
    expect(logLine({ kind: 'incoming', from: 'sip:a@b', video: true })).toBe('incoming call from sip:a@b (video)');
    expect(logLine({ kind: 'stopped' })).toBe('stopped');
  });
});
