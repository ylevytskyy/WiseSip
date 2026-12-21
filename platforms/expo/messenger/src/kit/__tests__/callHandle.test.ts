// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/CallHandleTests.swift (case names kept).
import type { CallHandleID } from '../appEvent';
import { CallHandleMint } from '../callHandles';

/** A call object of the SDK adapter: the mint keys by its identity. */
class Thing {}

describe('CallHandle', () => {
  it('aCallKeepsItsHandleForAsLongAsItLives', () => {
    const mint = new CallHandleMint<Thing>();
    const call = new Thing();
    const first = mint.handle(call, '1211');
    // An event of the old phone that was buffered across a restart still names the same object.
    mint.handle(new Thing(), '1211');
    expect(mint.handle(call, '1211')).toBe(first);
  });

  it('differentCallsOfOneOrManyAccountsGetDifferentHandles', () => {
    const mint = new CallHandleMint<Thing>();
    const handles = [
      mint.handle(new Thing(), '1211'),
      mint.handle(new Thing(), '1211'),
      mint.handle(new Thing(), '1212'),
    ];
    expect(new Set(handles).size).toBe(3);
  });

  it('aHandleIsNeverReusedAfterTheCallIsForgotten', () => {
    const mint = new CallHandleMint<Thing>();
    const seen = new Set<CallHandleID>();
    for (let i = 0; i < 50; i += 1) {
      const call = new Thing();
      const handle = mint.handle(call, '1211');
      expect(seen.has(handle)).toBe(false);
      seen.add(handle);
      mint.forget(call);
    }
  });

  it('aForgottenObjectGetsANewHandleIfItComesAgain', () => {
    const mint = new CallHandleMint<Thing>();
    const call = new Thing();
    const first = mint.handle(call, '1211');
    mint.forget(call);
    expect(mint.handle(call, '1211')).not.toBe(first);
  });

  // Swift checks a weak reference; a JS garbage collection cannot be forced in a test, so the mint's own count shows it
  // holds nothing.
  it('forgettingKeepsNoMemoryOfTheCall', () => {
    const mint = new CallHandleMint<Thing>();
    const call = new Thing();
    mint.handle(call, '1211');
    mint.forget(call);
    expect(mint.count).toBe(0);
  });

  it('forgettingAnAccountsCallsDropsOnlyThatAccountsCallsAndReleasesThem', () => {
    const mint = new CallHandleMint<Thing>();
    const other = new Thing();
    const first = mint.handle(new Thing(), '1211');
    const otherHandle = mint.handle(other, '1212');
    const dropped = mint.forgetCalls('1211');
    expect(dropped).toEqual([first]);
    expect(mint.count).toBe(1);
    // The other account's call keeps its handle.
    expect(mint.handle(other, '1212')).toBe(otherHandle);
  });
});
