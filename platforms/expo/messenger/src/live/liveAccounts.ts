// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/Live/LiveAccounts.swift: the only place that touches the
// phone (`WiseSipPhone & WiseSipMessaging`: the native module on iOS and Android, the simulated phone on the web and in
// Jest). It runs the phone's accounts, maps its events to `AppEvent` and sends the app's texts.
import {
  type Account, type AccountsOptions, type CallId, type CallInfo, type CallState, type IceServer, MessageFailure, type MessageEvent,
  type MessageId, PhoneException, type PhoneEvent, type PhoneId, phoneIdOf, type Registration, type WiseSipIce,
  type WiseSipMessaging, type WiseSipPhone,
} from 'wisesip-expo/src/types';

import type { AccountsControlling } from '../kit/accountService';
import { type AppEvent, type CallHandleID, type CallPhase, type ChatBackend, SendError, type RegistrationState } from '../kit/appEvent';
import { CallHandleMint } from '../kit/callHandles';

/** The phone the adapters drive; the simulated one has no ICE. */
export type MessengerPhone = WiseSipPhone & WiseSipMessaging & Partial<WiseSipIce>;

interface Added {
  phone: PhoneId;
  /** The `stateSaveFailed` of this add (only the latest add of an account is told). */
  stateSaveFailed: () => void;
}

/** A call the app knows, by its handle. */
interface Held {
  /** The mint's key: the phone's generation and the Core's call id (`<generation>|<CallId>`). */
  key: string;
  user: string;
  /** The newest snapshot (made up from the dial until the call's first event). */
  info: CallInfo;
}

export class LiveAccounts implements AccountsControlling, ChatBackend {
  /** The added accounts by user. */
  private added = new Map<string, Added>();
  /**
   * The generation of each phone id, raised by every add. The Core numbers calls from 1 for each phone, so a call id of a
   * removed and re-added account can come again: the generation keeps their handles apart. (Swift keys by the `Call`
   * object; JS events carry only ids.)
   */
  private generations = new Map<PhoneId, number>();
  private nextGeneration = 0;
  private calls = new Map<CallHandleID, Held>();
  private answered = new Set<CallHandleID>();
  private mint = new CallHandleMint<string>();
  private unsubscribe: (() => void) | null = null;

  constructor(readonly phone: MessengerPhone) {}

  /** Swift `init(media:)`: makes the phone's `Accounts`. */
  static async create(phone: MessengerPhone, options: AccountsOptions): Promise<LiveAccounts> {
    await phone.createAccounts(options);
    return new LiveAccounts(phone);
  }

  // AccountsControlling

  async add(account: Account, namespace: string, stateSaveFailed: () => void): Promise<{ newIdentity: boolean }> {
    const phone = phoneIdOf(account);
    // Known before the add is sent: its events can come before the add resolves.
    this.nextGeneration += 1;
    this.generations.set(phone, this.nextGeneration);
    const entry: Added = { phone, stateSaveFailed };
    this.added.set(account.user, entry);
    try {
      const { newIdentity } = await this.phone.addWithEndToEnd(account, namespace);
      return { newIdentity };
    } catch (error) {
      if (this.added.get(account.user) === entry) this.added.delete(account.user);
      throw error;
    }
  }

  async setIceServers(user: string, servers: IceServer[]): Promise<void> {
    const entry = this.added.get(user);
    if (!entry) throw new PhoneException('invalidArgument');
    if (!this.phone.setIceServers) throw new PhoneException('unsupported');
    await this.phone.setIceServers(entry.phone, servers);
  }

  async remove(user: string): Promise<void> {
    const entry = this.added.get(user);
    if (!entry) return;
    await this.phone.remove(entry.phone);
    if (this.added.get(user) === entry) this.added.delete(user);
    this.dropCalls(user);
  }

  async forgetEndToEnd(namespace: string, user: string): Promise<void> {
    await this.phone.forgetEndToEnd(namespace, user);
  }

  /** Stops every phone; the loop of `run` ends after the events the stop caused. Await it before the app goes. */
  async stop(): Promise<void> {
    try {
      await this.phone.stop();
    } finally {
      this.unsubscribe?.();
      this.unsubscribe = null;
    }
  }

  // Events

  /** The one loop over the phone's events: each, mapped, goes to `handle`, until `stop()`. Returns the way to leave it early. */
  run(handle: (event: AppEvent) => void): () => void {
    const unsubscribe = this.phone.subscribe((event) => {
      const mapped = this.map(event);
      if (mapped) handle(mapped);
    });
    this.unsubscribe = unsubscribe;
    return unsubscribe;
  }

  map(event: PhoneEvent): AppEvent | null {
    const user = this.userOf(event.account);
    switch (event.type) {
      case 'registration':
        if (event.registration.kind === 'stopped') this.dropCalls(user);
        return { type: 'registration', user, state: LiveAccounts.state(event.registration) };
      case 'incoming':
        return { type: 'incoming', user, call: this.remember(event.call, user) };
      case 'call':
        return this.changed(event.call, user);
      case 'mode':
        return null;
      case 'message':
        if (event.message.kind === 'stateSaveFailed') {
          // The native side has stopped the account already; only the account's latest add hears it.
          const entry = this.added.get(user);
          if (entry?.phone === event.account) entry.stateSaveFailed();
          return null;
        }
        return LiveAccounts.mapMessage(event.message, user);
    }
  }

  private changed(call: CallInfo, user: string): AppEvent {
    const id = this.remember(call, user);
    const phase = LiveAccounts.phase(call.state, this.answered.has(id));
    if (phase.kind === 'active') this.answered.add(id);
    return { type: 'callChanged', user, call: id, phase };
  }

  /** The handle of a call; its snapshot becomes the newest. */
  remember(call: CallInfo, user: string): CallHandleID {
    const key = `${this.generations.get(call.account) ?? 0}|${call.id}`;
    const id = this.mint.handle(key, user);
    this.calls.set(id, { key, user, info: call });
    return id;
  }

  /** The call has ended and no screen shows it any more. Until then it is kept: its screen shows why it ended. */
  release(id: CallHandleID): void {
    const held = this.calls.get(id);
    if (held) {
      this.calls.delete(id);
      this.mint.forget(held.key);
    }
    this.answered.delete(id);
  }

  /** The newest snapshot of a call the app knows (null once released). */
  callInfo(id: CallHandleID): CallInfo | null {
    return this.calls.get(id)?.info ?? null;
  }

  /** How many calls the adapter holds. */
  get heldCalls(): number {
    return this.mint.count;
  }

  /** The phone id of an added user. */
  phoneOf(user: string): PhoneId | null {
    return this.added.get(user)?.phone ?? null;
  }

  /** A phone that went without `ended` events leaves no call in memory. */
  private dropCalls(user: string): void {
    for (const id of this.mint.forgetCalls(user)) {
      this.calls.delete(id);
      this.answered.delete(id);
    }
  }

  private userOf(phone: PhoneId): string {
    for (const [user, entry] of this.added) if (entry.phone === phone) return user;
    // A removed account's late event: its phone id is `user@domain`.
    const at = phone.lastIndexOf('@');
    return at < 0 ? phone : phone.slice(0, at);
  }

  private static state(registration: Registration): RegistrationState {
    switch (registration.kind) {
      case 'registering': return { kind: 'registering' };
      case 'registered': return { kind: 'registered' };
      case 'failed': return { kind: 'failed', reason: registration.reason };
      case 'lost': return { kind: 'failed', reason: registration.reason };
      case 'stopped': return { kind: 'stopped' };
    }
  }

  private static phase(state: CallState, answered: boolean): CallPhase {
    switch (state) {
      case 'calling': return { kind: 'connecting' };
      case 'ringing':
      case 'incoming': return { kind: 'ringing' };
      case 'active': return { kind: 'active' };
      case 'ended': return { kind: 'ended', answered };
    }
  }

  /** `1002` from `sip:1002@host`, `sips:1002@host;x=y`, `<sip:1002@host>` and `1002@host`. */
  static user(address: string): string {
    let text = address.startsWith('<') ? address.slice(1) : address;
    for (const scheme of ['sips:', 'sip:']) if (text.toLowerCase().startsWith(scheme)) text = text.slice(scheme.length);
    const end = text.search(/[@;>]/);
    return end < 0 ? text : text.slice(0, end);
  }

  private static mapMessage(event: Exclude<MessageEvent, { kind: 'stateSaveFailed' }>, user: string): AppEvent | null {
    switch (event.kind) {
      case 'received':
        // A message whose content is no text (the module gives it an empty text): nothing to show.
        if (event.text === '') return null;
        return { type: 'received', user, from: LiveAccounts.user(event.from), text: event.text, encrypted: event.encrypted };
      case 'delivered':
        return { type: 'delivered', user, id: event.id };
      case 'trusted':
        return { type: 'trusted', user, peer: LiveAccounts.user(event.peer), safetyNumber: event.safetyNumber };
      case 'keyChanged':
        return { type: 'keyChanged', user, peer: LiveAccounts.user(event.peer), safetyNumber: event.safetyNumber };
      case 'undecryptable':
        return { type: 'undecryptable', user, peer: LiveAccounts.user(event.peer) };
    }
  }

  // ChatBackend

  async sendText(user: string, peer: string, text: string): Promise<MessageId> {
    const phone = this.phoneOf(user);
    if (phone === null) throw new SendError({ kind: 'invalidArgument' });
    try {
      return await this.phone.sendText(phone, peer, text);
    } catch (error) {
      throw LiveAccounts.sendError(error);
    }
  }

  private static sendError(error: unknown): SendError {
    if (error instanceof MessageFailure) {
      return new SendError(error.status === undefined
        ? { kind: 'failed', reason: error.reason }
        : { kind: 'failed', status: error.status, reason: error.reason });
    }
    if (error instanceof PhoneException) {
      if (error.error === 'wrongState') return new SendError({ kind: 'wrongState' });
      if (error.error === 'invalidArgument') return new SendError({ kind: 'invalidArgument' });
      return new SendError({ kind: 'other', reason: error.error });
    }
    // Only the type: an error's message could quote the text.
    return new SendError({ kind: 'other', reason: error instanceof Error ? error.name : typeof error });
  }

  private phoneFor(user: string): PhoneId {
    const phone = this.phoneOf(user);
    if (phone === null) throw new PhoneException('invalidArgument');
    return phone;
  }

  async acceptIdentity(user: string, peer: string, safetyNumber: string): Promise<void> {
    await this.phone.acceptIdentity(this.phoneFor(user), peer, safetyNumber);
  }

  async rejectIdentity(user: string, peer: string, safetyNumber: string): Promise<void> {
    await this.phone.rejectIdentity(this.phoneFor(user), peer, safetyNumber);
  }

  async safetyNumber(user: string, peer: string): Promise<string | null> {
    return this.phone.safetyNumber(this.phoneFor(user), peer);
  }

  // For LiveCalls

  /** Swift `startCall`: the call at once, so the call screen shows while it connects. */
  async startCall(user: string, peer: string, video: boolean): Promise<CallHandleID> {
    const phone = this.phoneFor(user);
    const callId: CallId = await this.phone.startCall(phone, peer, video);
    const known = this.findHeld(phone, callId);
    if (known !== null) return known;
    return this.remember({
      id: callId, account: phone, direction: 'outgoing', remote: peer, sipCallId: '', state: 'calling', end: null,
      hasVideo: video, isOnHold: false, isRemoteOnHold: false, mode: 'idle',
      audioPath: 'normal', videoPath: 'normal',
    }, user);
  }

  private findHeld(phone: PhoneId, callId: CallId): CallHandleID | null {
    const key = `${this.generations.get(phone) ?? 0}|${callId}`;
    for (const [id, held] of this.calls) if (held.key === key) return id;
    return null;
  }
}
