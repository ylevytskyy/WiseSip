import { CallHistory, logKind } from '../callHistory';

const t0 = new Date(1_000_000 * 1000);
const at = (seconds: number) => new Date(t0.getTime() + seconds * 1000);

describe('CallHistory', () => {
  it('an answered outgoing call is recorded with its duration', () => {
    const h = new CallHistory();
    h.apply({ kind: 'calling', target: '1003', video: true }, t0);
    expect(h.current?.peer).toBe('1003');
    expect(h.current?.answeredAt).toBeNull();
    h.apply({ kind: 'ringing' }, at(1));
    h.apply({ kind: 'answered', video: true }, at(2));
    expect(h.current?.answeredAt).toEqual(at(2));
    h.apply({ kind: 'ended', reason: 'remoteHangUp', report: 'r' }, at(12));
    expect(h.current).toBeNull();
    expect(h.records.length).toBe(1);
    const r = h.records[0];
    expect(r.peer).toBe('1003');
    expect(r.direction).toBe('outgoing');
    expect(r.video).toBe(true);
    expect(r.startedAt).toEqual(t0);
    expect(r.outcome).toEqual({ kind: 'answered', duration: 10 });
  });

  it('the answer decides whether the call has video', () => {
    const h = new CallHistory();
    h.apply({ kind: 'incoming', from: 'sip:1001@h', video: true }, t0);
    h.apply({ kind: 'answered', video: false }, at(1));
    h.apply({ kind: 'ended', reason: 'localHangUp', report: '' }, at(2));
    expect(h.records[0].video).toBe(false);
    expect(h.records[0].direction).toBe('incoming');
  });

  it('a caller that gives up is a missed call', () => {
    const h = new CallHistory();
    h.apply({ kind: 'incoming', from: 'sip:1001@h', video: false }, t0);
    h.apply({ kind: 'cancelled', from: 'sip:1001@h' }, at(3));
    expect(h.records[0].outcome).toEqual({ kind: 'missed' });
    expect(h.missedCount).toBe(1);
  });

  it('declining is recorded', () => {
    const h = new CallHistory();
    h.apply({ kind: 'incoming', from: 'sip:1001@h', video: true }, t0);
    h.declined();
    expect(h.current).toBeNull();
    expect(h.records[0].outcome).toEqual({ kind: 'declined' });
  });

  it('an outgoing call that fails keeps its reason', () => {
    const h = new CallHistory();
    h.apply({ kind: 'calling', target: '1009', video: false }, t0);
    h.apply({ kind: 'failed', status: 404, reason: 'Not Found' }, at(1));
    expect(h.records[0].outcome).toEqual({ kind: 'failed', reason: 'Not Found (404)' });
  });

  it('an outgoing call we gave up is cancelled, not failed', () => {
    const h = new CallHistory();
    h.apply({ kind: 'calling', target: '1003', video: true }, t0);
    h.hangUpRequested();
    h.apply({ kind: 'failed', status: null, reason: 'cancelled' }, at(1));
    expect(h.records[0].outcome).toEqual({ kind: 'cancelled' });
  });

  it('a hang up of an answered call is not a cancel', () => {
    const h = new CallHistory();
    h.apply({ kind: 'calling', target: '1003', video: true }, t0);
    h.apply({ kind: 'answered', video: true }, at(1));
    h.hangUpRequested();
    h.apply({ kind: 'ended', reason: 'localHangUp', report: '' }, at(5));
    expect(h.records[0].outcome).toEqual({ kind: 'answered', duration: 4 });
  });

  it('stopping the phone closes the call', () => {
    const h = new CallHistory();
    h.apply({ kind: 'calling', target: '1003', video: true }, t0);
    h.apply({ kind: 'answered', video: true }, at(1));
    h.apply({ kind: 'stopped' }, at(4));
    expect(h.current).toBeNull();
    expect(h.records[0].outcome).toEqual({ kind: 'answered', duration: 3 });
  });

  it('the newest record is first and ids are unique', () => {
    const h = new CallHistory();
    for (let i = 0; i < 3; i++) {
      h.apply({ kind: 'calling', target: `10${i}`, video: false }, t0);
      h.apply({ kind: 'failed', status: 486, reason: 'Busy Here' }, t0);
    }
    expect(h.records.map((r) => r.peer)).toEqual(['102', '101', '100']);
    expect(new Set(h.records.map((r) => r.id)).size).toBe(3);
  });

  it('events have a log kind', () => {
    expect(logKind({ kind: 'registered', expires: 60 })).toBe('registration');
    expect(logKind({ kind: 'registrationFailed', status: 403, reason: 'x' })).toBe('error');
    expect(logKind({ kind: 'answered', video: true })).toBe('call');
    expect(logKind({ kind: 'held' })).toBe('hold');
    expect(logKind({ kind: 'holdFailed', status: 491 })).toBe('error');
    expect(logKind({ kind: 'cancelled', from: 'x' })).toBe('warning');
  });

  it('records of several accounts merge with unique ids, newest first', () => {
    const a = new CallHistory();
    const b = new CallHistory();
    a.apply({ kind: 'calling', target: '1173', video: false }, t0);
    a.apply({ kind: 'answered', video: false }, at(1));
    a.apply({ kind: 'ended', reason: 'remoteHangUp', report: '' }, at(5));
    b.apply({ kind: 'incoming', from: 'sip:1174@h', video: false }, at(2));
    b.apply({ kind: 'cancelled', from: 'sip:1174@h' }, at(3));
    expect(a.records[0].id).toBe(b.records[0].id);

    const all = new CallHistory();
    all.merge(b.records);
    all.merge(a.records);
    expect(all.records.map((r) => r.peer)).toEqual(['1173', 'sip:1174@h']);
    expect(new Set(all.records.map((r) => r.id)).size).toBe(2);
    expect(all.records[0].outcome).toEqual({ kind: 'answered', duration: 4 });
    expect(all.records[1].outcome).toEqual({ kind: 'missed' });
    expect(all.missedCount).toBe(1);

    // A later merge keeps the ids given before.
    const before = all.records.map((r) => r.id);
    all.merge(a.records);
    expect(all.records.length).toBe(3);
    expect(all.records.slice(1).map((r) => r.id)).toEqual(before);
    expect(new Set(all.records.map((r) => r.id)).size).toBe(3);
  });

  // Not a Swift case: the 50-record cap and clear().
  it('keeps at most 50 records and clear empties them', () => {
    const h = new CallHistory();
    for (let i = 0; i < 55; i++) {
      h.apply({ kind: 'calling', target: String(i), video: false }, t0);
      h.apply({ kind: 'failed', status: 486, reason: 'Busy' }, t0);
    }
    expect(h.records.length).toBe(50);
    expect(h.records[0].peer).toBe('54');
    h.clear();
    expect(h.records).toEqual([]);
  });
});
