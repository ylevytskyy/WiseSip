import type { CallMode, CallPhase, CallRow } from '../kit/callBoard';
import { CallHistory } from '../kit/callHistory';
import type { PhoneEvent as KitEvent } from '../kit/phoneEvent';
import { PhoneStatus } from '../kit/phoneStatus';
import type { Account, CallEnd, CallId, CallInfo, PhoneEvent, PhoneId } from '../phone/types';

const endReason = (end: CallEnd) => (end.reason === '' ? end.kind : end.reason);

/** What the app has told of one call (Swift FollowedCall). */
interface Followed {
  /** The target as dialled; the phone's snapshots may spell it otherwise. */
  dialled: string;
  announced: boolean;
  rang: boolean;
  answered: boolean;
  held: boolean;
  remoteHeld: boolean;
}

/**
 * One switched-on account: what the app tells of its phone (Swift AccountSession.swift). The phone reports what happened
 * as `PhoneEvent`s (types.ts); this turns them into the kit's events, which the status and the history reduce, exactly as
 * Swift's `reconcile` does from the observed `Phone` and `Call`.
 */
export class AccountSession {
  readonly status = new PhoneStatus();
  history = new CallHistory();
  registeredAt: Date | null = null;
  /** What the Bridge does with the audio of this account's call. */
  mode: CallMode = 'idle';

  /** Told every event after `status` and `history` took it. */
  onEvent: ((event: KitEvent, session: AccountSession) => void) | null = null;
  /** Told after each phone event, whatever changed. */
  onChange: ((session: AccountSession) => void) | null = null;
  /** The newest record id of `history` the app has merged into its list of all calls. */
  mergedThrough = -1;

  private ended = false;
  private followed = new Map<CallId, Followed>();
  /** The newest snapshot of each call that is not over, oldest first. */
  private live = new Map<CallId, CallInfo>();

  constructor(
    /** The saved profile this account comes from; null for a sign-in form that is not saved. */
    readonly profileId: string | null,
    readonly label: string,
    readonly account: Account,
    private readonly now: () => Date,
  ) {}

  /** `user@domain`, the key of this account's row on the call board. */
  get key(): PhoneId {
    return `${this.account.user}@${this.account.domain}`;
  }

  get isRegistered(): boolean {
    return this.status.registration.kind === 'registered';
  }

  get hasCall(): boolean {
    return this.status.call.kind !== 'idle';
  }

  /** The call that dials, rings out or runs, else the one that rings here (Swift `phone.activeCall ?? phone.incomingCall`). */
  get currentCall(): CallInfo | undefined {
    const calls = [...this.live.values()];
    return [...calls].reverse().find((c) => c.state !== 'incoming') ?? [...calls].reverse().find((c) => c.state === 'incoming');
  }

  /** The call that is active now (Swift `phone.activeCall` with state `.active`). */
  get activeCall(): CallInfo | undefined {
    const call = this.currentCall;
    return call?.state === 'active' ? call : undefined;
  }

  /** The call that rings here. */
  get incomingCall(): CallInfo | undefined {
    return [...this.live.values()].reverse().find((c) => c.state === 'incoming');
  }

  /** The row of this account's call, null without a call. */
  get row(): CallRow | null {
    let phase: CallPhase;
    let video = false;
    let remoteHeld = false;
    const call = this.status.call;
    switch (call.kind) {
      case 'idle': return null;
      case 'dialing': phase = 'dialing'; break;
      case 'ringingOut': phase = 'ringingOut'; break;
      case 'incoming': phase = 'incoming'; video = call.video; break;
      case 'active': phase = 'active'; video = call.video; remoteHeld = call.remoteHeld; break;
    }
    const current = this.history.current;
    return {
      id: this.key,
      accountLabel: this.label,
      peer: current?.peer ?? this.currentCall?.remote ?? '?',
      direction: current?.direction ?? 'outgoing',
      phase,
      mode: this.mode,
      remoteHeld,
      video: current?.video ?? video,
      answeredAt: current?.answeredAt ?? null,
    };
  }

  /** We declined the call that rings: the phone tells nothing more of it. */
  declined(): void {
    this.status.declined();
    this.history.declined();
  }

  hangUpRequested(): void {
    this.history.hangUpRequested();
  }

  /** Stops following; nothing is told after this. */
  end(): void {
    this.ended = true;
    this.followed.clear();
    this.live.clear();
  }

  receive(event: PhoneEvent): void {
    if (this.ended) return;
    for (const kit of this.translate(event)) {
      this.status.apply(kit);
      this.history.apply(kit, this.now());
      if (kit.kind === 'registered') this.registeredAt = this.now();
      else if (kit.kind === 'stopped') this.registeredAt = null;
      this.onEvent?.(kit, this);
      if (this.ended) return;
    }
    this.mode = this.currentCall?.mode ?? 'idle';
    this.onChange?.(this);
  }

  private translate(event: PhoneEvent): KitEvent[] {
    if (event.type === 'registration') {
      const r = event.registration;
      switch (r.kind) {
        case 'registering': return [];
        case 'registered': return [{ kind: 'registered', expires: r.expires }];
        case 'failed': return [{ kind: 'registrationFailed', status: r.status, reason: r.reason }];
        case 'lost': return [{ kind: 'registrationLost', reason: r.reason }];
        case 'stopped': return [{ kind: 'stopped' }];
      }
    }
    if (event.type === 'mode') {
      const call = this.live.get(event.call);
      if (call) this.live.set(call.id, { ...call, mode: event.mode });
      return [];
    }
    return this.followCall(event.call);
  }

  /** What is new in the snapshot of a call since the last one. */
  private followCall(info: CallInfo): KitEvent[] {
    let f = this.followed.get(info.id);
    if (!f) {
      f = { dialled: info.remote, announced: false, rang: false, answered: false, held: false, remoteHeld: false };
      this.followed.set(info.id, f);
    }
    const out: KitEvent[] = [];
    if (!f.announced) {
      f.announced = true;
      out.push(
        info.direction === 'outgoing'
          ? { kind: 'calling', target: f.dialled, video: info.hasVideo }
          : { kind: 'incoming', from: info.remote, video: info.hasVideo },
      );
    }
    switch (info.state) {
      case 'calling':
      case 'incoming':
        break;
      case 'ringing':
        if (!f.rang) {
          f.rang = true;
          out.push({ kind: 'ringing' });
        }
        break;
      case 'active':
        if (!f.answered) {
          f.answered = true;
          out.push({ kind: 'answered', video: info.hasVideo });
        }
        if (info.isOnHold !== f.held) {
          f.held = info.isOnHold;
          out.push({ kind: info.isOnHold ? 'held' : 'resumed' });
        }
        if (info.isRemoteOnHold !== f.remoteHeld) {
          f.remoteHeld = info.isRemoteOnHold;
          out.push({ kind: info.isRemoteOnHold ? 'remoteHold' : 'remoteResume' });
        }
        break;
      case 'ended': {
        const end = info.end;
        if (!end) break;
        // Seen from here the call may have been active and over before the app looked; only an answered call has a report.
        if (f.answered || end.report !== '') {
          if (!f.answered) out.push({ kind: 'answered', video: info.hasVideo });
          const reason = end.kind === 'localHangup' || end.kind === 'phoneStopped' ? 'localHangUp' : end.kind === 'remoteHangup' ? 'remoteHangUp' : 'other';
          out.push({ kind: 'ended', reason, report: end.report });
        } else if (info.direction === 'incoming') {
          if (end.kind === 'cancelled' || end.kind === 'missed') out.push({ kind: 'cancelled', from: info.remote });
          else if (end.kind !== 'localDeclined') out.push({ kind: 'failed', status: end.sipStatus, reason: endReason(end) });
        } else {
          out.push({ kind: 'failed', status: end.sipStatus, reason: endReason(end) });
        }
        break;
      }
    }
    if (info.state === 'ended') {
      this.followed.delete(info.id);
      this.live.delete(info.id);
    } else {
      this.live.set(info.id, info);
    }
    return out;
  }
}
