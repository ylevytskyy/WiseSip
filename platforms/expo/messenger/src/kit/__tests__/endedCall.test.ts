// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/EndedCallTests.swift (case names kept).
// The ended call stays on the screen for a moment, so its reason can be read.
// `theAdapterDropsTheSdkCallWhenItIsReleased` needs the live adapter and AppModel: it moves to slice 3.7 (`liveCalls`).
import type { AppEvent, CallHandleID } from '../appEvent';
import { CallCenter } from '../callCenter';
import { MemoryChatStore } from '../memoryStore';
import type { ChatStore } from '../models';
import { FakeCalls } from './fakes/fakeCalls';

/** The hold's timer, fired by the test. */
class Timer {
  waits: { seconds: number; action: () => void }[] = [];
  fireFirst(): void {
    const first = this.waits[0];
    if (!first) throw new Error('no timer is waiting');
    first.action();
  }
}

interface Rig {
  calls: FakeCalls;
  timer: Timer;
  store: ChatStore;
  center: CallCenter;
}

function rig(): Rig {
  const calls = new FakeCalls();
  const timer = new Timer();
  const store = new MemoryChatStore();
  const center = new CallCenter(calls, store, () => 1_000_000_000, (seconds, action) => {
    timer.waits.push({ seconds, action });
  });
  return { calls, timer, store, center };
}

const id: CallHandleID = 'c1';
const next: CallHandleID = 'c2';
const incoming = (call: CallHandleID): AppEvent => ({ type: 'incoming', user: '1211', call });
const endOf = (call: CallHandleID, answered: boolean): AppEvent => ({
  type: 'callChanged',
  user: '1211',
  call,
  phase: { kind: 'ended', answered },
});

/** A call dialled to 1212 that the far end refused. */
async function refused(): Promise<Rig> {
  const r = rig();
  r.calls.nextID = id;
  await r.center.call('1212', '1211', false);
  r.center.handle(endOf(id, false));
  return r;
}

describe('EndedCall', () => {
  it('anEndedCallStaysOnTheScreenForThreeSecondsThenGoes', async () => {
    const r = await refused();
    expect(r.center.ended).toBe(id);
    expect(r.center.shown).toBe(id);
    expect(r.center.active).toBeNull();
    expect(r.calls.released).toEqual([]);
    expect(r.timer.waits.map((w) => w.seconds)).toEqual([3]);
    r.timer.fireFirst();
    expect(r.center.ended).toBeNull();
    expect(r.center.shown).toBeNull();
    expect(r.calls.released).toEqual([id]);
  });

  it('anAnsweredIncomingCallIsHeldToo', async () => {
    const r = rig();
    r.calls.peers[id] = '1213';
    r.center.handle(incoming(id));
    await r.center.answer(id, false);
    r.center.handle(endOf(id, true));
    expect(r.center.ended).toBe(id);
  });

  it('aCallThatNeverLeftItsRingingScreenClosesAtOnce', () => {
    const r = rig();
    r.calls.peers[id] = '1213';
    r.center.handle(incoming(id));
    r.center.handle(endOf(id, false));
    expect(r.center.shown).toBeNull();
    expect(r.calls.released).toEqual([id]);
    expect(r.timer.waits).toEqual([]);
  });

  it('theUserClosesItBeforeItsTimeAndTheOldTimerDoesNothing', async () => {
    const r = await refused();
    r.center.dismissEnded();
    expect(r.center.shown).toBeNull();
    expect(r.calls.released).toEqual([id]);
    r.calls.nextID = next;
    await r.center.call('1214', '1211', false);
    r.center.handle(endOf(next, false));
    r.timer.fireFirst();
    // The first call's timer must not close the second call's screen.
    expect(r.center.ended).toBe(next);
  });

  it('aNewIncomingCallReplacesItAtOnceAndCanBeAnswered', async () => {
    const r = await refused();
    r.calls.peers[next] = '1213';
    r.center.handle(incoming(next));
    expect(r.center.ringing).toBe(next);
    expect(r.center.shown).toBe(next);
    expect(r.center.ended).toBeNull();
    expect(r.calls.released).toEqual([id]);
    await r.center.answer(next, false);
    r.timer.fireFirst();
    expect(r.center.active).toBe(next);
    expect(r.center.shown).toBe(next);
    expect(r.calls.released).toEqual([id]);
  });

  it('aCallThatWaitedRingsAtOnceInsteadOfTheEndedScreen', async () => {
    const r = rig();
    r.calls.nextID = id;
    r.calls.peers[next] = '1213';
    await r.center.call('1212', '1211', false);
    r.center.handle(incoming(next));
    r.center.handle(endOf(id, true));
    expect(r.center.shown).toBe(next);
    expect(r.center.ended).toBeNull();
    expect(r.calls.released).toEqual([id]);
  });

  it('dialingDuringItShowsTheNewCall', async () => {
    const r = await refused();
    r.calls.nextID = next;
    await r.center.call('1212', '1211', false);
    expect(r.center.active).toBe(next);
    expect(r.center.ended).toBeNull();
    expect(r.calls.released).toEqual([id]);
  });

  it('aSecondEndEventOfTheHeldCallChangesNothing', async () => {
    const r = await refused();
    r.center.handle(endOf(id, false));
    expect(r.center.ended).toBe(id);
    expect(r.calls.released).toEqual([]);
    expect(r.timer.waits).toHaveLength(1);
  });

  it('theEndOfACallTheCentreNeverKnewReleasesIt', () => {
    const r = rig();
    r.center.handle(endOf(id, false));
    expect(r.calls.released).toEqual([id]);
    expect(r.center.shown).toBeNull();
  });

  it('aCallWhoseOnlyEventBeforeDialReturnsIsItsEndDoesNotBlockTheNext', async () => {
    const r = rig();
    r.calls.nextID = id;
    r.calls.onDial = () => r.center.handle(endOf(id, false));
    await r.center.call('1212', '1211', false);
    expect(r.center.active).toBeNull();
    r.calls.onDial = null;
    r.calls.nextID = next;
    await r.center.call('1212', '1211', false);
    expect(r.center.active).toBe(next);
  });

  it('aWaitingCallRingsAgainWhenTheDialledOneEndsBeforeDialReturns', async () => {
    const r = rig();
    r.calls.peers[next] = '1213';
    r.center.handle(incoming(next));
    r.calls.nextID = id;
    r.calls.onDial = () => r.center.handle(endOf(id, false));
    await r.center.call('1212', '1211', false);
    expect(r.center.ringing).toBe(next);
    expect(r.center.shown).toBe(next);
  });

  it('closingTheCallWindowHangsUpAndShowsNoEndedScreen', async () => {
    const r = rig();
    r.calls.nextID = id;
    await r.center.call('1212', '1211', false);
    r.center.closeShown();
    expect(r.calls.hungUp).toEqual([id]);
    r.center.handle(endOf(id, false));
    expect(r.center.shown).toBeNull();
    expect(r.calls.released).toEqual([id]);
  });

  it('closingTheWindowOfAnEndedCallEndsTheHoldAndHangsUpNothing', async () => {
    const r = await refused();
    r.center.closeShown();
    expect(r.center.shown).toBeNull();
    expect(r.calls.hungUp).toEqual([]);
  });

  it('hangingUpWhileTheEndedScreenIsUpHangsUpNothing', async () => {
    const r = await refused();
    await r.center.hangUpShown();
    expect(r.calls.hungUp).toEqual([]);
  });

  // New: the views redraw on the centre's changes, the timer's too (as ChatService.subscribe).
  it('aListenerHearsEveryChangeOfTheScreenUntilItUnsubscribes', async () => {
    const r = rig();
    const heard: (CallHandleID | null)[] = [];
    const stop = r.center.subscribe(() => heard.push(r.center.shown));
    r.calls.nextID = id;
    await r.center.call('1212', '1211', false);
    r.center.handle(endOf(id, false));
    r.timer.fireFirst();
    expect(heard[heard.length - 1]).toBeNull();
    expect(heard).toContain(id);
    const count = heard.length;
    stop();
    r.calls.peers[next] = '1213';
    r.center.handle(incoming(next));
    expect(heard).toHaveLength(count);
  });

  it('theScreensGetTheContactsNameAlsoAfterTheEnd', async () => {
    const r = rig();
    const sam = r.store.addChat({ accountUser: '1211', peer: '1213' });
    r.store.updateChat({ ...sam, name: 'Sam' });
    r.calls.peers = { [id]: '1213', [next]: '1214' };
    r.center.handle(incoming(id));
    expect(r.center.contactName(id)).toBe('Sam');
    await r.center.answer(id, false);
    r.center.handle(incoming(next));
    expect(r.center.contactName(next)).toBeNull();
    r.center.handle(endOf(next, false));
    delete r.calls.peers[id];
    r.center.handle(endOf(id, true));
    expect(r.center.ended).toBe(id);
    expect(r.center.contactName(id)).toBe('Sam');
  });
});
