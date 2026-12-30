// Mirror of platforms/expo/wise_sip_demo/src/phone/types.ts (the sample's phone interface, `WiseSipPhone`): keep the two the same, so the
// sample can take this module as its phone in place of the simulated one.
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

/** Swift `Phone.Transport`, Kotlin `Transport`. (The sample's copy of this file still has `'udp' | 'tcp'`: a narrower type, still assignable.) */
export type Transport = 'udp' | 'tcp' | 'tls';

/**
 * Whether calls carry encrypted media (SRTP): `off` plain, `optional` encrypted when the far end can (the server, or a proxy on
 * the way, can make a call plain), `required` encrypted or no call. Anything but `off` needs `tls`: without it the registration fails.
 */
export type MediaEncryption = 'off' | 'optional' | 'required';

/**
 * How the keys of encrypted media are agreed: `sdes` in the call's signalling (the servers it passes can read them), `dtls` by a
 * handshake between the two ends of the media. Asterisk reaches a `dtls` phone behind NAT only with `Account.ice`.
 */
export type KeyExchange = 'sdes' | 'dtls';

/**
 * Whether calls look for a way through routers (ICE): `off` media goes to the address in the far end's call description; `on` the
 * best way that works, direct, through routers, else by a TURN server (a far end without ICE is called as with `off`, but with the
 * public address that a server told, if any); `relayOnly` by a TURN server only: the call description and the media show the far
 * end no address of the phone (SIP's own headers still have it), and without a relay the call ends with `media`.
 */
export type Ice = 'off' | 'on' | 'relayOnly';

/**
 * `stun` tells the phone its public address, over UDP. The others relay media and are reached over UDP, over TCP (for networks that
 * block UDP) or over TLS (the certificate is verified, which needs `Account.caFile`).
 */
export type IceServerKind = 'stun' | 'turnUdp' | 'turnTcp' | 'turnTls';

/** Swift `Phone.ICEServer`, Kotlin `IceServer`. */
export interface IceServer {
  kind: IceServerKind;
  /** An address (IPv6 without brackets) or a name; no port, no "turn:". */
  host: string;
  /** Absent or 0: 3478, or 5349 for `turnTls`. */
  port?: number;
  /** TURN only, where both `user` and `password` are needed. No event and no error has the password. */
  user?: string;
  password?: string;
}

/** Swift `Phone.Account`, Kotlin `Account`. */
export interface Account {
  user: string;
  password: string;
  domain: string;
  port: number;
  transport: Transport;
  outboundProxy: string | null;
  /**
   * Path of a PEM file with the certificates of the CAs to trust, for `tls` and for a `turnTls` server. The system's own roots are not
   * found on iOS and Android, so without it no server is trusted, not even one with a public certificate.
   */
  caFile?: string;
  /** Absent: `off`. A value that is not known is refused with `invalidArgument`. */
  mediaEncryption?: MediaEncryption;
  /** Absent: `sdes`. It counts only when `mediaEncryption` is not `off`. */
  keyExchange?: KeyExchange;
  /** Absent: `off`. It works over every transport and with every encryption. */
  ice?: Ice;
  /**
   * The servers the phone asks when a call begins; no effect with `off`. At most one is a `stun`. Of the TURN servers the first
   * that gives a relay has the call; those over UDP are asked first. `setIceServers` replaces them while the phone runs. A setting,
   * a kind or a port that is not known, a bad host and a TURN server without a user or password are refused with
   * `invalidArgument`, a second `stun` with `unsupported`.
   */
  iceServers?: IceServer[];
  /**
   * Whether a call goes on when the device changes its network, as from Wi-Fi to mobile data (absent: `false`). The phone then
   * watches the networks of the device, registers anew from each new one and moves its calls there; without any network it waits
   * up to 30 s for one. With `false` a phone whose connection is lost stops, and its calls end.
   */
  followsNetworkChanges?: boolean;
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

/**
 * `PhoneError` plus the codes only messaging has, both from `addWithEndToEnd`: `stateUnreadable` (the E2E state file exists
 * and cannot be read; it is kept) and `stateFileLocked` (a state that must go cannot be deleted: one an earlier save failed to
 * replace, or one whose key was lost; the account does not start until it can be). Kept apart so `stop()`'s `PhoneError | null` stays the sample's own type.
 */
export type PhoneErrorCode = PhoneError | 'stateUnreadable' | 'stateFileLocked';

/** What a refused command rejects with (Kotlin `PhoneException`). */
export class PhoneException extends Error {
  readonly error: PhoneErrorCode;

  constructor(error: PhoneErrorCode) {
    super(`The Core refused the command: ${error}`);
    this.name = 'PhoneException';
    this.error = error;
  }
}

/**
 * Swift `MessageFailure`: the message did not go, or the far end did not take it. `status` is the refusal the server
 * answered, absent when there was none (no answer, or the phone stopped).
 */
export class MessageFailure extends Error {
  readonly status?: number;
  readonly reason: string;

  constructor(reason: string, status?: number) {
    super(`The message was not delivered: ${reason}`);
    this.name = 'MessageFailure';
    this.reason = reason;
    if (status !== undefined) this.status = status;
  }
}

/** `<PhoneId>/<core id>`: unique across the `Accounts`, as `CallId`. */
export type MessageId = string;

/** Swift `MessageEvent` (end-to-end cases included). `received` is for plain and end-to-end text; `encrypted` tells them apart. */
export type MessageEvent =
  | { kind: 'received'; from: string; text: string; encrypted: boolean }
  | { kind: 'delivered'; id: MessageId }
  | { kind: 'trusted' | 'keyChanged'; peer: string; safetyNumber: string }
  | { kind: 'undecryptable'; peer: string }
  /** The E2E state could not be saved: the account is stopped. */
  | { kind: 'stateSaveFailed' };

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

/**
 * The way of a call's audio or video, for an account with ICE. `normal`: nothing is known to be wrong. `interrupted`: the far end has
 * not answered for 15 s, what is sent may be lost; after 30 s the phone stops sending the stream, and a call none of whose streams has
 * a way ends with `mediaTimeout`. `failed`: no way was found in 15 s; the phone looks for about 25 s more, but a call in which nothing
 * is heard ends with `mediaTimeout` 30 s after the answer.
 */
export type MediaPath = 'normal' | 'interrupted' | 'failed';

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
  /** `normal` again when there is a way after an interruption or a failure. */
  audioPath: MediaPath;
  /** The same for the pictures, which have a way of their own. */
  videoPath: MediaPath;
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
  | { type: 'mode'; account: PhoneId; call: CallId; mode: Mode }
  | { type: 'message'; account: PhoneId; message: MessageEvent };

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

/**
 * What only a phone with ICE needs, beside `WiseSipPhone` (the sample's own `WiseSipPhone` and its simulated phone do not have it;
 * the module's exported object implements both).
 */
export interface WiseSipIce {
  /**
   * Swift `Phone.setICEServers(_:)`: replaces the ICE servers of a running phone, all of them (the passwords of TURN servers often
   * expire). Calls that begin from now on ask the new ones; a call that has begun keeps what it got from the old ones. `list` still
   * gives the account as it was added. No effect with `ice` `off`. Rejects as `add` does for a bad list, which changes nothing.
   */
  setIceServers(phone: PhoneId, servers: IceServer[]): Promise<void>;
}

/**
 * Messaging and end-to-end text, beside `WiseSipPhone` (the sample's own `WiseSipPhone` and its simulated phone do not have
 * these, so they are a separate interface; the module's exported object implements both). Events come through
 * `WiseSipPhone.subscribe` as `{ type: 'message' }`.
 */
export interface WiseSipMessaging {
  /**
   * Like `add`, with end-to-end text: the key and state live in the module's store under `namespace`. `newIdentity` is true
   * when a new key met a saved state (the key was lost): the state is dropped and a new identity begins; a first start is not one. Rejects `PhoneException('stateFileLocked')` for a stale state, or a
   * lost key's state, that cannot be deleted (no key is kept for the lost key's: the next start tries again), and `PhoneException('stateUnreadable')` for a state file that
   * cannot be read (the file is kept).
   */
  addWithEndToEnd(account: Account, namespace: string): Promise<{ phone: PhoneId; newIdentity: boolean }>;
  /** Sends text; resolves with the id the later `delivered` event names. Rejects `MessageFailure` or `PhoneException`. */
  sendText(phone: PhoneId, to: string, text: string): Promise<MessageId>;
  /** Swift `acceptIdentity`: trust the peer's new key. */
  acceptIdentity(phone: PhoneId, peer: string, safetyNumber: string): Promise<void>;
  /** Swift `rejectIdentity`. */
  rejectIdentity(phone: PhoneId, peer: string, safetyNumber: string): Promise<void>;
  /** Swift `safetyNumber(for:)`: null when none is known yet. */
  safetyNumber(phone: PhoneId, peer: string): Promise<string | null>;
  /** Deletes the key and state of `user` under `namespace`. */
  forgetEndToEnd(namespace: string, user: string): Promise<void>;
}
