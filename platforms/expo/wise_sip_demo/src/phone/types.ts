/**
 * The phone interface of the sample: the one the native module (iOS: Swift `Accounts`; Android: Kotlin `Accounts`) will
 * expose, and the one the simulated phone (`simulated.ts`) implements.
 *
 * Names follow platforms/swift/Sources/WiseSip/{Accounts,Phone,Call,CallEnd,CallStats,PhoneError,RegistrationFailure}.swift and
 * platforms/android/wisesip/src/main/kotlin/org/wisesip/{Accounts,Phone,Call,Types}.kt.
 *
 * Rules that make it implementable over both:
 * - Every value (argument, result, event) is plain JSON: strings, finite numbers, booleans, null, arrays and objects.
 *   No Date, no undefined, no class instances. Counters are numbers (safe below 2^53, 285 years of milliseconds).
 * - A phone is named by its `PhoneId` (`user@domain`, the account's identity: Swift `Accounts.phone(for:)` compares user and
 *   domain only, never the password or the port). Events name the PhoneId and never carry a password.
 * - A call is named by a `CallId` that is unique across the whole `Accounts`. Swift and Kotlin give call ids per phone (two
 *   phones both have call 1), so a native module mints `<PhoneId>/<core id>`; the simulated phone does the same.
 * - Every command returns a Promise (a native module call is asynchronous) and rejects with a `PhoneException` whose
 *   `error` is the Swift `PhoneError` / Kotlin `PhoneError` case name in lower camel case.
 * - A Swift `Call` object (state, hasVideo, isOnHold, isRemoteOnHold, mode) becomes the `CallInfo` snapshot that each event
 *   carries; `AsyncStream<Accounts.Event>` / Kotlin `events` Flow becomes `subscribe(listener)`.
 */

/** Swift `Phone.Transport`, Kotlin `Transport` (TLS is not offered by either SDK yet). */
export type Transport = 'udp' | 'tcp';

/** Swift `Phone.Account`, Kotlin `Account`. */
export interface Account {
  user: string;
  password: string;
  domain: string;
  port: number;
  transport: Transport;
  outboundProxy: string | null;
}

/** `user@domain`: the identity of an account. */
export type PhoneId = string;
/** Unique across the `Accounts`: `<PhoneId>/<number>`. */
export type CallId = string;

export function phoneIdOf(account: { user: string; domain: string }): PhoneId {
  return `${account.user}@${account.domain}`;
}

/** Swift `MediaOptions` without `.custom` (the app feeds no audio or pictures from JavaScript). */
export type MediaMode = 'automatic' | 'synthetic';

export interface AccountsOptions {
  media: MediaMode;
  /**
   * Swift `Accounts(microphoneToneHz:)`: a tone of this many hertz replaces the microphone (the phone's real audio path stays in use).
   * Absent: the module's own (440 with `synthetic`, none with `automatic`).
   */
  microphoneToneHz?: number;
}

/** Swift / Kotlin `PhoneError`. */
export type PhoneError =
  | 'invalidArgument'
  | 'stopped'
  | 'notRegistered'
  | 'busy'
  | 'noSuchCall'
  | 'wrongState'
  | 'unsupported'
  | 'inCallback'
  | 'merged'
  | 'notMerged'
  | 'abiMismatch';

/** What a refused command rejects with (Kotlin `PhoneException`). */
export class PhoneException extends Error {
  readonly error: PhoneError;

  constructor(error: PhoneError) {
    super(`The Core refused the command: ${error}`);
    this.name = 'PhoneException';
    this.error = error;
  }
}

/** Swift `CallEnd.Kind`; `unknown` is Swift's `.unknown(Int32)` (a Core newer than the package). Kotlin maps it to network. */
export type CallEndKind =
  | 'localHangup' | 'remoteHangup' | 'declined' | 'busy' | 'notFound' | 'rejected' | 'noAnswer' | 'cancelled' | 'missed'
  | 'localDeclined' | 'network' | 'media' | 'invalidTarget' | 'mediaTimeout' | 'sessionExpired' | 'noAck'
  | 'registrationLost' | 'phoneStopped' | 'unknown';

/** Swift `CallEnd`. `sipStatus` is the status that ended the call, null when none did. */
export interface CallEnd {
  kind: CallEndKind;
  sipStatus: number | null;
  reason: string;
  report: string;
}

/** Swift `Phone.Registration`, Kotlin `Registration`. */
export type Registration =
  | { kind: 'registering' }
  | { kind: 'registered'; expires: number }
  | { kind: 'failed'; status: number | null; reason: string }
  | { kind: 'lost'; reason: string }
  | { kind: 'stopped' };

/** Swift `Call.State` without the payload of `.ended` (that is `CallInfo.end`). */
export type CallState = 'calling' | 'ringing' | 'incoming' | 'active' | 'ended';
export type Direction = 'outgoing' | 'incoming';
/** Swift `Accounts.Mode`: what the Bridge does with the audio of a call. */
export type Mode = 'idle' | 'held' | 'private' | 'merged';

/** The state of one call at one moment (Swift `Call`, Kotlin `Call`). */
export interface CallInfo {
  id: CallId;
  account: PhoneId;
  direction: Direction;
  /** Who is at the other end; the dialled target until the far end says more. */
  remote: string;
  /** The Call-ID header of the INVITE. */
  sipCallId: string;
  state: CallState;
  /** Non-null exactly when `state` is `ended`. */
  end: CallEnd | null;
  hasVideo: boolean;
  isOnHold: boolean;
  isRemoteOnHold: boolean;
  mode: Mode;
}

/** Swift `CallStats`, Kotlin `CallStats`. */
export interface CallStats {
  hasVideo: boolean;
  durationMs: number;
  audioRtpSent: number;
  audioRtpReceived: number;
  audioRtpLost: number;
  videoRtpSent: number;
  videoRtpReceived: number;
  videoFramesEncoded: number;
  videoFramesDecoded: number;
  videoKeyframesSent: number;
  videoPliSent: number;
  videoPliReceived: number;
  videoBytesSent: number;
}

/**
 * Swift `Accounts.Event` (`account` + `Kind`), Kotlin `AccountEvent`.
 * - `registration`: only a change (a phone's first state, registering, is not announced).
 * - `incoming`: the first event of a ringing call; `call` follows only for its later changes.
 * - `call`: a call appeared (an outgoing one) or changed (state, hold, remote hold, end). A call's `ended` event is its last.
 * - `mode`: the Bridge changed what it does with the audio of this call. When a call ends its mode goes to idle first.
 */
export type PhoneEvent =
  | { type: 'registration'; account: PhoneId; registration: Registration }
  | { type: 'incoming'; account: PhoneId; call: CallInfo }
  | { type: 'call'; account: PhoneId; call: CallInfo }
  | { type: 'mode'; account: PhoneId; call: CallId; mode: Mode };

export type PhoneListener = (event: PhoneEvent) => void;

/**
 * The phone the sample drives. One `Accounts` at a time: `createAccounts` makes it, `stop` ends it. Until it is made, and
 * after `stop` has begun, every command but `createAccounts` rejects with `stopped`.
 */
export interface WiseSipPhone {
  /** Swift `Accounts(media:)`. Rejects with `invalidArgument` while one exists. */
  createAccounts(options: AccountsOptions): Promise<void>;
  /** Swift `Accounts.stop()`: every phone and call ends, then the Accounts goes. Resolves the first refusal, null when none. */
  stop(): Promise<PhoneError | null>;
  /** Swift `Accounts.list`: the accounts in the order they were added. */
  list(): Promise<Account[]>;
  /** The calls that are not over (Swift `Phone.calls` of every phone). */
  calls(): Promise<CallInfo[]>;

  /** Swift `add`: starts a phone and returns at once; its registration comes as an event. `invalidArgument` for a user and domain already here. */
  add(account: Account): Promise<PhoneId>;
  /** Swift `remove`: stops that phone (its calls end with `phoneStopped`) and takes it out. Unknown phone: nothing happens. */
  remove(phone: PhoneId): Promise<void>;

  /** Swift `startCall(from:to:video:)`. */
  startCall(phone: PhoneId, target: string, video: boolean): Promise<CallId>;
  /** Swift `Call.answer(video:)`. */
  answer(call: CallId, video: boolean): Promise<void>;
  /** Swift `Call.decline()`. */
  decline(call: CallId): Promise<void>;
  /** Swift `Call.hangUp()`. */
  hangUp(call: CallId): Promise<void>;
  /** Swift `Accounts.hold(_:)`. */
  hold(call: CallId): Promise<void>;
  /** Swift `Call.resume()` (on a phone of an `Accounts` the Bridge resumes: the call gets the focus). */
  resume(call: CallId): Promise<void>;
  /** Swift `Call.sendDTMF`: digits of 0-9 * # A-D. */
  sendDtmf(call: CallId, digits: string): Promise<void>;
  /** Swift `Accounts.merge`. */
  merge(calls: CallId[]): Promise<void>;
  /** Swift `Accounts.split`. */
  split(call: CallId): Promise<void>;
  /** Swift `Accounts.focus`. */
  focus(call: CallId): Promise<void>;

  /** Swift `Phone.isMuted` setter. */
  setMuted(phone: PhoneId, muted: boolean): Promise<void>;
  /** Swift `Phone.isCameraEnabled` setter. */
  setCameraEnabled(phone: PhoneId, enabled: boolean): Promise<void>;

  /** Swift `Call.stats()`: null before the answer, after the end and for a call that is not here. */
  stats(call: CallId): Promise<CallStats | null>;

  /** Events from now on, in order, one at a time. Returns the way to stop listening. */
  subscribe(listener: PhoneListener): () => void;
}
