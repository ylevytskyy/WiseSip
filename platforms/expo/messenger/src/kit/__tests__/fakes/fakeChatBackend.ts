// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/FakeChatBackend.swift.
import type { MessageId } from 'wisesip-expo/src/types';

import { type ChatBackend, SendError } from '../../appEvent';

export interface Sent {
  user: string;
  peer: string;
  text: string;
}

export type Outcome = { id: MessageId } | { error: SendError };

/** A scripted `ChatBackend`: each send takes the next outcome (default: a fresh id `id/<n>` counting from 7). */
export class FakeChatBackend implements ChatBackend {
  outcomes: Outcome[] = [];
  sent: Sent[] = [];
  accepted: string[] = [];
  rejected: string[] = [];
  /** When set, `acceptIdentity` and `rejectIdentity` reject with it (after nothing is recorded). */
  decisionError: unknown = null;
  /** Runs inside `sendText`, before it resolves (an event that overtakes the receipt). */
  duringSend: (() => void) | null = null;
  private nextID = 7;

  async sendText(user: string, peer: string, text: string): Promise<MessageId> {
    this.sent.push({ user, peer, text });
    this.duringSend?.();
    const outcome = this.outcomes.shift();
    if (outcome) {
      if ('error' in outcome) throw outcome.error;
      return outcome.id;
    }
    return `id/${this.nextID++}`;
  }

  async acceptIdentity(_user: string, _peer: string, safetyNumber: string): Promise<void> {
    if (this.decisionError !== null) throw this.decisionError;
    this.accepted.push(safetyNumber);
  }

  async rejectIdentity(_user: string, _peer: string, safetyNumber: string): Promise<void> {
    if (this.decisionError !== null) throw this.decisionError;
    this.rejected.push(safetyNumber);
  }

  async safetyNumber(): Promise<string | null> {
    return '00000';
  }
}

export const sendFailure = (detail: ConstructorParameters<typeof SendError>[0]): Outcome => ({ error: new SendError(detail) });
