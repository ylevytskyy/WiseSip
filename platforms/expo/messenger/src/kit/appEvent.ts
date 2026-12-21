// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/Chat/AppEvent.swift: what the app's services hear,
// mapped from the SDK's events by the live adapter, and the chat backend the ChatService sends through.
import type { MessageId } from 'wisesip-expo/src/types';

// The text limits (`textLimitBytes`, `udpTextLimitBytes`) and `PeerTrust` live in ./conversation.

/** Swift `RegistrationState`. */
export type RegistrationState =
  | { kind: 'registering' }
  | { kind: 'registered' }
  | { kind: 'failed'; reason: string }
  | { kind: 'stopped' };

/** Swift `CallHandleID`: the identity of a call, made by the live adapter. */
export type CallHandleID = string;

/** Swift `CallPhase`. */
export type CallPhase =
  | { kind: 'ringing' }
  | { kind: 'connecting' }
  | { kind: 'active' }
  | { kind: 'ended'; answered: boolean };

/** Swift `AppEvent`. `user` is the account's user; `id` is the SDK's `MessageId`. */
export type AppEvent =
  | { type: 'registration'; user: string; state: RegistrationState }
  | { type: 'received'; user: string; from: string; text: string; encrypted: boolean }
  | { type: 'delivered'; user: string; id: MessageId }
  | { type: 'trusted'; user: string; peer: string; safetyNumber: string }
  | { type: 'keyChanged'; user: string; peer: string; safetyNumber: string }
  | { type: 'undecryptable'; user: string; peer: string }
  | { type: 'incoming'; user: string; call: CallHandleID }
  | { type: 'callChanged'; user: string; call: CallHandleID; phase: CallPhase };

/** Swift `SendError`: why the backend did not send a text. */
export type SendErrorDetail =
  | { kind: 'failed'; status?: number; reason: string }
  | { kind: 'wrongState' }
  | { kind: 'invalidArgument' }
  | { kind: 'other'; reason: string };

/** What `ChatBackend.sendText` rejects with. */
export class SendError extends Error {
  readonly detail: SendErrorDetail;

  constructor(detail: SendErrorDetail) {
    super(`The text was not sent: ${detail.kind}`);
    this.name = 'SendError';
    this.detail = detail;
  }
}

/** Swift `ChatBackend`. */
export interface ChatBackend {
  /** Resolves with the receipt's id; rejects with a `SendError`. */
  sendText(user: string, peer: string, text: string): Promise<MessageId>;
  /** Rejects as the SDK does (a `PhoneException('invalidArgument')` when the Core has no such change). */
  acceptIdentity(user: string, peer: string, safetyNumber: string): Promise<void>;
  rejectIdentity(user: string, peer: string, safetyNumber: string): Promise<void>;
  /** Null when none is known yet. */
  safetyNumber(user: string, peer: string): Promise<string | null>;
}

/**
 * Swift `SendRefusal`: why the app itself refused a send; stored as the message's `failureReason`. `appQuit` is new:
 * a message still sending when the app launched.
 */
export type SendRefusal = 'keyChangePending' | 'endToEndOff' | 'tooLong' | 'appQuit';
