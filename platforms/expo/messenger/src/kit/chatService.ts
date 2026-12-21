// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/Chat/ChatService.swift.
import type { MessageId } from 'wisesip-expo/src/types';

import { type AppEvent, type ChatBackend, SendError, type SendRefusal } from './appEvent';
import { type PeerTrust, textLimitBytes, udpTextLimitBytes, undecryptableText } from './conversation';
import { type Chat, type ChatMessage, type ChatStore, deliveryState, newMessage } from './models';

/** The one writer of chats and their messages. Trust and early deliveries live in memory only. */
export class ChatService {
  /** The text a system row carries for an undecryptable message; the view localises it. */
  static readonly undecryptableText = undecryptableText;

  /**
   * What is held for the peer apart from pending key changes: unknown or trusted, never keyChanged. It is also what a
   * rejection or a refused decision goes back to (a rejection keeps the old identity). Keyed by `peerKey`.
   */
  private trusts = new Map<string, PeerTrust>();
  /** The safety numbers awaiting a decision per peer, oldest first (the Core holds one change per identity). */
  private pending = new Map<string, string[]>();
  /** Why the last decision for the peer was refused, until the next change or decision. */
  private failures = new Map<string, string>();
  /** Ids a `delivered` named before the receipt brought them, per account. */
  private earlyDelivered = new Map<string, Set<MessageId>>();
  private listeners = new Set<() => void>();

  constructor(
    private readonly backend: ChatBackend,
    private readonly store: ChatStore,
    private readonly now: () => number = Date.now,
  ) {}

  /**
   * Calls `listener` after every change this service makes (stored chats and messages, trust, pending key changes,
   * decision failures), so a view can redraw. Returns the unsubscribe function.
   */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  // Events

  handle(event: AppEvent): void {
    this.apply(event);
    this.changed();
  }

  private apply(event: AppEvent): void {
    switch (event.type) {
      case 'received': {
        const chat = this.chat(event.user, event.from);
        const date = this.now();
        this.store.addMessage(
          chat.id,
          newMessage({ outgoing: false, text: event.text, date, state: 'sent', encrypted: event.encrypted }),
        );
        this.store.updateChat({ ...chat, lastActivity: date, unread: chat.unread + 1 });
        break;
      }
      case 'undecryptable': {
        // A peer with no chat gets none (a stranger could otherwise fill the list); a known peer gets one row
        // that counts the events and keeps the last time.
        const chat = this.store.chat(event.user, event.peer);
        if (!chat) break;
        const date = this.now();
        const row = this.store
          .messages(chat.id)
          .find((m) => m.isSystem && m.text === ChatService.undecryptableText);
        if (row) this.store.updateMessage({ ...row, repeatCount: row.repeatCount + 1, date });
        else
          this.store.addMessage(
            chat.id,
            newMessage({ outgoing: false, text: ChatService.undecryptableText, date, state: 'sent', isSystem: true }),
          );
        this.store.updateChat({ ...chat, lastActivity: date });
        break;
      }
      case 'delivered':
        if (!this.markDelivered(event.user, event.id)) this.early(event.user).add(event.id);
        break;
      case 'trusted': {
        // Only the user's decision lifts a pending change.
        const key = peerKey(event.user, event.peer);
        if (!this.pending.has(key)) this.trusts.set(key, { kind: 'trusted', safetyNumber: event.safetyNumber });
        break;
      }
      case 'keyChanged': {
        const key = peerKey(event.user, event.peer);
        const list = this.pending.get(key) ?? [];
        if (!list.includes(event.safetyNumber)) this.pending.set(key, [...list, event.safetyNumber]);
        this.failures.delete(key);
        break;
      }
      case 'registration':
      case 'incoming':
      case 'callChanged':
        break;
    }
  }

  // Sending

  async send(text: string, peer: string, user: string): Promise<void> {
    const chat = this.chat(user, peer);
    const date = this.now();
    const message = this.store.addMessage(chat.id, newMessage({ outgoing: true, text, date, state: 'sending' }));
    this.store.updateChat({ ...chat, lastActivity: date });
    this.changed();
    await this.deliver(message, user, peer);
  }

  /** The most bytes a text may have on the account: less on a UDP account (the request must stay within 1300 bytes). */
  textLimit(user: string): number {
    const udp = this.store.profiles().find((p) => p.user === user)?.transportRaw === 'udp';
    return udp ? udpTextLimitBytes : textLimitBytes;
  }

  /** Sends a failed outgoing message again, as the same message; any other message is left alone. */
  async retry(message: ChatMessage): Promise<void> {
    const current = this.message(message.id);
    if (!current || !current.outgoing || current.isSystem || deliveryState(current) !== 'failed') return;
    const chat = this.store.chats('').find((c) => c.id === current.chatId);
    if (!chat) return;
    const sending: ChatMessage = { ...current, stateRaw: 'sending', coreID: null, failureReason: null };
    this.store.updateMessage(sending);
    this.changed();
    await this.deliver(sending, chat.accountUser, chat.peer);
  }

  private async deliver(message: ChatMessage, user: string, peer: string): Promise<void> {
    const limit = this.textLimit(user);
    if (utf8Length(message.text) > limit) return this.fail(message.id, refusal('tooLong'));
    if (this.trust(user, peer).kind === 'keyChanged') return this.fail(message.id, refusal('keyChangePending'));
    let id: MessageId;
    try {
      id = await this.backend.sendText(user, peer, message.text);
    } catch (error) {
      return this.fail(message.id, ChatService.reason(error, limit));
    }
    const delivered = this.early(user).delete(id);
    this.update(message.id, { coreID: id, stateRaw: delivered ? 'delivered' : 'sent' });
  }

  private static reason(error: unknown, limit: number): string {
    if (!(error instanceof SendError)) return error instanceof Error ? error.message : String(error);
    const detail = error.detail;
    switch (detail.kind) {
      case 'failed':
      case 'other':
        return detail.reason;
      case 'wrongState':
        // A pending key change was refused before the call, so any wrong state means the account has no E2E.
        return refusal('endToEndOff');
      case 'invalidArgument':
        // On a UDP account the Core also refuses a text whose request, with long names, would pass 1300 bytes.
        return limit < textLimitBytes ? refusal('tooLong') : 'invalidArgument';
    }
  }

  private fail(id: number, reason: string): void {
    this.update(id, { stateRaw: 'failed', failureReason: reason });
  }

  /**
   * Call once at launch, before any send: a message still `sending` was in flight when the app quit, and its outcome
   * will never be heard, so it becomes failed with the reason `appQuit` (Retry sends it again).
   */
  failInterruptedSends(): void {
    for (const chat of this.store.chats('')) {
      for (const message of this.store.messages(chat.id)) {
        if (message.stateRaw === 'sending')
          this.store.updateMessage({ ...message, stateRaw: 'failed', failureReason: refusal('appQuit') });
      }
    }
    this.changed();
  }

  /**
   * Drops what is held in memory for a removed account: its early deliveries and trust entries. A user added again
   * later starts clean (an old early id must not mark a new message delivered).
   */
  forget(user: string): void {
    this.earlyDelivered.delete(user);
    for (const map of [this.trusts, this.pending, this.failures]) {
      for (const key of [...map.keys()]) if (userOf(key) === user) map.delete(key);
    }
    this.changed();
  }

  // Trust

  /** The newest pending key change if there is one, else what is held. */
  trust(user: string, peer: string): PeerTrust {
    const key = peerKey(user, peer);
    const newest = this.pending.get(key)?.at(-1);
    if (newest !== undefined) return { kind: 'keyChanged', safetyNumber: newest };
    return this.trusts.get(key) ?? { kind: 'unknown' };
  }

  /** Every safety number awaiting a decision for the peer, oldest first. */
  pendingKeyChanges(user: string, peer: string): string[] {
    return [...(this.pending.get(peerKey(user, peer)) ?? [])];
  }

  /** Why the last decision for the peer was refused (the Core had no such change), null when none was. */
  keyChangeFailure(user: string, peer: string): string | null {
    return this.failures.get(peerKey(user, peer)) ?? null;
  }

  /** Accepts one pending key change: `safetyNumber`, or the newest when absent. Older ones stay pending. */
  acceptKeyChange(user: string, peer: string, safetyNumber?: string): Promise<void> {
    return this.decide(user, peer, safetyNumber, true);
  }

  /** Rejects one pending key change: `safetyNumber`, or the newest when absent. The old identity stays trusted. */
  rejectKeyChange(user: string, peer: string, safetyNumber?: string): Promise<void> {
    return this.decide(user, peer, safetyNumber, false);
  }

  private async decide(user: string, peer: string, safetyNumber: string | undefined, accept: boolean): Promise<void> {
    const key = peerKey(user, peer);
    const list = this.pending.get(key);
    const number = safetyNumber ?? list?.at(-1);
    if (!list || number === undefined || !list.includes(number)) return;
    try {
      if (accept) await this.backend.acceptIdentity(user, peer, number);
      else await this.backend.rejectIdentity(user, peer, number);
    } catch (error) {
      // The Core has no such change (a failed accept spends it): the app must not keep blocking the peer.
      if (!isInvalidArgument(error)) throw error;
      this.drop(key, number); // the Core may still hold the others
      this.failures.set(key, 'invalidArgument');
      this.changed();
      return;
    }
    this.failures.delete(key);
    if (accept) this.trusts.set(key, { kind: 'trusted', safetyNumber: number });
    this.drop(key, number);
    this.changed();
  }

  /** Removes `number` from the peer's pending list, as it is now (another event may have come during the decision). */
  private drop(key: string, number: string): void {
    const rest = (this.pending.get(key) ?? []).filter((n) => n !== number);
    if (rest.length === 0) this.pending.delete(key);
    else this.pending.set(key, rest);
  }

  // Reading

  markRead(chat: Chat): void {
    const current = this.store.chat(chat.accountUser, chat.peer);
    if (current) this.store.updateChat({ ...current, unread: 0 });
    this.changed();
  }

  // Contact

  /** Names the peer for the account (a chat is made when there is none yet); a blank name clears it. */
  setName(name: string, user: string, peer: string): void {
    const trimmed = name.trim();
    const value = trimmed === '' ? null : trimmed;
    if ((this.store.chat(user, peer)?.name ?? null) === value) return;
    this.store.updateChat({ ...this.chat(user, peer), name: value });
    this.changed();
  }

  // Store

  private early(user: string): Set<MessageId> {
    let ids = this.earlyDelivered.get(user);
    if (!ids) {
      ids = new Set();
      this.earlyDelivered.set(user, ids);
    }
    return ids;
  }

  private chat(user: string, peer: string): Chat {
    return this.store.chat(user, peer) ?? this.store.addChat({ accountUser: user, peer, lastActivity: this.now() });
  }

  /** The stored message with `id`, wherever it is; null when it is gone. */
  private message(id: number): ChatMessage | null {
    for (const chat of this.store.chats('')) {
      const found = this.store.messages(chat.id).find((m) => m.id === id);
      if (found) return found;
    }
    return null;
  }

  private update(id: number, fields: Partial<ChatMessage>): void {
    const current = this.message(id);
    if (current) this.store.updateMessage({ ...current, ...fields });
    this.changed();
  }

  private changed(): void {
    for (const listener of [...this.listeners]) listener();
  }

  /** Applies a delivery to a `sent` message of the account; false when there is none to change. */
  private markDelivered(user: string, id: MessageId): boolean {
    const sent = this.store
      .chats('')
      .filter((c) => c.accountUser === user)
      .flatMap((c) => this.store.messages(c.id))
      .filter((m) => m.coreID === id && deliveryState(m) === 'sent');
    for (const message of sent) this.store.updateMessage({ ...message, stateRaw: 'delivered' });
    return sent.length > 0;
  }
}

const refusal = (value: SendRefusal): string => value;

const encoder = new TextEncoder();
const utf8Length = (text: string): number => encoder.encode(text).length;

/** One map key per (account user, peer); a user never contains a newline. */
const peerKey = (user: string, peer: string): string => `${user}\n${peer}`;
const userOf = (key: string): string => key.slice(0, key.indexOf('\n'));

/**
 * A refusal because the Core had no such change: `wisesip-expo`'s `PhoneException('invalidArgument')` or a
 * `SendError` invalidArgument. Read by shape, not `instanceof`, so a copy of the module's class still counts.
 */
function isInvalidArgument(error: unknown): boolean {
  if (error instanceof SendError) return error.detail.kind === 'invalidArgument';
  return typeof error === 'object' && error !== null && (error as { error?: unknown }).error === 'invalidArgument';
}
