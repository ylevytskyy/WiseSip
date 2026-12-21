// The logic of the conversation screen and the composer (Swift MessengerKit/Chat/Conversation.swift): day groups,
// delivery marks, retry, the text the view localises, the header note and the banner. The view only draws what these return.
import { startOfDay, type ChatTarget } from './chatList';
import { type Chat, type ChatMessage, type ChatStore, deliveryState } from './models';

export type Side = 'leading' | 'trailing';
export type Mark = 'clock' | 'oneTick' | 'twoTicks' | 'warning';
/** Text the view shows: `key` is a key of the Chats table, `raw` is shown as it is, `keyCount` is a table format string given the count. */
export type Text =
  | { kind: 'key'; key: string }
  | { kind: 'raw'; text: string }
  | { kind: 'keyCount'; key: string; count: number };
export type Note = 'encrypted' | 'notAllEncrypted';
export type Banner = { kind: 'none' } | { kind: 'keyChanged'; safetyNumber: string };
/** What the app holds about a peer's key (Swift `PeerTrust`). */
export type PeerTrust = { kind: 'unknown' } | { kind: 'trusted'; safetyNumber: string } | { kind: 'keyChanged'; safetyNumber: string };

export interface Item {
  message: ChatMessage;
  side: Side;
}

export interface DayGroup {
  /** The start of the day. */
  day: number;
  items: Item[];
}

/** The stored text of the system row for a message that could not be decrypted (Swift `ChatService.undecryptableText`). */
export const undecryptableText = 'chat.undecryptable';
/** The most bytes of a text (Swift `textLimitBytes`). */
export const textLimitBytes = 548;
/** The text the Core takes on a UDP account whatever the short names (a copy of `E2E_TEXT_MAX_UDP`). */
export const udpTextLimitBytes = 192;

/** The reasons the app refuses a send before the SDK sees it (Swift `SendRefusal`); each is a `failure.*` key. */
const sendRefusals: readonly string[] = ['keyChangePending', 'endToEndOff', 'tooLong'];

/** The chat of `target`, or null before its first send (a chat is made by the first message). */
export function chatFor(target: ChatTarget, store: ChatStore): Chat | null {
  return store.chat(target.user, target.peer);
}

/**
 * Messages grouped by calendar day of `timeZone`, oldest day first, each day oldest message first. Outgoing sit on the
 * trailing side, incoming (and system rows) on the leading side.
 */
export function groups(messages: readonly ChatMessage[], timeZone: string): DayGroup[] {
  const sorted = messages.map((message, index) => ({ message, index })).sort((a, b) => a.message.date - b.message.date || a.index - b.index);
  const result: DayGroup[] = [];
  for (const { message } of sorted) {
    const day = startOfDay(message.date, timeZone);
    let group = result[result.length - 1];
    if (group?.day !== day) {
      group = { day, items: [] };
      result.push(group);
    }
    group.items.push({ message, side: message.outgoing && !message.isSystem ? 'trailing' : 'leading' });
  }
  return result;
}

/** The mark of an outgoing message; null for incoming and system rows. */
export function mark(message: ChatMessage): Mark | null {
  if (!message.outgoing || message.isSystem) return null;
  switch (deliveryState(message)) {
    case 'sending': return 'clock';
    case 'sent': return 'oneTick';
    case 'delivered': return 'twoTicks';
    case 'failed': return 'warning';
  }
}

/** Only a failed outgoing message offers "Retry" (the same rule as `ChatService.retry`). */
export function offersRetry(message: ChatMessage): boolean {
  return message.outgoing && !message.isSystem && deliveryState(message) === 'failed';
}

/** The text of a row: a system row's stored key becomes a table key, anything else is shown as stored. */
export function textOf(message: ChatMessage): Text {
  if (!message.isSystem || message.text !== undecryptableText) return { kind: 'raw', text: message.text };
  return message.repeatCount > 1
    ? { kind: 'keyCount', key: 'chat.undecryptable.many', count: message.repeatCount }
    : { kind: 'key', key: undecryptableText };
}

/** Known Core and SDK failure reasons (and the SDK's enum names) and the `failure.*` key that says each in words. */
const failureKeys: Record<string, string> = {
  'queue full': 'queueFull', 'no key bundle': 'noKeyBundle', 'no session with the new key': 'noSession',
  'the phone stopped': 'phoneStopped', stopped: 'phoneStopped',
  'the phone is not registered': 'notRegistered', notRegistered: 'notRegistered',
  'the message was refused': 'refused', timeout: 'timeout', invalidArgument: 'invalidArgument',
};

/** Why a failed message failed: a send refusal is a table key, any other reason is shown as stored. */
export function failure(message: ChatMessage): Text | null {
  if (!message.outgoing || deliveryState(message) !== 'failed' || message.failureReason === null) return null;
  const reason = message.failureReason;
  if (sendRefusals.includes(reason)) return { kind: 'key', key: `failure.${reason}` };
  const known = Object.hasOwn(failureKeys, reason) ? failureKeys[reason] : undefined;
  return known === undefined ? { kind: 'raw', text: reason } : { kind: 'key', key: `failure.${known}` };
}

/** "End-to-end encrypted" unless an incoming (non-system) message came unencrypted. */
export function noteFor(messages: readonly ChatMessage[]): Note {
  return messages.some((m) => !m.outgoing && !m.isSystem && !m.encrypted) ? 'notAllEncrypted' : 'encrypted';
}

/** The note's key in the Chats table. */
export function noteKey(note: Note): 'conv.note.encrypted' | 'conv.note.mixed' {
  return note === 'encrypted' ? 'conv.note.encrypted' : 'conv.note.mixed';
}

/** An incoming bubble that came without end-to-end encryption carries a "Not encrypted" mark. */
export function showsUnencryptedMark(message: ChatMessage): boolean {
  return !message.outgoing && !message.isSystem && !message.encrypted;
}

/** The note under the key-change banner for a refused decision; null when none was refused. */
export function keyChangeNote(reason: string | null): Text | null {
  if (reason === null) return null;
  return reason === 'invalidArgument' ? { kind: 'key', key: 'conv.keychange.refused' } : { kind: 'raw', text: reason };
}

export function banner(trust: PeerTrust): Banner {
  return trust.kind === 'keyChanged' ? { kind: 'keyChanged', safetyNumber: trust.safetyNumber } : { kind: 'none' };
}

/** The banners the screen draws for the peer, top to bottom (the view draws exactly these; the automation counts them). */
export function banners(trust: PeerTrust): Banner[] {
  const one = banner(trust);
  return one.kind === 'none' ? [] : [one];
}

export type Platform = 'macOS' | 'iOS';

/** What Return does in the composer: macOS sends (Shift-Return adds a line); iOS adds a line, the button sends. */
export function sendKeyAction(modifiers: { shift: boolean }, platform: Platform): 'send' | 'newline' {
  return platform === 'macOS' && !modifiers.shift ? 'send' : 'newline';
}

/** The composer's text rules: bytes, not characters (the account's limit). */
export class ComposerState {
  /** The counter shows past this many bytes (earlier for a limit below 548). */
  static readonly counterFromBytes = 500;
  /** The counter shows at the latest this many bytes before the limit. */
  static readonly counterMargin = 48;
  readonly bytes: number;

  constructor(
    readonly text: string,
    readonly limit: number = textLimitBytes,
  ) {
    this.bytes = new TextEncoder().encode(text).length;
  }

  /** Not all-blank and within the limit. */
  get canSend(): boolean {
    return this.text.trim() !== '' && this.bytes <= this.limit;
  }

  get isTooLong(): boolean {
    return this.bytes > this.limit;
  }

  /** Bytes left, negative past the limit; null before the counter shows (from 500 bytes, or 48 before a lower limit, so it never starts past the limit). */
  get bytesLeft(): number | null {
    return this.bytes > Math.min(ComposerState.counterFromBytes, this.limit - ComposerState.counterMargin) ? this.limit - this.bytes : null;
  }
}
