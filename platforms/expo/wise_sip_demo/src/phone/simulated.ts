/**
 * The simulated phone: a WiseSipPhone (types.ts) that needs no network, no Core and no real time. It is what Jest and the web
 * build run PhoneModel over until the native module exists.
 *
 * What it copies from the SDKs, and from where:
 * - Accounts: an account is its user and domain (Accounts.swift phone(for:)); events name the account; a ringing call's first
 *   event is "incoming", later changes are "call" events; removing a phone ends its calls; after stop() every command is
 *   refused with "stopped".
 * - The Bridge (crates/wisesip-core/src/bridge.rs, which both SDKs use): a call that becomes active takes the focus (private)
 *   and every other leg with a call is held; merge joins legs and holds the rest; split and focus make one leg private and hold
 *   the others; a merged leg cannot be held; a call that ends leaves its leg idle and a merged group of one becomes private.
 *   Every routing command names a call and must name its phone's current call (the newest active one, else the newest).
 * - Modes: a call has the leg's mode only while it is its phone's newest active call; every other call is idle (Accounts.swift
 *   refreshModes). A call that ends is made idle (one mode event) before its ended event.
 *
 * Time comes from an injected Clock; ManualClock moves only when a test says so.
 */
import {
  PhoneException, phoneIdOf,
  type Account, type AccountsOptions, type CallEnd, type CallEndKind, type CallId, type CallInfo, type CallState, type CallStats,
  type Direction, type Mode, type PhoneError, type PhoneEvent, type PhoneId, type PhoneListener, type Registration,
  type WiseSipPhone,
} from './types';

export interface Clock {
  now(): number;
  setTimeout(callback: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

export const systemClock: Clock = {
  now: () => Date.now(),
  setTimeout: (callback, ms) => setTimeout(callback, ms),
  clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

/** A clock that moves only by advance(); timers that fall due run in time order, also those they start. */
export class ManualClock implements Clock {
  private time: number;
  private sequence = 0;
  private timers: { handle: number; at: number; callback: () => void }[] = [];

  constructor(start = 0) {
    this.time = start;
  }

  now(): number {
    return this.time;
  }

  setTimeout(callback: () => void, ms: number): unknown {
    const handle = ++this.sequence;
    this.timers.push({ handle, at: this.time + Math.max(0, ms), callback });
    return handle;
  }

  clearTimeout(handle: unknown): void {
    this.timers = this.timers.filter((timer) => timer.handle !== handle);
  }

  advance(ms: number): void {
    const target = this.time + ms;
    for (;;) {
      let next: (typeof this.timers)[number] | undefined;
      for (const timer of this.timers) {
        if (timer.at <= target && (!next || timer.at < next.at || (timer.at === next.at && timer.handle < next.handle))) next = timer;
      }
      if (!next) break;
      this.timers = this.timers.filter((timer) => timer !== next);
      this.time = Math.max(this.time, next.at);
      next.callback();
    }
    this.time = target;
  }
}

/**
 * What the counters of a call look like. The defaults count from the answer at 50 audio and 15 video packets a second and
 * count everything that is sent as received; a profile makes them look like a real Core's (the web build's references).
 */
export interface MediaProfile {
  /** From the answer to the first packet. */
  startDelayMs: number;
  audioPps: number;
  /** How far what is received trails what is sent: audio packets, and video frames and their packets. */
  audioLagMs: number;
  videoLagMs: number;
  videoFps: number;
  videoPacketsPerFrame: number;
  videoBytesPerPacket: number;
  keyframesSent: number;
  pliSent: number;
  /** No packets flow while the call is held (its rates fall to zero). */
  pauseOnHold: boolean;
}

const defaultMedia: MediaProfile = {
  startDelayMs: 0, audioPps: 50, audioLagMs: 0, videoLagMs: 0, videoFps: 15, videoPacketsPerFrame: 1, videoBytesPerPacket: 800,
  keyframesSent: 1, pliSent: 0, pauseOnHold: false,
};

/** What the simulated far end does with a dialled target. */
export type FarEnd = 'answer' | { end: CallEndKind; sipStatus?: number | null; reason?: string };

export interface SimulatedOptions {
  clock?: Clock;
  /** From add to the registration's answer. */
  registerDelayMs?: number;
  /** From the dial to the far end's ringing (also to a refusal). */
  ringDelayMs?: number;
  /** From the ringing to the answer. */
  answerDelayMs?: number;
  /** The expires of a registration. */
  expires?: number;
  /** A registrar that refuses an account: the status and reason of the refusal. */
  registrar?: (account: Account) => { status: number | null; reason: string } | null;
  /** The far end of a dialled call. */
  farEnd?: (target: string) => FarEnd;
  /** What the counters of a call look like; see MediaProfile. */
  media?: Partial<MediaProfile>;
}

/** The statuses and reasons a far end gives for the outgoing refusals (wisesip.h WS_END_*). */
const refusals: Partial<Record<CallEndKind, [number, string]>> = {
  declined: [603, 'Decline'], busy: [486, 'Busy Here'], notFound: [404, 'Not Found'], rejected: [500, 'Server Internal Error'],
  noAnswer: [408, 'Request Timeout'],
};

/** The reason word of the Core's ENDED line (call.rs ended_line). */
const reportReason: Partial<Record<CallEndKind, string>> = {
  remoteHangup: 'remote-bye', noAck: 'no-ack', mediaTimeout: 'media-timeout', sessionExpired: 'session-expired',
};

const DTMF = /^[0-9*#A-D]+$/;

interface SimCall {
  id: CallId;
  leg: Leg;
  direction: Direction;
  remote: string;
  sipCallId: string;
  state: CallState;
  end: CallEnd | null;
  hasVideo: boolean;
  offeredVideo: boolean;
  isOnHold: boolean;
  isRemoteOnHold: boolean;
  /** The mode last told. */
  mode: Mode;
  activeAt: number | null;
  /** Time held so far, and since when it is held now (for pauseOnHold). */
  heldMs: number;
  heldSince: number | null;
  digits: string;
  timers: unknown[];
}

interface Leg {
  id: PhoneId;
  account: Account;
  registration: Registration;
  calls: SimCall[];
  /** The Bridge's mode of the leg: idle exactly when it carries no active call. */
  mode: Mode;
  muted: boolean;
  camera: boolean;
  nextCall: number;
  timers: unknown[];
}

const newestActive = (leg: Leg): SimCall | undefined => [...leg.calls].reverse().find((call) => call.state === 'active');
/** The call a routing command can mean: the newest active one, else the newest that is not over. */
const currentCall = (leg: Leg): SimCall | undefined => newestActive(leg) ?? leg.calls[leg.calls.length - 1];

export class SimulatedPhone implements WiseSipPhone {
  private readonly clock: Clock;
  private readonly registerDelayMs: number;
  private readonly ringDelayMs: number;
  private readonly answerDelayMs: number;
  private readonly expires: number;
  private readonly registrar: NonNullable<SimulatedOptions['registrar']>;
  private readonly farEnd: NonNullable<SimulatedOptions['farEnd']>;
  private readonly media: MediaProfile;

  private session: AccountsOptions | null = null;
  private legs: Leg[] = [];
  private live = new Map<CallId, SimCall>();
  /** Every call id ever given: an id that is not live but was is "no such call"; one never given is invalid. */
  private issued = new Set<CallId>();
  private sipCalls = 0;
  private listeners = new Set<PhoneListener>();
  private queue: PhoneEvent[] = [];
  private draining = false;

  constructor(options: SimulatedOptions = {}) {
    this.clock = options.clock ?? systemClock;
    this.registerDelayMs = options.registerDelayMs ?? 300;
    this.ringDelayMs = options.ringDelayMs ?? 500;
    this.answerDelayMs = options.answerDelayMs ?? 1500;
    this.expires = options.expires ?? 3599;
    this.registrar = options.registrar ?? (() => null);
    this.farEnd = options.farEnd ?? (() => 'answer');
    this.media = { ...defaultMedia, ...options.media };
  }

  // MARK: Accounts

  async createAccounts(options: AccountsOptions): Promise<void> {
    if (this.session) throw new PhoneException('invalidArgument');
    this.session = { ...options };
  }

  async stop(): Promise<PhoneError | null> {
    if (!this.session) return null;
    this.session = null;
    for (const leg of [...this.legs]) this.stopLeg(leg);
    this.legs = [];
    this.sync();
    return null;
  }

  async list(): Promise<Account[]> {
    return this.legs.map((leg) => ({ ...leg.account }));
  }

  async calls(): Promise<CallInfo[]> {
    return this.legs.flatMap((leg) => leg.calls.map((call) => this.info(call)));
  }

  async add(account: Account): Promise<PhoneId> {
    this.requireSession();
    const id = phoneIdOf(account);
    if (this.legs.some((leg) => leg.id === id)) throw new PhoneException('invalidArgument');
    const leg: Leg = {
      id, account: { ...account }, registration: { kind: 'registering' }, calls: [], mode: 'idle', muted: false, camera: true,
      nextCall: 1, timers: [],
    };
    this.legs.push(leg);
    leg.timers.push(this.clock.setTimeout(() => this.answerRegistration(leg), this.registerDelayMs));
    return id;
  }

  async remove(phone: PhoneId): Promise<void> {
    this.requireSession();
    const leg = this.legs.find((l) => l.id === phone);
    if (!leg) return;
    this.legs = this.legs.filter((l) => l !== leg);
    this.stopLeg(leg);
    this.sync();
  }

  // MARK: Calls

  async startCall(phone: PhoneId, target: string, video: boolean): Promise<CallId> {
    this.requireSession();
    const leg = this.legs.find((l) => l.id === phone);
    if (!leg || target === '') throw new PhoneException('invalidArgument');
    if (leg.registration.kind !== 'registered') throw new PhoneException('notRegistered');
    const call = this.createCall(leg, 'outgoing', target, video, 'calling');
    this.emit({ type: 'call', account: leg.id, call: this.info(call) });
    const answer = this.farEnd(target);
    if (answer === 'answer') {
      call.timers.push(this.clock.setTimeout(() => this.ring(call), this.ringDelayMs));
      call.timers.push(this.clock.setTimeout(() => this.farAnswer(call), this.ringDelayMs + this.answerDelayMs));
    } else {
      const [status, reason] = refusals[answer.end] ?? [null, ''];
      const sipStatus = answer.sipStatus === undefined ? status : answer.sipStatus;
      const why = answer.reason ?? reason;
      if (answer.end === 'noAnswer') {
        call.timers.push(this.clock.setTimeout(() => this.ring(call), this.ringDelayMs));
        call.timers.push(this.clock.setTimeout(() => this.finish(call, answer.end, sipStatus, why), this.ringDelayMs + this.answerDelayMs));
      } else {
        call.timers.push(this.clock.setTimeout(() => this.finish(call, answer.end, sipStatus, why), this.ringDelayMs));
      }
    }
    return call.id;
  }

  async answer(callId: CallId, video: boolean): Promise<void> {
    const call = this.callFor(callId);
    if (call.state !== 'incoming') throw new PhoneException('wrongState');
    this.becomeActive(call, call.offeredVideo && video);
  }

  async decline(callId: CallId): Promise<void> {
    const call = this.callFor(callId);
    if (call.state !== 'incoming') throw new PhoneException('wrongState');
    this.finish(call, 'localDeclined');
    this.sync();
  }

  async hangUp(callId: CallId): Promise<void> {
    const call = this.callFor(callId);
    const kind: CallEndKind =
      call.state === 'active' ? 'localHangup' : call.direction === 'outgoing' ? 'cancelled' : 'localDeclined';
    this.finish(call, kind);
    this.sync();
  }

  async hold(callId: CallId): Promise<void> {
    const call = this.routed(callId);
    const leg = call.leg;
    if (leg.mode === 'idle') throw new PhoneException('wrongState');
    if (leg.mode === 'merged') throw new PhoneException('merged');
    leg.mode = 'held';
    this.sync();
  }

  async resume(callId: CallId): Promise<void> {
    const call = this.routed(callId);
    if (call.leg.mode !== 'held') throw new PhoneException('wrongState');
    this.makePrivate(call.leg);
    this.sync();
  }

  async sendDtmf(callId: CallId, digits: string): Promise<void> {
    const call = this.callFor(callId);
    if (!DTMF.test(digits)) throw new PhoneException('invalidArgument');
    if (call.state !== 'active') throw new PhoneException('wrongState');
    call.digits += digits;
  }

  async merge(callIds: CallId[]): Promise<void> {
    this.requireSession();
    // Every call is checked before anything changes; with several causes the error is the same wherever the calls stand:
    // invalidArgument (a call of no phone here) first, then stopped, then noSuchCall.
    const rank = (error: PhoneError) => (error === 'invalidArgument' ? 0 : error === 'stopped' ? 1 : 2);
    let worst: PhoneError | null = null;
    const calls: SimCall[] = [];
    for (const id of callIds) {
      try {
        calls.push(this.routed(id));
      } catch (error) {
        const code = (error as PhoneException).error;
        if (worst === null || rank(code) < rank(worst)) worst = code;
      }
    }
    if (worst !== null) throw new PhoneException(worst);
    const legs = [...new Set(calls.map((call) => call.leg))];
    if (legs.some((leg) => leg.mode === 'idle')) throw new PhoneException('wrongState');
    if (legs.length < 2) throw new PhoneException('notMerged');
    for (const leg of this.legs) {
      if (legs.includes(leg)) leg.mode = 'merged';
      else if (leg.mode !== 'idle') leg.mode = 'held';
    }
    this.sync();
  }

  async split(callId: CallId): Promise<void> {
    const call = this.routed(callId);
    if (call.leg.mode === 'idle') throw new PhoneException('wrongState');
    if (call.leg.mode !== 'merged') throw new PhoneException('notMerged');
    this.makePrivate(call.leg);
    this.sync();
  }

  async focus(callId: CallId): Promise<void> {
    const call = this.routed(callId);
    if (call.leg.mode === 'idle') throw new PhoneException('wrongState');
    this.makePrivate(call.leg);
    this.sync();
  }

  async setMuted(phone: PhoneId, muted: boolean): Promise<void> {
    this.legFor(phone).muted = muted;
  }

  async setCameraEnabled(phone: PhoneId, enabled: boolean): Promise<void> {
    this.legFor(phone).camera = enabled;
  }

  async stats(callId: CallId): Promise<CallStats | null> {
    const call = this.live.get(callId);
    if (!call || call.activeAt === null) return null;
    const now = this.clock.now();
    const durationMs = Math.max(0, now - call.activeAt);
    const m = this.media;
    const held = m.pauseOnHold ? call.heldMs + (call.heldSince === null ? 0 : now - call.heldSince) : 0;
    // The time packets have flowed, and the part of it that has arrived.
    const flowed = Math.max(0, durationMs - m.startDelayMs - held);
    const heard = Math.max(0, flowed - m.audioLagMs);
    const seen = Math.max(0, flowed - m.videoLagMs);
    const frames = (ms: number) => (call.hasVideo ? (ms * m.videoFps) / 1000 : 0);
    const packets = (ms: number) => Math.floor(frames(ms) * m.videoPacketsPerFrame);
    return {
      hasVideo: call.hasVideo,
      durationMs,
      audioRtpSent: Math.floor((flowed * m.audioPps) / 1000),
      audioRtpReceived: Math.floor((heard * m.audioPps) / 1000),
      audioRtpLost: 0,
      videoRtpSent: packets(flowed),
      videoRtpReceived: packets(seen),
      videoFramesEncoded: Math.floor(frames(flowed)),
      videoFramesDecoded: Math.floor(frames(seen)),
      videoKeyframesSent: call.hasVideo ? m.keyframesSent : 0,
      videoPliSent: call.hasVideo ? m.pliSent : 0,
      videoPliReceived: 0,
      videoBytesSent: packets(flowed) * m.videoBytesPerPacket,
    };
  }

  subscribe(listener: PhoneListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  // MARK: Controls of the far side (a test or a launch script; not part of WiseSipPhone)

  /** A call arrives at `phone` and rings until it is answered, declined, hung up or ended by farHangUp. */
  injectIncoming(phone: PhoneId, remote: string, video: boolean): CallId {
    this.requireSession();
    const leg = this.legs.find((l) => l.id === phone);
    if (!leg) throw new PhoneException('invalidArgument');
    const call = this.createCall(leg, 'incoming', remote, video, 'incoming');
    this.emit({ type: 'incoming', account: leg.id, call: this.info(call) });
    return call.id;
  }

  /** The far end ends the call: "missed" while it rings here, "remoteHangup" otherwise (or the kind given). */
  farHangUp(callId: CallId, kind?: CallEndKind): void {
    const call = this.callFor(callId);
    const ringingHere = call.direction === 'incoming' && call.state === 'incoming';
    const [status, reason] = (kind && refusals[kind]) || [null, ''];
    this.finish(call, kind ?? (ringingHere ? 'missed' : 'remoteHangup'), status, reason);
    this.sync();
  }

  /** The far end puts us on hold or takes us off it. */
  setRemoteHold(callId: CallId, held: boolean): void {
    const call = this.callFor(callId);
    if (call.state !== 'active') throw new PhoneException('wrongState');
    if (call.isRemoteOnHold === held) return;
    call.isRemoteOnHold = held;
    this.emit({ type: 'call', account: call.leg.id, call: this.info(call) });
  }

  /** The registration of a phone is lost: it says so and its calls end with registrationLost. */
  loseRegistration(phone: PhoneId, reason: string): void {
    const leg = this.legFor(phone);
    for (const call of [...leg.calls]) this.finish(call, 'registrationLost');
    this.setRegistration(leg, { kind: 'lost', reason });
    this.sync();
  }

  /** Makes the call look as if it had been answered `ms` earlier (the counters and the duration follow). */
  backdate(callId: CallId, ms: number): void {
    const call = this.callFor(callId);
    if (call.activeAt !== null) call.activeAt -= ms;
  }

  isMuted(phone: PhoneId): boolean {
    return this.legFor(phone).muted;
  }

  isCameraEnabled(phone: PhoneId): boolean {
    return this.legFor(phone).camera;
  }

  /** The digits sent on the call so far. */
  sentDigits(callId: CallId): string {
    return this.callFor(callId).digits;
  }

  /**
   * The calls of PhoneModel.installPreviewTiles (PhoneModel.swift, debug builds): 2 to 4 active incoming calls, on phones
   * 1171 to 1174 at 127.0.0.1, from Alice Moreau, Bohdan Kovalenko, Chen Wei and Dana Okafor; the first two and the fourth
   * merged, the third held; the first three with a picture; answered 20, 27, 34 and 41 seconds ago. Any other count: nothing.
   * It adds the phones that are missing.
   */
  async installPreviewCalls(count: number): Promise<CallId[]> {
    if (!Number.isInteger(count) || count < 2 || count > 4) return [];
    this.requireSession();
    const kinds: [Mode, boolean][] = [['merged', true], ['merged', true], ['held', true], ['merged', false]];
    const names = ['Alice Moreau', 'Bohdan Kovalenko', 'Chen Wei', 'Dana Okafor'];
    const ids: CallId[] = [];
    for (let index = 0; index < count; index++) {
      const account: Account = {
        user: '11' + (71 + index), password: '', domain: '127.0.0.1', port: 5070, transport: 'udp', outboundProxy: null,
      };
      const phone = this.legs.some((l) => l.id === phoneIdOf(account)) ? phoneIdOf(account) : await this.add(account);
      ids.push(this.injectIncoming(phone, names[index], kinds[index][1]));
    }
    for (let index = count - 1; index >= 0; index--) {
      await this.answer(ids[index], kinds[index][1]);
      this.backdate(ids[index], (20 + index * 7) * 1000);
    }
    await this.merge(ids.filter((_, index) => kinds[index][0] === 'merged'));
    return ids;
  }

  // MARK: Inside

  private requireSession(): void {
    if (!this.session) throw new PhoneException('stopped');
  }

  private legFor(phone: PhoneId): Leg {
    this.requireSession();
    const leg = this.legs.find((l) => l.id === phone);
    if (!leg) throw new PhoneException('invalidArgument');
    return leg;
  }

  /** A call that is here; noSuchCall for one that was and is gone, invalidArgument for one never given. */
  private callFor(id: CallId): SimCall {
    this.requireSession();
    const call = this.live.get(id);
    if (call) return call;
    throw new PhoneException(this.issued.has(id) ? 'noSuchCall' : 'invalidArgument');
  }

  /** The call of a routing command: it must be its phone's current call. */
  private routed(id: CallId): SimCall {
    const call = this.callFor(id);
    if (currentCall(call.leg) !== call) throw new PhoneException('noSuchCall');
    return call;
  }

  private createCall(leg: Leg, direction: Direction, remote: string, video: boolean, state: CallState): SimCall {
    const call: SimCall = {
      id: leg.id + '/' + leg.nextCall++, leg, direction, remote, sipCallId: 'sim-' + ++this.sipCalls + '@sim.invalid', state,
      end: null, hasVideo: video, offeredVideo: video, isOnHold: false, isRemoteOnHold: false, mode: 'idle', activeAt: null,
      heldMs: 0, heldSince: null, digits: '', timers: [],
    };
    leg.calls.push(call);
    this.live.set(call.id, call);
    this.issued.add(call.id);
    return call;
  }

  private info(call: SimCall): CallInfo {
    return {
      id: call.id, account: call.leg.id, direction: call.direction, remote: call.remote, sipCallId: call.sipCallId,
      state: call.state, end: call.end ? { ...call.end } : null, hasVideo: call.hasVideo, isOnHold: call.isOnHold,
      isRemoteOnHold: call.isRemoteOnHold, mode: call.mode,
    };
  }

  private answerRegistration(leg: Leg): void {
    const refusal = this.registrar(leg.account);
    this.setRegistration(
      leg,
      refusal ? { kind: 'failed', status: refusal.status, reason: refusal.reason } : { kind: 'registered', expires: this.expires },
    );
  }

  /** A change only; the stop that follows a failure or a loss does not wipe out why it was (Phone.setRegistration). */
  private setRegistration(leg: Leg, next: Registration): void {
    if (next.kind === 'stopped' && (leg.registration.kind === 'failed' || leg.registration.kind === 'lost')) return;
    if (JSON.stringify(leg.registration) === JSON.stringify(next)) return;
    leg.registration = next;
    this.emit({ type: 'registration', account: leg.id, registration: { ...next } });
  }

  /** The phone is stopped (removed, or the whole Accounts): its timers go, its calls end, its registration is stopped. */
  private stopLeg(leg: Leg): void {
    for (const timer of leg.timers) this.clock.clearTimeout(timer);
    leg.timers = [];
    for (const call of [...leg.calls]) this.finish(call, 'phoneStopped');
    this.setRegistration(leg, { kind: 'stopped' });
  }

  private ring(call: SimCall): void {
    if (call.state !== 'calling') return;
    call.state = 'ringing';
    this.emit({ type: 'call', account: call.leg.id, call: this.info(call) });
  }

  private farAnswer(call: SimCall): void {
    if (call.state !== 'calling' && call.state !== 'ringing') return;
    this.becomeActive(call, call.offeredVideo);
  }

  /** The call is answered: it is told, then the Bridge gives it the focus. */
  private becomeActive(call: SimCall, video: boolean): void {
    for (const timer of call.timers) this.clock.clearTimeout(timer);
    call.timers = [];
    call.state = 'active';
    call.hasVideo = video;
    call.activeAt = this.clock.now();
    this.emit({ type: 'call', account: call.leg.id, call: this.info(call) });
    this.makePrivate(call.leg);
    this.sync();
  }

  /** The call is over. The caller runs sync() afterwards. */
  private finish(call: SimCall, kind: CallEndKind, sipStatus: number | null = null, reason = ''): void {
    if (call.state === 'ended') return;
    for (const timer of call.timers) this.clock.clearTimeout(timer);
    call.timers = [];
    const leg = call.leg;
    const carried = newestActive(leg) === call;
    const answered = call.activeAt !== null;
    const seconds = answered ? Math.max(0, this.clock.now() - (call.activeAt as number)) : 0;
    const packets = Math.floor((seconds * this.media.audioPps) / 1000);
    const report = answered
      ? 'ENDED reason=' + (reportReason[kind] ?? 'local-bye') + ' duration=' + (seconds / 1000).toFixed(1) +
        ' rtp_sent=' + packets + ' rtp_received=' + packets + ' rtp_lost=0'
      : '';
    if (call.mode !== 'idle') {
      call.mode = 'idle';
      this.emit({ type: 'mode', account: leg.id, call: call.id, mode: 'idle' });
    }
    call.state = 'ended';
    call.end = { kind, sipStatus, reason, report };
    leg.calls = leg.calls.filter((c) => c !== call);
    this.live.delete(call.id);
    this.emit({ type: 'call', account: leg.id, call: this.info(call) });
    if (carried) leg.mode = newestActive(leg) ? 'held' : 'idle';
    this.dissolveLoneMerge();
  }

  /** The Bridge: a leg gets the focus and every other leg with a call is held. */
  private makePrivate(leg: Leg): void {
    for (const other of this.legs) {
      if (other === leg) other.mode = 'private';
      else if (other.mode !== 'idle') other.mode = 'held';
    }
    if (!this.legs.includes(leg)) leg.mode = 'private';
  }

  /** A merged group of one leg is private (bridge.rs lone_merged_leg_becomes_private). */
  private dissolveLoneMerge(): void {
    const merged = this.legs.filter((leg) => leg.mode === 'merged');
    if (merged.length === 1) merged[0].mode = 'private';
  }

  /** Tells what the Bridge's modes mean for the calls: mode events first, then the hold flags. */
  private sync(): void {
    for (const leg of this.legs) {
      const carried = newestActive(leg);
      for (const call of leg.calls) {
        const target: Mode = call === carried ? leg.mode : 'idle';
        if (call.mode === target) continue;
        call.mode = target;
        this.emit({ type: 'mode', account: leg.id, call: call.id, mode: target });
      }
    }
    for (const leg of this.legs) {
      const carried = newestActive(leg);
      if (!carried) continue;
      const held = leg.mode === 'held';
      if (carried.isOnHold === held) continue;
      carried.isOnHold = held;
      if (held) carried.heldSince = this.clock.now();
      else if (carried.heldSince !== null) {
        carried.heldMs += this.clock.now() - carried.heldSince;
        carried.heldSince = null;
      }
      this.emit({ type: 'call', account: leg.id, call: this.info(carried) });
    }
  }

  /** One event at a time, in order, also when a listener sends a command from inside an event. */
  private emit(event: PhoneEvent): void {
    this.queue.push(event);
    if (this.draining) return;
    this.draining = true;
    try {
      for (let next = this.queue.shift(); next; next = this.queue.shift()) {
        for (const listener of [...this.listeners]) {
          try {
            listener(next);
          } catch (error) {
            console.error('a phone listener threw', error);
          }
        }
      }
    } finally {
      this.draining = false;
    }
  }
}
