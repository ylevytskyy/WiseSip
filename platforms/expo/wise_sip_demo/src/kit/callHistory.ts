import type { PhoneEvent } from './phoneEvent';

/** Ported from the Swift CallHistory.swift. Date and TimeInterval stay Date and seconds. */
export type Direction = 'outgoing' | 'incoming';

export type Outcome =
  | { kind: 'answered'; duration: number }
  /** The caller gave up before we answered. */
  | { kind: 'missed' }
  /** We refused the call. */
  | { kind: 'declined' }
  /** We gave up before the far end answered. */
  | { kind: 'cancelled' }
  | { kind: 'failed'; reason: string };

/** One finished call of this session. */
export interface CallRecord {
  readonly id: number;
  /** The dialled target or the caller's From value, as the Core gave it. */
  readonly peer: string;
  readonly direction: Direction;
  readonly video: boolean;
  readonly startedAt: Date;
  readonly outcome: Outcome;
}

/** The call that runs now, for the UI's name, direction and clock. */
export interface CurrentCall {
  peer: string;
  direction: Direction;
  video: boolean;
  startedAt: Date;
  answeredAt: Date | null;
}

const MAX_RECORDS = 50;

/** The calls of this session, newest first, reduced from PhoneEvents. Nothing is stored. */
export class CallHistory {
  private _records: CallRecord[] = [];
  private _current: CurrentCall | null = null;
  private nextId = 0;
  private gaveUp = false;

  get records(): readonly CallRecord[] {
    return this._records;
  }

  get current(): CurrentCall | null {
    return this._current;
  }

  get missedCount(): number {
    return this._records.filter((r) => r.outcome.kind === 'missed').length;
  }

  apply(event: PhoneEvent, now: Date): void {
    switch (event.kind) {
      case 'calling':
        this._current = { peer: event.target, direction: 'outgoing', video: event.video, startedAt: now, answeredAt: null };
        this.gaveUp = false;
        break;
      case 'incoming':
        this._current = { peer: event.from, direction: 'incoming', video: event.video, startedAt: now, answeredAt: null };
        this.gaveUp = false;
        break;
      case 'answered':
        if (this._current) {
          this._current.video = event.video;
          this._current.answeredAt = now;
        }
        break;
      case 'cancelled':
        this.close({ kind: 'missed' }, now);
        break;
      case 'failed':
        this.close(
          this.gaveUp
            ? { kind: 'cancelled' }
            : { kind: 'failed', reason: event.status !== null ? `${event.reason} (${event.status})` : event.reason },
          now,
        );
        break;
      case 'ended':
      case 'stopped':
        this.close(null, now);
        break;
      default:
        break;
    }
  }

  /** We declined the call that rings; the Core says nothing more of it. */
  declined(): void {
    const c = this._current;
    if (!c || c.direction !== 'incoming' || c.answeredAt !== null) return;
    this.close({ kind: 'declined' }, c.startedAt);
  }

  /** We asked to hang up; if the call was still ringing out, its failure is our own cancel. */
  hangUpRequested(): void {
    const c = this._current;
    if (c && c.direction === 'outgoing' && c.answeredAt === null) this.gaveUp = true;
  }

  /**
   * Takes in records of another history (newest first, as `records` holds them): each gets an id of this
   * history, so records of several accounts can be listed together; the newest of them comes first.
   */
  merge(others: readonly CallRecord[]): void {
    for (const record of [...others].reverse()) {
      this._records.unshift({ ...record, id: this.nextId });
      this.nextId += 1;
    }
    if (this._records.length > MAX_RECORDS) this._records.splice(MAX_RECORDS);
  }

  clear(): void {
    this._records = [];
  }

  /** `outcome` null: answered if it was, else nothing to record. */
  private close(outcome: Outcome | null, now: Date): void {
    const c = this._current;
    if (!c) return;
    this._current = null;
    this.gaveUp = false;
    let result: Outcome;
    if (c.answeredAt !== null) {
      result = { kind: 'answered', duration: Math.max(0, (now.getTime() - c.answeredAt.getTime()) / 1000) };
    } else if (outcome !== null) {
      result = outcome;
    } else {
      return;
    }
    this._records.unshift({ id: this.nextId, peer: c.peer, direction: c.direction, video: c.video, startedAt: c.startedAt, outcome: result });
    this.nextId += 1;
    if (this._records.length > MAX_RECORDS) this._records.splice(MAX_RECORDS);
  }
}

/** What a line of the event log is about; the UI gives each its icon and colour. */
export type LogKind = 'info' | 'registration' | 'call' | 'hold' | 'warning' | 'error';

/** Swift PhoneEvent.logKind. */
export function logKind(event: PhoneEvent): LogKind {
  switch (event.kind) {
    case 'registered':
    case 'stopped':
      return 'registration';
    case 'registrationFailed':
    case 'registrationLost':
    case 'failed':
    case 'holdFailed':
      return 'error';
    case 'calling':
    case 'ringing':
    case 'incoming':
    case 'answered':
    case 'ended':
      return 'call';
    case 'held':
    case 'resumed':
    case 'remoteHold':
    case 'remoteResume':
      return 'hold';
    case 'cancelled':
      return 'warning';
    case 'unknown':
      return 'info';
  }
}
