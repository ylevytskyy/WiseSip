import type { Mode, PhoneEvent } from '../phone/types';

/**
 * The `CONFERENCE <unix_ms> <what>` lines a multi-account run prints, in the vocabulary scripts/lib/multi-account-judge.sh reads
 * (the reference is the Android quickstart, platforms/android/sample/.../MainActivity.kt): `registered <user>`,
 * `registration failed <user> <reason>`, `call <user> active` (once per call), `call <user> ended`, `leg <user> <mode>`, `merged`
 * (the first leg to go merged while none was), `split <user>` (a leg going from merged to private) and `hanging-up`.
 *
 * The Bridge reports a leg's mode on its own thread, so a mode can arrive before the event of the call that caused it. A `leg` line
 * therefore waits for the next call or incoming event (which is printed first) or for 250 ms, and keeps the time it was seen at.
 */
export interface ConferenceTraceDeps {
  /** The user of a PhoneId (`user@domain`). */
  userOf: (account: string) => string;
  now: () => number;
  /** Runs `fn` once after `ms` milliseconds. */
  schedule: (fn: () => void, ms: number) => void;
  emit: (line: string) => void;
}

export interface ConferenceTrace {
  onEvent(event: PhoneEvent): void;
  /** The caller is about to hang up: says `hanging-up`, once. */
  hangingUp(): void;
}

const MODE_WAIT_MS = 250;

export function createConferenceTrace(deps: ConferenceTraceDeps): ConferenceTrace {
  const say = (what: string, at: number = deps.now()) => deps.emit(`CONFERENCE ${at} ${what}`);
  const active = new Set<string>();
  const modes = new Map<string, Mode>();
  let pending: { at: number; line: string }[] = [];
  let saidHangingUp = false;

  const flush = () => {
    const lines = pending;
    pending = [];
    for (const l of lines) say(l.line, l.at);
  };

  const onMode = (account: string, callId: string, mode: Mode) => {
    const user = deps.userOf(account);
    const before = modes.get(callId);
    const anyMerged = [...modes.values()].includes('merged');
    modes.set(callId, mode);
    pending.push({ at: deps.now(), line: `leg ${user} ${mode}` });
    deps.schedule(flush, MODE_WAIT_MS);
    if (mode === 'merged' && !anyMerged) say('merged');
    if (before === 'merged' && mode === 'private') say(`split ${user}`);
  };

  return {
    onEvent(event) {
      switch (event.type) {
        case 'registration': {
          const r = event.registration;
          const user = deps.userOf(event.account);
          if (r.kind === 'registered') say(`registered ${user}`);
          else if (r.kind === 'failed' || r.kind === 'lost') say(`registration failed ${user} ${r.reason}`);
          break;
        }
        case 'incoming':
        case 'call': {
          const user = deps.userOf(event.account);
          const call = event.call;
          if (call.state === 'active' && !active.has(call.id)) {
            active.add(call.id);
            say(`call ${user} active`);
          } else if (call.state === 'ended') {
            modes.delete(call.id);
            if (active.delete(call.id)) say(`call ${user} ended`);
          }
          flush();
          break;
        }
        case 'mode':
          onMode(event.account, event.call, event.mode);
          break;
      }
    },
    hangingUp() {
      if (saidHangingUp) return;
      saidHangingUp = true;
      say('hanging-up');
    },
  };
}
