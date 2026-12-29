/**
 * The messenger's simulated phone: the JS surface of wisesip-expo (`WiseSipPhone & WiseSipMessaging`, `wisesip-expo/src/types`)
 * with no network, no Core and no real time. The web build and Jest run the app on it; the live adapters cannot tell it
 * from the native module. (The softphone sample has its own simulator; this one is the messenger's.)
 *
 * What it does:
 * - Accounts: an account is its user and domain (`PhoneId`); an added one registers after `registerDelayMs` (its first
 *   state, registering, is not announced); removing it ends its calls (`phoneStopped`), then stops its registration. Before
 *   `createAccounts` and after `stop` every command rejects `stopped`.
 * - The network is the phone itself: a text or a call to a user that is one of its accounts reaches that account; any other
 *   user is a simulated peer, which takes texts and answers calls. The hooks `receiveText`, `undecryptable`, `ring`,
 *   `farEndHangUp` and `rekey` play the peers' side.
 * - End-to-end text: an identity per account (per namespace and user, until `forgetEndToEnd`) and per peer (until `rekey`).
 *   The first text between two identities makes each side trust the other (`trusted`, one safety number for both); a
 *   changed identity gives `keyChanged` once and blocks sends to it (`wrongState`) until `acceptIdentity`. A text resolves
 *   its id at once; the far end receives it and the sender hears `delivered` after `deliverDelayMs`, in that order:
 *   received, trusted (receiver, then sender, first contact only), delivered. Texts over 548 UTF-8 bytes are refused.
 * - Calls: one call at a time (two legs when both ends are its accounts); a second dial rejects `busy`. Modes are not
 *   announced (the messenger has one call at a time). `merge`, `split` and `focus` reject `unsupported`.
 * - Events go out in order through the injected scheduler, never inside the command that caused them.
 */
import {
  type Account, type AccountsOptions, type CallEnd, type CallEndKind, type CallId, type CallInfo, type CallState,
  type CallStats, type Direction, MessageFailure, type MessageEvent, type MessageId, PhoneException, type PhoneError,
  type PhoneErrorCode, type PhoneEvent, type PhoneId, phoneIdOf, type PhoneListener, type WiseSipMessaging,
  type WiseSipPhone,
} from 'wisesip-expo/src/types';

/** Runs `action` once, `ms` later; returns the way to cancel it. */
export type Schedule = (ms: number, action: () => void) => () => void;

export const systemSchedule: Schedule = (ms, action) => {
  const handle = setTimeout(action, ms);
  return () => clearTimeout(handle);
};

/** A clock and a scheduler that move only by `advance`; due actions run in time order, those they schedule too. */
export class ManualTime {
  private time: number;
  private sequence = 0;
  private waiting: { seq: number; at: number; action: () => void }[] = [];

  constructor(start = 0) {
    this.time = start;
  }

  readonly now = (): number => this.time;

  readonly schedule: Schedule = (ms, action) => {
    const entry = { seq: ++this.sequence, at: this.time + Math.max(0, ms), action };
    this.waiting.push(entry);
    return () => {
      this.waiting = this.waiting.filter((w) => w !== entry);
    };
  };

  advance(ms: number): void {
    const target = this.time + ms;
    for (;;) {
      let next: (typeof this.waiting)[number] | undefined;
      for (const w of this.waiting) if (w.at <= target && (!next || w.at < next.at || (w.at === next.at && w.seq < next.seq))) next = w;
      if (!next) break;
      const due = next;
      this.waiting = this.waiting.filter((w) => w !== due);
      this.time = Math.max(this.time, due.at);
      due.action();
    }
    this.time = target;
  }
}

export interface SimulatedOptions {
  /** Milliseconds since 1970. */
  now?: () => number;
  schedule?: Schedule;
  /** From an add to its registration. */
  registerDelayMs?: number;
  /** From a send to the far end's receipt and the sender's `delivered`. */
  deliverDelayMs?: number;
  /** From a dial to the far end's ringing. */
  ringDelayMs?: number;
  /** From a simulated peer's ringing to its answer. */
  answerDelayMs?: number;
  /** A simulated peer answers a dialled call (else it rings until hung up). */
  farEndAnswers?: boolean;
}

/** The Core's E2E text limit in UTF-8 bytes (`E2E_TEXT_MAX`). */
const textLimitBytes = 548;
const expires = 3600;

interface SimAccount {
  phone: PhoneId;
  account: Account;
  /** The identity key of its end-to-end store (`<namespace>\n<user>`); null for a plain `add`. */
  store: string | null;
  registered: boolean;
  nextId: number;
  cancels: (() => void)[];
}

interface Leg {
  info: CallInfo;
  /** The other leg when both ends are accounts of this phone. */
  other: Leg | null;
  activeAt: number | null;
  cancels: (() => void)[];
}

/** Five-digit groups from a seed (FNV-1a over the text, stepped): the same for both ends of a pair. */
function safetyNumberOf(a: string, b: string): string {
  const seed = [a, b].sort().join('|');
  let hash = 0x811c9dc5;
  const groups: string[] = [];
  for (let group = 0; group < 12; group += 1) {
    for (const ch of `${seed}#${group}`) {
      hash ^= ch.codePointAt(0) ?? 0;
      hash = Math.imul(hash, 0x01000193) >>> 0;
    }
    groups.push(String(hash % 100_000).padStart(5, '0'));
  }
  return groups.join(' ');
}

const userOf = (address: string): string => {
  let text = address.startsWith('<') ? address.slice(1) : address;
  for (const scheme of ['sips:', 'sip:']) if (text.toLowerCase().startsWith(scheme)) text = text.slice(scheme.length);
  const end = text.search(/[@;>]/);
  return end < 0 ? text : text.slice(0, end);
};

const bytes = (text: string): number => new TextEncoder().encode(text).length;

export class SimulatedPhone implements WiseSipPhone, WiseSipMessaging {
  private readonly now: () => number;
  private readonly schedule: Schedule;
  private readonly registerDelayMs: number;
  private readonly deliverDelayMs: number;
  private readonly ringDelayMs: number;
  private readonly answerDelayMs: number;
  private readonly farEndAnswers: boolean;

  private open = false;
  private accounts: SimAccount[] = [];
  private listeners = new Set<PhoneListener>();
  /** The call's legs (empty: no call). */
  private legs: Leg[] = [];
  private sipCalls = 0;
  private muted = new Map<PhoneId, boolean>();
  private cameras = new Map<PhoneId, boolean>();

  /** The identity of each end-to-end store and each peer (`peer:<user>`): a number that only grows. */
  private identities = new Map<string, number>();
  private nextIdentity = 0;
  /** What a store trusts of a peer: `<store>\n<peer user>` → identity. */
  private trust = new Map<string, number>();
  /** A changed identity awaiting a decision, by the same key: the identity and its safety number. */
  private pending = new Map<string, { identity: number; safetyNumber: string }>();

  constructor(options: SimulatedOptions = {}) {
    this.now = options.now ?? Date.now;
    this.schedule = options.schedule ?? systemSchedule;
    this.registerDelayMs = options.registerDelayMs ?? 300;
    this.deliverDelayMs = options.deliverDelayMs ?? 200;
    this.ringDelayMs = options.ringDelayMs ?? 500;
    this.answerDelayMs = options.answerDelayMs ?? 1500;
    this.farEndAnswers = options.farEndAnswers ?? true;
  }

  // Events

  subscribe(listener: PhoneListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private emit(event: PhoneEvent): void {
    this.schedule(0, () => {
      for (const listener of [...this.listeners]) listener(event);
    });
  }

  private message(phone: PhoneId, message: MessageEvent): void {
    this.emit({ type: 'message', account: phone, message });
  }

  // Accounts

  private ready(): void {
    if (!this.open) throw new PhoneException('stopped');
  }

  async createAccounts(_options: AccountsOptions): Promise<void> {
    if (this.open) throw new PhoneException('invalidArgument');
    this.open = true;
  }

  async stop(): Promise<PhoneError | null> {
    if (!this.open) return null;
    for (const account of [...this.accounts]) this.drop(account);
    this.open = false;
    return null;
  }

  async list(): Promise<Account[]> {
    this.ready();
    return this.accounts.map((a) => ({ ...a.account }));
  }

  async calls(): Promise<CallInfo[]> {
    this.ready();
    return this.legs.filter((leg) => leg.info.state !== 'ended').map((leg) => ({ ...leg.info }));
  }

  async add(account: Account): Promise<PhoneId> {
    return this.start(account, null);
  }

  async addWithEndToEnd(account: Account, namespace: string): Promise<{ phone: PhoneId; newIdentity: boolean }> {
    const store = `${namespace}\n${account.user}`;
    const phone = this.start(account, store);
    if (!this.identities.has(store)) this.identities.set(store, ++this.nextIdentity);
    // The key and its state live together here, so a new key never meets an old state.
    return { phone, newIdentity: false };
  }

  private start(account: Account, store: string | null): PhoneId {
    this.ready();
    const phone = phoneIdOf(account);
    if (this.accounts.some((a) => a.phone === phone)) throw new PhoneException('invalidArgument');
    const sim: SimAccount = { phone, account: { ...account }, store, registered: false, nextId: 0, cancels: [] };
    this.accounts.push(sim);
    sim.cancels.push(this.schedule(this.registerDelayMs, () => {
      sim.registered = true;
      this.emit({ type: 'registration', account: phone, registration: { kind: 'registered', expires } });
    }));
    return phone;
  }

  async remove(phone: PhoneId): Promise<void> {
    this.ready();
    const sim = this.accounts.find((a) => a.phone === phone);
    if (sim) this.drop(sim);
  }

  private drop(sim: SimAccount): void {
    sim.cancels.forEach((cancel) => cancel());
    for (const leg of this.legs.filter((l) => l.info.account === sim.phone)) this.end(leg, 'phoneStopped', 'remoteHangup');
    this.accounts = this.accounts.filter((a) => a !== sim);
    this.emit({ type: 'registration', account: sim.phone, registration: { kind: 'stopped' } });
  }

  async forgetEndToEnd(namespace: string, user: string): Promise<void> {
    const store = `${namespace}\n${user}`;
    this.identities.delete(store);
    for (const map of [this.trust, this.pending]) for (const key of [...map.keys()]) if (key.startsWith(`${store}\n`)) map.delete(key);
  }

  private find(phone: PhoneId): SimAccount {
    this.ready();
    const sim = this.accounts.find((a) => a.phone === phone);
    if (!sim) throw new PhoneException('invalidArgument');
    return sim;
  }

  /** The registered account of `user` (the network's view: a user is reached by its user part). */
  private local(user: string): SimAccount | null {
    return this.accounts.find((a) => a.account.user === user) ?? null;
  }

  private address(user: string, at: SimAccount): string {
    return `sip:${user}@${at.account.domain}`;
  }

  // End-to-end identities

  /** The identity a user shows now: its account's store, else a simulated peer's own. */
  private identityOf(user: string): number {
    const store = this.local(user)?.store;
    const key = store ?? `peer:${user}`;
    let identity = this.identities.get(key);
    if (identity === undefined) {
      identity = ++this.nextIdentity;
      this.identities.set(key, identity);
    }
    return identity;
  }

  /** The peer plays a new key (a reinstall). For an account of this phone, its store gets the new identity. */
  rekey(user: string): void {
    const key = this.local(user)?.store ?? `peer:${user}`;
    this.identities.set(key, ++this.nextIdentity);
  }

  /**
   * What `sim` makes of `peer`'s current identity: `trusted` on first contact, `keyChanged` for a new identity (once),
   * `known` when it is the trusted one, `pending` while a change awaits a decision.
   */
  private meet(sim: SimAccount, peer: string): { kind: 'trusted' | 'keyChanged' | 'known' | 'pending'; safetyNumber: string } {
    const store = sim.store as string;
    const key = `${store}\n${peer}`;
    const identity = this.identityOf(peer);
    const safetyNumber = safetyNumberOf(`${this.identities.get(store)}`, `${identity}`);
    const trusted = this.trust.get(key);
    if (trusted === undefined) {
      this.trust.set(key, identity);
      return { kind: 'trusted', safetyNumber };
    }
    if (trusted === identity) return { kind: 'known', safetyNumber };
    if (this.pending.get(key)?.identity === identity) return { kind: 'pending', safetyNumber };
    this.pending.set(key, { identity, safetyNumber });
    return { kind: 'keyChanged', safetyNumber };
  }

  private told(sim: SimAccount, peer: string, met: ReturnType<SimulatedPhone['meet']>): void {
    if (met.kind === 'trusted' || met.kind === 'keyChanged')
      this.message(sim.phone, { kind: met.kind, peer: this.address(peer, sim), safetyNumber: met.safetyNumber });
  }

  // Texts

  async sendText(phone: PhoneId, to: string, text: string): Promise<MessageId> {
    const sim = this.find(phone);
    if (sim.store === null) throw new PhoneException('wrongState');
    if (!sim.registered) throw new PhoneException('notRegistered');
    if (text === '' || bytes(text) > textLimitBytes) throw new PhoneException('invalidArgument');
    const peer = userOf(to);
    const receiver = this.local(peer);
    if (receiver && !receiver.registered) throw new MessageFailure('Temporarily Unavailable', 480);
    const met = this.meet(sim, peer);
    if (met.kind === 'keyChanged' || met.kind === 'pending') {
      this.told(sim, peer, met);
      throw new PhoneException('wrongState');
    }
    sim.nextId += 1;
    const id: MessageId = `${phone}/${sim.nextId}`;
    const me = sim.account.user;
    sim.cancels.push(this.schedule(this.deliverDelayMs, () => {
      if (receiver) this.receive(receiver, me, text, true);
      this.told(sim, peer, met);
      this.message(phone, { kind: 'delivered', id });
    }));
    return id;
  }

  private receive(sim: SimAccount, from: string, text: string, encrypted: boolean): void {
    if (encrypted && sim.store === null) {
      this.message(sim.phone, { kind: 'undecryptable', peer: this.address(from, sim) });
      return;
    }
    this.message(sim.phone, { kind: 'received', from: this.address(from, sim), text, encrypted });
    if (encrypted) this.told(sim, from, this.meet(sim, from));
  }

  async acceptIdentity(phone: PhoneId, peer: string, safetyNumber: string): Promise<void> {
    const key = this.decided(phone, peer, safetyNumber);
    this.trust.set(key, (this.pending.get(key) as { identity: number }).identity);
    this.pending.delete(key);
  }

  async rejectIdentity(phone: PhoneId, peer: string, safetyNumber: string): Promise<void> {
    // The old identity stays trusted: the peer's new one is met as a change again.
    this.pending.delete(this.decided(phone, peer, safetyNumber));
  }

  /** The key of the pending change the decision names; `invalidArgument` when there is none with that number. */
  private decided(phone: PhoneId, peer: string, safetyNumber: string): string {
    const sim = this.find(phone);
    const key = `${sim.store}\n${userOf(peer)}`;
    if (sim.store === null || this.pending.get(key)?.safetyNumber !== safetyNumber) throw new PhoneException('invalidArgument');
    return key;
  }

  async safetyNumber(phone: PhoneId, peer: string): Promise<string | null> {
    const sim = this.find(phone);
    if (sim.store === null) return null;
    const trusted = this.trust.get(`${sim.store}\n${userOf(peer)}`);
    return trusted === undefined ? null : safetyNumberOf(`${this.identities.get(sim.store)}`, `${trusted}`);
  }

  // The peers' side

  /** A simulated peer texts the account of `toUser`. */
  receiveText(fromUser: string, toUser: string, text: string, { encrypted = true }: { encrypted?: boolean } = {}): void {
    const sim = this.local(toUser);
    if (sim?.registered) this.receive(sim, fromUser, text, encrypted);
  }

  /** A simulated peer's text that the account of `toUser` cannot decrypt. */
  undecryptable(fromUser: string, toUser: string): void {
    const sim = this.local(toUser);
    if (sim?.registered) this.message(sim.phone, { kind: 'undecryptable', peer: this.address(fromUser, sim) });
  }

  /** A simulated peer calls the account of `toUser`; null when it is not registered or a call is on. */
  ring(fromUser: string, toUser: string, video: boolean): CallId | null {
    const sim = this.local(toUser);
    if (!sim?.registered || this.legs.length > 0) return null;
    const leg = this.leg(sim, 'incoming', this.address(fromUser, sim), 'incoming', video);
    this.legs = [leg];
    this.emit({ type: 'incoming', account: sim.phone, call: { ...leg.info } });
    return leg.info.id;
  }

  /** The simulated peer of the call hangs up (an account of this phone hangs up with `hangUp`). */
  farEndHangUp(): void {
    const leg = this.legs.find((l) => l.other === null && l.info.state !== 'ended');
    if (leg) this.end(leg, 'remoteHangup', 'remoteHangup');
  }

  // Calls

  private leg(sim: SimAccount, direction: Direction, remote: string, state: CallState, video: boolean): Leg {
    sim.nextId += 1;
    this.sipCalls += 1;
    return {
      info: {
        id: `${sim.phone}/c${sim.nextId}`, account: sim.phone, direction, remote, sipCallId: `sim-${this.sipCalls}@sim`, state,
        end: null, hasVideo: video, isOnHold: false, isRemoteOnHold: false, mode: 'idle',
        audioPath: 'normal', videoPath: 'normal',
      },
      other: null,
      activeAt: null,
      cancels: [],
    };
  }

  private changed(leg: Leg, fields: Partial<CallInfo>): void {
    leg.info = { ...leg.info, ...fields };
    if (fields.state === 'active') leg.activeAt = this.now();
    this.emit({ type: 'call', account: leg.info.account, call: { ...leg.info } });
  }

  async startCall(phone: PhoneId, target: string, video: boolean): Promise<CallId> {
    const sim = this.find(phone);
    if (!sim.registered) throw new PhoneException('notRegistered');
    if (this.legs.length > 0) throw new PhoneException('busy');
    const peer = userOf(target);
    const caller = this.leg(sim, 'outgoing', this.address(peer, sim), 'calling', video);
    this.legs = [caller];
    this.emit({ type: 'call', account: phone, call: { ...caller.info } });
    caller.cancels.push(this.schedule(this.ringDelayMs, () => {
      const callee = this.local(peer);
      if (callee && callee !== sim) {
        if (!callee.registered) return this.end(caller, 'notFound', 'notFound', [404, 'Not Found']);
        const leg = this.leg(callee, 'incoming', this.address(sim.account.user, callee), 'incoming', video);
        leg.other = caller;
        caller.other = leg;
        this.legs.push(leg);
        this.emit({ type: 'incoming', account: callee.phone, call: { ...leg.info } });
        this.changed(caller, { state: 'ringing' });
        return;
      }
      this.changed(caller, { state: 'ringing' });
      if (this.farEndAnswers)
        caller.cancels.push(this.schedule(this.answerDelayMs, () => this.changed(caller, { state: 'active' })));
    }));
    return caller.info.id;
  }

  private live(call: CallId): Leg {
    this.ready();
    const leg = this.legs.find((l) => l.info.id === call && l.info.state !== 'ended');
    if (!leg) throw new PhoneException('noSuchCall');
    return leg;
  }

  async answer(call: CallId, video: boolean): Promise<void> {
    const leg = this.live(call);
    if (leg.info.state !== 'incoming') throw new PhoneException('wrongState');
    const hasVideo = video && leg.info.hasVideo;
    this.changed(leg, { state: 'active', hasVideo });
    if (leg.other) this.changed(leg.other, { state: 'active', hasVideo });
  }

  async decline(call: CallId): Promise<void> {
    const leg = this.live(call);
    if (leg.info.state !== 'incoming') throw new PhoneException('wrongState');
    this.end(leg, 'localDeclined', 'declined', [603, 'Decline']);
  }

  async hangUp(call: CallId): Promise<void> {
    const leg = this.live(call);
    this.end(leg, 'localHangup', leg.other?.info.state === 'incoming' ? 'cancelled' : 'remoteHangup');
  }

  /** Ends `leg` with `kind` and its other leg (if any) with `otherKind`; `refusal` is the SIP status that ended it. */
  private end(leg: Leg, kind: CallEndKind, otherKind: CallEndKind, refusal?: [number, string]): void {
    for (const [target, why] of [[leg, kind], [leg.other, otherKind]] as const) {
      if (!target || target.info.state === 'ended') continue;
      target.cancels.forEach((cancel) => cancel());
      const end: CallEnd = { kind: why, sipStatus: refusal?.[0] ?? null, reason: refusal?.[1] ?? why, report: '' };
      this.changed(target, { state: 'ended', end });
    }
    this.legs = this.legs.filter((l) => l.info.state !== 'ended');
  }

  async hold(call: CallId): Promise<void> {
    this.onHold(call, true);
  }

  async resume(call: CallId): Promise<void> {
    this.onHold(call, false);
  }

  private onHold(call: CallId, held: boolean): void {
    const leg = this.live(call);
    if (leg.info.state !== 'active') throw new PhoneException('wrongState');
    this.changed(leg, { isOnHold: held });
    if (leg.other) this.changed(leg.other, { isRemoteOnHold: held });
  }

  async sendDtmf(call: CallId, digits: string): Promise<void> {
    const leg = this.live(call);
    if (!/^[0-9*#A-D]+$/.test(digits)) throw new PhoneException('invalidArgument');
    if (leg.info.state !== 'active') throw new PhoneException('wrongState');
  }

  async merge(_calls: CallId[]): Promise<void> {
    this.refuse('unsupported');
  }

  async split(_call: CallId): Promise<void> {
    this.refuse('unsupported');
  }

  async focus(_call: CallId): Promise<void> {
    this.refuse('unsupported');
  }

  private refuse(code: PhoneErrorCode): never {
    this.ready();
    throw new PhoneException(code);
  }

  async setMuted(phone: PhoneId, muted: boolean): Promise<void> {
    this.find(phone);
    this.muted.set(phone, muted);
  }

  async setCameraEnabled(phone: PhoneId, enabled: boolean): Promise<void> {
    this.find(phone);
    this.cameras.set(phone, enabled);
  }

  /** Counters as if 50 audio and 15 video packets a second flowed both ways since the answer. */
  async stats(call: CallId): Promise<CallStats | null> {
    this.ready();
    const leg = this.legs.find((l) => l.info.id === call);
    if (!leg || leg.info.state !== 'active' || leg.activeAt === null) return null;
    const durationMs = Math.max(0, this.now() - leg.activeAt);
    const audio = Math.floor(durationMs / 20);
    const frames = leg.info.hasVideo ? Math.floor((durationMs * 15) / 1000) : 0;
    return {
      hasVideo: leg.info.hasVideo, durationMs, audioRtpSent: audio, audioRtpReceived: audio, audioRtpLost: 0,
      videoRtpSent: frames, videoRtpReceived: frames, videoFramesEncoded: frames, videoFramesDecoded: frames,
      videoKeyframesSent: frames > 0 ? 1 : 0, videoPliSent: 0, videoPliReceived: 0, videoBytesSent: frames * 800,
    };
  }
}
