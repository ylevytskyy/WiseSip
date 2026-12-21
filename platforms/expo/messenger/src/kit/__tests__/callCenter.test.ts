// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/CallCenterTests.swift (case names kept), plus the
// cases marked new.
import type { AppEvent, CallHandleID, CallPhase } from '../appEvent';
import { CallCenter, CallCenterError } from '../callCenter';
import { MemoryChatStore } from '../memoryStore';
import { type CallRecord, type ChatStore, callDirection } from '../models';
import { FakeCalls } from './fakes/fakeCalls';

interface Rig {
  calls: FakeCalls;
  store: ChatStore;
  clock: { now: number; advance(seconds: number): void };
  center: CallCenter;
}

function rig(): Rig {
  const calls = new FakeCalls();
  const store = new MemoryChatStore();
  const clock = {
    now: 1_000_000_000,
    advance(seconds: number) {
      this.now += seconds * 1000;
    },
  };
  return { calls, store, clock, center: new CallCenter(calls, store, () => clock.now) };
}

const incoming = (user: string, call: CallHandleID): AppEvent => ({ type: 'incoming', user, call });
const changed = (user: string, call: CallHandleID, phase: CallPhase): AppEvent => ({
  type: 'callChanged',
  user,
  call,
  phase,
});
const ringing: CallPhase = { kind: 'ringing' };
const connecting: CallPhase = { kind: 'connecting' };
const active: CallPhase = { kind: 'active' };
const ended = (answered: boolean): CallPhase => ({ kind: 'ended', answered });

const records = (store: ChatStore): CallRecord[] => store.calls();

function find(store: ChatStore, peer: string): CallRecord {
  const record = records(store).find((r) => r.peer === peer);
  if (!record) throw new Error(`no record of ${peer}`);
  return record;
}

const id: CallHandleID = 'c1';

describe('CallCenter', () => {
  // 1
  it('anOutgoingVideoCallThatIsActiveFor65SecondsIsOneOutgoingVideoRecordOf65Seconds', async () => {
    const { calls, store, clock, center } = rig();
    calls.nextID = id;
    await center.call('1212', '1211', true);
    center.handle(changed('1211', id, connecting));
    center.handle(changed('1211', id, ringing));
    clock.advance(5);
    center.handle(changed('1211', id, active));
    clock.advance(65);
    center.handle(changed('1211', id, ended(true)));
    center.handle(changed('1211', id, ended(true)));
    const all = records(store);
    expect(all).toHaveLength(1);
    const record = all[0];
    expect(callDirection(record)).toBe('outgoing');
    expect(record.video).toBe(true);
    expect(record.duration).toBe(65);
    expect(record.accountUser).toBe('1211');
    expect(record.peer).toBe('1212');
  });

  it('anIncomingCallThatEndsUnansweredIsMissedAndAnAnsweredOneIsIncomingWithItsDuration', () => {
    const { calls, store, clock, center } = rig();
    const missed = 'm';
    const taken = 't';
    calls.peers = { [missed]: '1213', [taken]: '1214' };
    calls.videos = new Set([missed]);
    center.handle(incoming('1211', missed));
    clock.advance(8);
    center.handle(changed('1211', missed, ended(false)));
    center.handle(incoming('1211', taken));
    clock.advance(2);
    center.handle(changed('1211', taken, active));
    clock.advance(30);
    center.handle(changed('1211', taken, ended(true)));
    expect(records(store)).toHaveLength(2);
    const first = find(store, '1213');
    const second = find(store, '1214');
    expect(callDirection(first)).toBe('missed');
    expect(first.video).toBe(true);
    expect(second.video).toBe(false);
    expect(first.duration).toBe(0);
    expect(callDirection(second)).toBe('incoming');
    expect(second.duration).toBe(30);
  });

  it('anOutgoingCallThatNobodyAnswersIsAnOutgoingRecordOfNoSeconds', async () => {
    const { calls, store, clock, center } = rig();
    calls.nextID = id;
    await center.call('1212', '1211', false);
    clock.advance(20);
    center.handle(changed('1211', id, ended(false)));
    const record = records(store)[0];
    expect(callDirection(record)).toBe('outgoing');
    expect(record.video).toBe(false);
    expect(record.duration).toBe(0);
  });

  // 2
  it('callBackDialsTheSamePeerFromTheSameAccountWithTheSameKind', async () => {
    const { calls, store, center } = rig();
    const video = store.addCall({
      accountUser: '1211',
      peer: '1212',
      direction: 'missed',
      video: true,
      start: 0,
      duration: 0,
    });
    const voice = store.addCall({
      accountUser: '1213',
      peer: '1214',
      direction: 'incoming',
      video: false,
      start: 0,
      duration: 9,
    });
    calls.nextID = id;
    await center.callBack(video);
    center.handle(changed('1211', id, ended(false)));
    await center.callBack(voice);
    expect(calls.dialed).toEqual([
      { user: '1211', peer: '1212', video: true },
      { user: '1213', peer: '1214', video: false },
    ]);
  });

  // 3
  it('anIncomingCallRingsThenIsActiveAfterAnswerAndBothClearWhenItEnds', async () => {
    const { calls, center } = rig();
    calls.peers[id] = '1213';
    expect(center.ringing).toBeNull();
    expect(center.active).toBeNull();
    center.handle(incoming('1211', id));
    expect(center.ringing).toBe(id);
    expect(center.active).toBeNull();
    await center.answer(id, true);
    expect(calls.answered).toEqual([id]);
    expect(calls.answeredWithVideo).toEqual([true]);
    expect(center.active).toBe(id);
    expect(center.ringing).toBeNull();
    center.handle(changed('1211', id, ended(true)));
    expect(center.ringing).toBeNull();
    expect(center.active).toBeNull();
  });

  it('aCallAnsweredOnTheSdkScreenMovesFromRingingToActiveByItsEvent', () => {
    const { calls, center } = rig();
    calls.peers[id] = '1213';
    center.handle(incoming('1211', id));
    center.handle(changed('1211', id, active));
    expect(center.ringing).toBeNull();
    expect(center.active).toBe(id);
  });

  it('aRefusedAnswerLeavesTheCallRinging', async () => {
    const { calls, center } = rig();
    calls.peers[id] = '1213';
    calls.answerError = new Error('refused');
    center.handle(incoming('1211', id));
    await expect(center.answer(id, false)).rejects.toThrow('refused');
    expect(center.ringing).toBe(id);
    expect(center.active).toBeNull();
  });

  // New: the module's answer is a promise, so the call's end can come before it settles.
  it('aCallThatEndsWhileItsAnswerIsPendingIsNotLeftActive', async () => {
    const { calls, center } = rig();
    calls.peers[id] = '1213';
    let open = (): void => undefined;
    calls.answerGate = new Promise<void>((resolve) => {
      open = resolve;
    });
    center.handle(incoming('1211', id));
    const answering = center.answer(id, false);
    center.handle(changed('1211', id, ended(false)));
    open();
    await answering;
    expect(center.active).toBeNull();
    expect(center.shown).toBeNull();
  });

  it('aCallShowsAsActiveFromTheMomentItIsDialled', async () => {
    const { calls, center } = rig();
    calls.nextID = id;
    await center.call('1212', '1211', false);
    expect(center.active).toBe(id);
    expect(center.ringing).toBeNull();
  });

  it('aCallThatEndsBeforeDialReturnsLeavesNothingActive', async () => {
    const { calls, store, center } = rig();
    calls.nextID = id;
    calls.peers[id] = '1212';
    // The SDK's events can pass the dial's return: the call is already over when `call` resumes.
    calls.onDial = () => {
      center.handle(changed('1211', id, connecting));
      center.handle(changed('1211', id, ended(false)));
    };
    await center.call('1212', '1211', false);
    expect(center.active).toBeNull();
    expect(records(store)).toHaveLength(1);
  });

  // New (Swift debt): the end was the only event before `dial` returned, so nothing was tracked when it came.
  it('aDialledCallWhoseOnlyEventBeforeDialReturnsIsItsEndStillLeavesARecord', async () => {
    const { calls, store, clock, center } = rig();
    calls.nextID = id;
    calls.onDial = () => center.handle(changed('1211', id, ended(false)));
    const dialledAt = clock.now;
    await center.call('1212', '1211', true);
    expect(center.active).toBeNull();
    const all = records(store);
    expect(all).toHaveLength(1);
    expect(callDirection(all[0])).toBe('outgoing');
    expect(all[0]).toMatchObject({ accountUser: '1211', peer: '1212', video: true, start: dialledAt, duration: 0 });
    expect(calls.released).toEqual([id]);
  });

  it('aCallOfNoKnownBeginningWritesNoRecord', () => {
    const { store, center } = rig();
    center.handle(changed('1211', 'x', ended(false)));
    expect(records(store)).toHaveLength(0);
  });

  it('theMemoryOfEndedCallsIsBounded', () => {
    const { center } = rig();
    for (let number = 0; number < CallCenter.finishedLimit + 50; number += 1) {
      const call = `n${number}`;
      center.handle(changed('1211', call, connecting));
      center.handle(changed('1211', call, ended(false)));
    }
    expect(center.finishedCount).toBe(CallCenter.finishedLimit);
    // The newest ended call is still remembered: a late event does not bring it back.
    const last = `n${CallCenter.finishedLimit + 49}`;
    center.handle(changed('1211', last, connecting));
    expect(center.active).toBeNull();
  });

  // one call at a time
  it('anIncomingCallDuringAnActiveOneDoesNotRingAndIsMissedWhenItEnds', async () => {
    const { calls, store, center } = rig();
    const waiting = 'w';
    calls.nextID = id;
    calls.peers[waiting] = '1213';
    await center.call('1212', '1211', false);
    center.handle(changed('1211', id, active));
    center.handle(incoming('1211', waiting));
    expect(center.ringing).toBeNull();
    expect(center.active).toBe(id);
    center.handle(changed('1211', waiting, ended(false)));
    expect(center.active).toBe(id);
    expect(callDirection(find(store, '1213'))).toBe('missed');
  });

  it('dialingWhileACallIsActiveThrowsAndDialsNothing', async () => {
    const { calls, center } = rig();
    calls.nextID = id;
    await center.call('1212', '1211', false);
    const refusal = center.call('1214', '1211', true);
    await expect(refusal).rejects.toBeInstanceOf(CallCenterError);
    await expect(refusal).rejects.toMatchObject({ error: 'busy' });
    expect(calls.dialed).toHaveLength(1);
    expect(center.active).toBe(id);
  });

  it('whenTheActiveCallEndsTheOldestWaitingCallRingsNext', async () => {
    const { calls, center } = rig();
    // Ids chosen so that neither insertion into a sorted set nor sorted order is the arrival order.
    const first = 'z-first';
    const second = 'a-second';
    const third = 'm-third';
    calls.nextID = id;
    calls.peers = { [first]: '1213', [second]: '1214', [third]: '1215' };
    await center.call('1212', '1211', false);
    center.handle(incoming('1211', first));
    center.handle(incoming('1211', second));
    center.handle(incoming('1211', third));
    expect(center.ringing).toBeNull();
    center.handle(changed('1211', id, ended(true)));
    expect(center.active).toBeNull();
    expect(center.ringing).toBe(first);
    center.handle(changed('1211', first, ended(false)));
    expect(center.ringing).toBe(second);
  });

  it('closingTheCallWindowHangsUpTheActiveCallOtherwiseDeclinesTheRingingOne', async () => {
    const { calls, center } = rig();
    const waiting = 'w';
    calls.nextID = id;
    calls.peers[waiting] = '1213';
    await center.hangUpShown();
    expect(calls.hungUp).toEqual([]);
    center.handle(incoming('1211', waiting));
    expect(center.shown).toBe(waiting);
    await center.hangUpShown();
    expect(calls.hungUp).toEqual([waiting]);
    center.handle(changed('1211', waiting, ended(false)));
    await center.call('1212', '1211', false);
    center.handle(incoming('1211', 'w2'));
    expect(center.shown).toBe(id);
    await center.hangUpShown();
    expect(calls.hungUp).toEqual([waiting, id]);
  });

  it('aDurationIsShownAsMinutesAndSeconds', () => {
    expect(CallCenter.durationText(0)).toBe('0:00');
    expect(CallCenter.durationText(65)).toBe('1:05');
    expect(CallCenter.durationText(3_725)).toBe('1:02:05');
  });

  it('aDialThatFailsWhileACallRingsLetsThatCallRingAgain', async () => {
    const { calls, center } = rig();
    const waiting = 'w';
    calls.peers[waiting] = '1213';
    center.handle(incoming('1211', waiting));
    calls.dialError = new Error('refused');
    await expect(center.call('1212', '1211', false)).rejects.toThrow('refused');
    expect(center.ringing).toBe(waiting);
    expect(center.active).toBeNull();
  });
});
