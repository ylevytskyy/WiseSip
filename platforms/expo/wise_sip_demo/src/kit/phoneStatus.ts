import type { PhoneEvent } from './phoneEvent';

/** Ported from the Swift PhoneStatus.swift. */
export type RegistrationState =
  | { kind: 'idle' }
  | { kind: 'registering' }
  | { kind: 'registered'; expires: number }
  | { kind: 'failed'; reason: string };

export type CallState =
  | { kind: 'idle' }
  | { kind: 'dialing'; target: string }
  | { kind: 'ringingOut' }
  | { kind: 'incoming'; from: string; video: boolean }
  | { kind: 'active'; video: boolean; held: boolean; remoteHeld: boolean };

const withStatus = (reason: string, status: number | null) => (status !== null ? `${reason} (${status})` : reason);

/** What the UI shows about the registration and the call, reduced from PhoneEvents. A mutable class stands for the Swift struct; copy() is its value copy. */
export class PhoneStatus {
  registration: RegistrationState = { kind: 'idle' };
  call: CallState = { kind: 'idle' };
  /** One line on why the last call ended; cleared when the next call starts. */
  lastEnded: string | null = null;

  copy(): PhoneStatus {
    const c = new PhoneStatus();
    c.registration = { ...this.registration };
    c.call = { ...this.call };
    c.lastEnded = this.lastEnded;
    return c;
  }

  apply(event: PhoneEvent): void {
    switch (event.kind) {
      case 'registered':
        this.registration = { kind: 'registered', expires: event.expires };
        break;
      case 'registrationFailed':
        this.registration = { kind: 'failed', reason: withStatus(event.reason, event.status) };
        break;
      case 'registrationLost':
        this.registration = { kind: 'failed', reason: event.reason };
        break;
      case 'stopped':
        if (this.registration.kind !== 'failed') this.registration = { kind: 'idle' };
        this.call = { kind: 'idle' };
        break;
      case 'calling':
        this.call = { kind: 'dialing', target: event.target };
        this.lastEnded = null;
        break;
      case 'ringing':
        if (this.call.kind === 'dialing') this.call = { kind: 'ringingOut' };
        break;
      case 'incoming':
        this.call = { kind: 'incoming', from: event.from, video: event.video };
        this.lastEnded = null;
        break;
      case 'answered':
        this.call = { kind: 'active', video: event.video, held: false, remoteHeld: false };
        break;
      case 'held':
        this.updateActive({ held: true });
        break;
      case 'resumed':
        this.updateActive({ held: false });
        break;
      case 'remoteHold':
        this.updateActive({ remoteHeld: true });
        break;
      case 'remoteResume':
        this.updateActive({ remoteHeld: false });
        break;
      case 'holdFailed':
      case 'unknown':
        break;
      case 'cancelled':
        this.call = { kind: 'idle' };
        this.lastEnded = `Missed call from ${event.from}`;
        break;
      case 'failed':
        this.call = { kind: 'idle' };
        this.lastEnded = 'Call failed: ' + withStatus(event.reason, event.status);
        break;
      case 'ended':
        this.call = { kind: 'idle' };
        switch (event.reason) {
          case 'localHangUp':
            this.lastEnded = `Call ended: you hung up (${event.report})`;
            break;
          case 'remoteHangUp':
            this.lastEnded = `Call ended: the far end hung up (${event.report})`;
            break;
          case 'other':
            this.lastEnded = `Call ended: ${event.report}`;
            break;
        }
        break;
    }
  }

  /** We declined the call that rings. The Core tells nothing more of a call it refused, so the status is settled here. */
  declined(): void {
    if (this.call.kind !== 'incoming') return;
    const from = this.call.from;
    this.call = { kind: 'idle' };
    this.lastEnded = `Declined the call from ${from}`;
  }

  private updateActive(change: Partial<{ held: boolean; remoteHeld: boolean }>): void {
    if (this.call.kind !== 'active') return;
    this.call = { ...this.call, ...change };
  }
}

/** One line for the event log (Swift PhoneEvent.logLine). */
export function logLine(event: PhoneEvent): string {
  const st = (s: number | null) => (s !== null ? ` (${s})` : '');
  const vid = (v: boolean) => (v ? ' (video)' : '');
  switch (event.kind) {
    case 'registered':
      return `registered, expires in ${event.expires} s`;
    case 'registrationFailed':
      return `registration failed: ${event.reason}` + st(event.status);
    case 'registrationLost':
      return `registration lost: ${event.reason}`;
    case 'calling':
      return `calling ${event.target}` + vid(event.video);
    case 'ringing':
      return 'ringing at the far end';
    case 'incoming':
      return `incoming call from ${event.from}` + vid(event.video);
    case 'answered':
      return 'call answered' + vid(event.video);
    case 'held':
      return 'call on hold';
    case 'resumed':
      return 'call resumed';
    case 'remoteHold':
      return 'the far end holds the call';
    case 'remoteResume':
      return 'the far end resumed the call';
    case 'holdFailed':
      return `hold or resume refused (${event.status})`;
    case 'cancelled':
      return `call from ${event.from} cancelled`;
    case 'failed':
      return `call failed: ${event.reason}` + st(event.status);
    case 'ended':
      return `call ended (${event.reason}): ${event.report}`;
    case 'stopped':
      return 'stopped';
    case 'unknown':
      return `unknown event ${event.code} status ${event.status} ${event.text}`;
  }
}
