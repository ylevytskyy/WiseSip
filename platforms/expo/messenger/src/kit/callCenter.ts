// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/Calls/CallCenter.swift.
import type { AppEvent, CallHandleID, CallPhase } from './appEvent';
import type { CallDirection, ChatStore } from './models';

/** What the adapter knows of a call now (Swift `CallDetails`). */
export interface CallDetails {
  peer: string;
  video: boolean;
}

/**
 * What the call centre asks of the SDK (Swift `CallControlling`). The live adapter is `LiveCalls` (slice 3.7). The
 * commands are promises because the native module's are; `details` and `release` are the adapter's own bookkeeping.
 */
export interface CallControlling {
  dial(user: string, peer: string, video: boolean): Promise<CallHandleID>;
  answer(id: CallHandleID, video: boolean): Promise<void>;
  /** Ends a call; the adapter declines a call that still rings. */
  hangUp(id: CallHandleID): Promise<void>;
  /** What the adapter knows of a call now (null for an unknown call). */
  details(id: CallHandleID): CallDetails | null;
  /** The call has ended and no screen shows it any more: the adapter may drop it. Called once for each ended call. */
  release(id: CallHandleID): void;
}

/** Swift `CallCenterError`. `busy`: a call is already on the screen; the app handles one call at a time. */
export class CallCenterError extends Error {
  readonly error: 'busy';

  constructor(error: 'busy') {
    super(`The call centre refused: ${error}`);
    this.name = 'CallCenterError';
    this.error = error;
  }
}

/** Runs `action` once, `seconds` later. */
export type After = (seconds: number, action: () => void) => void;

const defaultAfter: After = (seconds, action) => {
  setTimeout(action, seconds * 1000);
};

interface Tracked {
  user: string;
  peer: string;
  incoming: boolean;
  video: boolean;
  /** Milliseconds since 1970, as every date of the store. */
  began: number;
  activeSince: number | null;
}

/** The one writer of call records, and the owner of which call rings and which is on the screen. */
export class CallCenter {
  /** How many ended calls are remembered (handles are unique within a run, so only late events need it). */
  static readonly finishedLimit = 64;

  /** The incoming call that rings (the app's own incoming-call screen shows it). */
  ringing: CallHandleID | null = null;
  /** The call on the call screen: dialled, or answered, until it ends. */
  active: CallHandleID | null = null;
  /**
   * The call that has just ended on the call screen, kept there so its reason can be read: for `endedHold` seconds, until
   * the user closes it or until another call needs the screen. A call that only rang is not kept.
   */
  ended: CallHandleID | null = null;
  /** How long an ended call stays on the screen, in seconds (user, 2026-12-14). */
  endedHold = 3;

  /** What is known of the call in `ended`. */
  private endedCall: Tracked | null = null;
  /** The call whose window the user closed: its end is not shown. */
  private closed: CallHandleID | null = null;
  private readonly tracked = new Map<CallHandleID, Tracked>();
  /** Incoming calls in the order they came, so the oldest waiting one rings first. */
  private arrivals: CallHandleID[] = [];
  /** Calls that have ended, so an event that comes after the end (or after `dial` returns) starts nothing. */
  private readonly finished = new Set<CallHandleID>();
  private readonly finishedOrder: CallHandleID[] = [];
  /**
   * Ended calls the centre never knew (a subset of `finished`): a call whose only event before its `dial` returned was its
   * end. `call` writes its record when the dial returns (new; the Swift centre writes none).
   */
  private readonly endedUnknown = new Set<CallHandleID>();
  private readonly listeners = new Set<() => void>();

  /** `clock` gives milliseconds since 1970; `after` runs an action once, that many seconds later. */
  constructor(
    private readonly calls: CallControlling,
    private readonly store: ChatStore,
    private readonly clock: () => number,
    private readonly after: After = defaultAfter,
  ) {}

  /**
   * Calls `listener` after every change the centre may have made (`ringing`, `active`, `ended`, the call log), the hold's
   * timer included, so a view can redraw (new: Swift's centre is `@Observable`). Returns the unsubscribe function.
   */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private changedState(): void {
    for (const listener of [...this.listeners]) listener();
  }

  get finishedCount(): number {
    return this.finished.size;
  }

  // Events

  handle(event: AppEvent): void {
    this.apply(event);
    this.changedState();
  }

  private apply(event: AppEvent): void {
    switch (event.type) {
      case 'incoming': {
        const id = event.call;
        if (this.tracked.has(id) || this.finished.has(id)) return;
        const call: Tracked = {
          user: event.user,
          peer: '',
          incoming: true,
          video: false,
          began: this.clock(),
          activeSince: null,
        };
        this.refresh(call, id);
        this.tracked.set(id, call);
        this.arrivals.push(id);
        // One call at a time: during a call the new one waits, tracked but not shown.
        if (this.ringing === null && this.active === null) this.ringing = id;
        this.yieldToShownCall();
        return;
      }
      case 'callChanged':
        this.changed(event.user, event.call, event.phase);
        return;
      default:
        return;
    }
  }

  private changed(user: string, id: CallHandleID, phase: CallPhase): void {
    if (phase.kind === 'ended') {
      this.end(id);
      return;
    }
    if (this.finished.has(id)) return;
    // A call that was not announced as incoming is one this app dialled.
    const call: Tracked = this.tracked.get(id) ?? {
      user,
      peer: '',
      incoming: false,
      video: false,
      began: this.clock(),
      activeSince: null,
    };
    this.refresh(call, id);
    switch (phase.kind) {
      case 'ringing':
        // An incoming call stays ringing; the far end ringing is an outgoing call on the screen.
        if (!call.incoming && this.active === null) this.active = id;
        break;
      case 'connecting':
        if (this.ringing === id) this.ringing = null;
        if (this.active === null || this.active === id) this.active = id;
        break;
      case 'active':
        if (this.ringing === id) this.ringing = null;
        if (this.active === null || this.active === id) this.active = id;
        if (call.activeSince === null) call.activeSince = this.clock();
        break;
    }
    this.tracked.set(id, call);
    this.yieldToShownCall();
  }

  private refresh(call: Tracked, id: CallHandleID): void {
    const details = this.calls.details(id);
    if (!details) return;
    call.peer = details.peer;
    call.video = details.video;
  }

  private end(id: CallHandleID): void {
    if (this.ended === id) return;
    const wasOnScreen = this.active === id && this.closed !== id;
    if (this.closed === id) this.closed = null;
    if (this.ringing === id) this.ringing = null;
    if (this.active === id) this.active = null;
    this.arrivals = this.arrivals.filter((a) => a !== id);
    if (!this.finished.has(id)) {
      this.finished.add(id);
      this.finishedOrder.push(id);
      if (this.finishedOrder.length > CallCenter.finishedLimit) {
        const oldest = this.finishedOrder.shift() as CallHandleID;
        this.finished.delete(oldest);
        this.endedUnknown.delete(oldest);
      }
    }
    const call = this.tracked.get(id);
    if (!call) {
      this.endedUnknown.add(id);
      this.calls.release(id);
      return;
    }
    this.tracked.delete(id);
    const now = this.clock();
    const direction: CallDirection = call.incoming ? (call.activeSince === null ? 'missed' : 'incoming') : 'outgoing';
    this.store.addCall({
      accountUser: call.user,
      peer: call.peer,
      direction,
      video: call.video,
      start: call.activeSince ?? call.began,
      duration: call.activeSince === null ? 0 : Math.max(0, (now - call.activeSince) / 1000),
    });
    if (this.ringing === null && this.active === null) this.ringing = this.nextRinging();
    if (!wasOnScreen || this.ringing !== null) {
      this.calls.release(id);
      return;
    }
    this.ended = id;
    this.endedCall = call;
    this.after(this.endedHold, () => {
      if (this.ended === id) this.dismissEnded();
    });
  }

  /** A call that rings or is active has the screen: the ended one leaves it. */
  private yieldToShownCall(): void {
    if (this.active !== null || this.ringing !== null) this.dismissEnded();
  }

  /** The oldest incoming call that still waits, when the screen is free. */
  private nextRinging(): CallHandleID | null {
    return this.arrivals.find((a) => this.tracked.get(a)?.activeSince === null) ?? null;
  }

  // Commands

  /** Dials `peer` from `user`. The call is on the screen at once (`active`). Rejects with `CallCenterError('busy')` during a call. */
  async call(peer: string, user: string, video: boolean): Promise<void> {
    try {
      await this.place(peer, user, video);
    } finally {
      this.changedState();
    }
  }

  private async place(peer: string, user: string, video: boolean): Promise<void> {
    if (this.active !== null) throw new CallCenterError('busy');
    // A call that rings waits until this one is over.
    this.ringing = null;
    const began = this.clock();
    let id: CallHandleID;
    try {
      id = await this.calls.dial(user, peer, video);
    } catch (error) {
      // No call was made: the waiting call rings again.
      if (this.ringing === null && this.active === null) this.ringing = this.nextRinging();
      throw error;
    }
    if (this.finished.has(id)) {
      if (this.endedUnknown.delete(id)) {
        // Its end was its only event: no record was written for it yet.
        const details = this.calls.details(id);
        this.store.addCall({
          accountUser: user,
          peer: details?.peer ?? peer,
          direction: 'outgoing',
          video: details?.video ?? video,
          start: began,
          duration: 0,
        });
      }
      // It ended before its dial returned: the waiting call rings again.
      if (this.ringing === null && this.active === null) this.ringing = this.nextRinging();
      this.yieldToShownCall();
      return;
    }
    const call: Tracked = this.tracked.get(id) ?? {
      user,
      peer,
      incoming: false,
      video,
      began: this.clock(),
      activeSince: null,
    };
    this.refresh(call, id);
    this.tracked.set(id, call);
    if (this.active === null || this.active === id) this.active = id;
    this.yieldToShownCall();
  }

  /** "Call back" of a record: the same account, the same peer, the same kind. */
  async callBack(record: { accountUser: string; peer: string; video: boolean }): Promise<void> {
    await this.call(record.peer, record.accountUser, record.video);
  }

  async answer(id: CallHandleID, video: boolean): Promise<void> {
    if (this.active !== null && this.active !== id) throw new CallCenterError('busy');
    await this.calls.answer(id, video);
    // The call ended while the answer was on its way (new: Swift's answer returns at once).
    if (this.finished.has(id)) return;
    if (this.ringing === id) this.ringing = null;
    this.active = id;
    this.changedState();
  }

  async hangUp(id: CallHandleID): Promise<void> {
    await this.calls.hangUp(id);
  }

  /** The call on the screen: the active one, else the one that rings, else the one that has just ended. */
  get shown(): CallHandleID | null {
    return this.active ?? this.ringing ?? this.ended;
  }

  /** Ends the call on the screen: hangs up an active call, declines a ringing one (the adapter declines a call that still rings). */
  async hangUpShown(): Promise<void> {
    const id = this.active ?? this.ringing;
    if (id !== null) await this.calls.hangUp(id);
  }

  /** Takes the ended call off the screen (its Close button, or its time is up). */
  dismissEnded(): void {
    const id = this.ended;
    if (id === null) return;
    this.ended = null;
    this.endedCall = null;
    this.calls.release(id);
    this.changedState();
  }

  /** The user closed the window of the call on the screen: hangs the call up, and its end is not shown. */
  closeShown(): void {
    this.dismissEnded();
    const id = this.active ?? this.ringing;
    if (id === null) return;
    this.closed = id;
    // Swift `try?`: a refused hang-up changes nothing here; the call's own end event clears the screen.
    this.calls.hangUp(id).catch(() => undefined);
  }

  // Display

  /** The name the account's user gave the far end of a call on the screen; null when there is none. */
  contactName(id: CallHandleID): string | null {
    const call = this.tracked.get(id) ?? (this.ended === id ? this.endedCall : null);
    if (!call) return null;
    return this.store.name(call.user, call.peer);
  }

  /** `1:05`, or `1:02:05` from an hour on. */
  static durationText(seconds: number): string {
    const total = Math.max(0, Math.trunc(seconds));
    const hours = Math.trunc(total / 3600);
    const minutes = Math.trunc((total % 3600) / 60);
    const rest = total % 60;
    const two = (n: number) => String(n).padStart(2, '0');
    return hours > 0 ? `${hours}:${two(minutes)}:${two(rest)}` : `${minutes}:${two(rest)}`;
  }
}
