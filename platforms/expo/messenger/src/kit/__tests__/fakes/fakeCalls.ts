// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/FakeCalls.swift.
import type { CallHandleID } from '../../appEvent';
import type { CallControlling, CallDetails } from '../../callCenter';

export interface Dialed {
  user: string;
  peer: string;
  video: boolean;
}

/** A scripted `CallControlling`: records what the call centre asked, in order (synchronously, before any promise settles). */
export class FakeCalls implements CallControlling {
  dialed: Dialed[] = [];
  answered: CallHandleID[] = [];
  answeredWithVideo: boolean[] = [];
  hungUp: CallHandleID[] = [];
  released: CallHandleID[] = [];
  /** The remote user of each call the fake knows, and the calls with video. */
  peers: Record<CallHandleID, string> = {};
  videos = new Set<CallHandleID>();
  /** The id the next `dial` resolves with. */
  nextID: CallHandleID = 'out-1';
  dialError: unknown = null;
  answerError: unknown = null;
  /** Runs inside `dial`, before it resolves (events that pass the return). */
  onDial: (() => void) | null = null;
  /** When set, `answer` waits for this promise before it settles (events that pass the answer). */
  answerGate: Promise<void> | null = null;

  async dial(user: string, peer: string, video: boolean): Promise<CallHandleID> {
    if (this.dialError) throw this.dialError;
    this.dialed.push({ user, peer, video });
    this.peers[this.nextID] = peer;
    if (video) this.videos.add(this.nextID);
    this.onDial?.();
    return this.nextID;
  }

  async answer(id: CallHandleID, video: boolean): Promise<void> {
    if (this.answerGate) await this.answerGate;
    if (this.answerError) throw this.answerError;
    this.answered.push(id);
    this.answeredWithVideo.push(video);
  }

  async hangUp(id: CallHandleID): Promise<void> {
    this.hungUp.push(id);
  }

  release(id: CallHandleID): void {
    this.released.push(id);
  }

  details(id: CallHandleID): CallDetails | null {
    const peer = this.peers[id];
    return peer === undefined ? null : { peer, video: this.videos.has(id) };
  }
}
