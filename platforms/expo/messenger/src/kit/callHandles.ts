// Port of `CallHandleMint` in platforms/swift/Examples/Messenger/Sources/MessengerKit/Live/LiveCalls.swift.
import type { CallHandleID } from './appEvent';

/**
 * Makes the handle of a call of the live adapter. The handle follows the key the adapter gives (in Swift the SDK's `Call`
 * object), not an account or the Core's call id: the Core numbers calls from 1 for each phone, and the events of a removed
 * phone can still be buffered when its account is added again, so the adapter picks a key that tells which phone's call an
 * event is about. A handle is never reused within the app's run (a counter that only grows). The mint holds the key until
 * `forget`.
 */
export class CallHandleMint<Key> {
  private next = 0;
  private readonly handles = new Map<Key, { id: CallHandleID; user: string }>();

  handle(call: Key, user: string): CallHandleID {
    const known = this.handles.get(call);
    if (known) return known.id;
    this.next += 1;
    const id = `${user}#${this.next}`;
    this.handles.set(call, { id, user });
    return id;
  }

  /** The call has ended: drop the key. */
  forget(call: Key): void {
    this.handles.delete(call);
  }

  /**
   * The account's phone is gone (removed or stopped) and its calls may never get an `ended` event: drops every call of the
   * account and returns their handles, so the caller can drop its own entries.
   */
  forgetCalls(user: string): CallHandleID[] {
    const gone: CallHandleID[] = [];
    for (const [key, value] of this.handles) {
      if (value.user !== user) continue;
      this.handles.delete(key);
      gone.push(value.id);
    }
    return gone.sort();
  }

  /** How many calls the mint holds. */
  get count(): number {
    return this.handles.size;
  }
}
