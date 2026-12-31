import { MessageFailure, PhoneException } from './types';
import type {
  Account, CallEnd, CallId, CallInfo, CallStats, IceServer, MediaMode, MediaPath, MessageEvent, MessageId, Mode, PhoneError, PhoneErrorCode,
  PhoneId, PhoneListener, Registration, WiseSipIce, WiseSipMessaging, WiseSipPhone,
} from './types';

/** What the Swift module `WiseSipExpo` offers; the one event `onRegistrationChanged` is flat (Expo events are dictionaries). */
export interface NativeRegistrationChange {
  phone: PhoneId;
  kind: 'registering' | 'registered' | 'failed' | 'lost' | 'stopped';
  expires?: number;
  status?: number;
  reason?: string;
}

/**
 * A call as the Swift module reports it: `end` and `end.sipStatus` are absent (or null) when there are none; a module older than
 * ICE has no paths.
 */
export type NativeCallInfo = Omit<CallInfo, 'end' | 'audioPath' | 'videoPath'> & {
  audioPath?: MediaPath | null;
  videoPath?: MediaPath | null;
  end?: { kind: CallEnd['kind']; sipStatus?: number | null; reason: string; report: string } | null;
};

/** The second Expo event: calls and the Bridge's modes (flat `type` + `account`, the call nested). */
export type NativeCallEvent =
  | { type: 'incoming' | 'call'; account: PhoneId; call: NativeCallInfo }
  | { type: 'mode'; account: PhoneId; callId: CallId; mode: Mode };

/** The third Expo event: flat, `kind` as `MessageEvent.kind`, the other fields by kind (see `messageOf`). */
export interface NativeMessageEvent {
  phone: PhoneId;
  kind: MessageEvent['kind'];
  id?: MessageId;
  from?: string;
  text?: string;
  encrypted?: boolean;
  peer?: string;
  safetyNumber?: string;
}

export interface NativeEvents {
  onRegistrationChanged: NativeRegistrationChange;
  onCallEvent: NativeCallEvent;
  onMessageEvent: NativeMessageEvent;
}

/**
 * What a native `sendText` resolves with when the message did not go or the far end did not take it (`status`: the server's
 * refusal). A resolved value, not a rejection: Expo passes only `code` and `message` of a native error to JS.
 */
export interface NativeSendFailure {
  failure: { reason: string; status?: number | null };
}

/**
 * The messaging functions of the native module. `sendText` resolves with the id, or with `NativeSendFailure`; other refusals
 * reject with a `PhoneErrorCode` code (`addWithEndToEnd` may reject with `stateUnreadable` or `stateFileLocked`).
 */
export interface NativeWiseSipMessaging {
  addWithEndToEnd(account: Account, namespace: string): Promise<{ phone: PhoneId; newIdentity: boolean }>;
  sendText(phone: PhoneId, to: string, text: string): Promise<MessageId | NativeSendFailure>;
  acceptIdentity(phone: PhoneId, peer: string, safetyNumber: string): Promise<void>;
  rejectIdentity(phone: PhoneId, peer: string, safetyNumber: string): Promise<void>;
  safetyNumber(phone: PhoneId, peer: string): Promise<string | null | undefined>;
  forgetEndToEnd(namespace: string, user: string): Promise<void>;
}

/** What a native module with ICE has; one without it would take an account's `ice` for nothing. */
export interface NativeWiseSipIce {
  setIceServers(phone: PhoneId, servers: IceServer[]): Promise<void>;
}

/** What a native module that can follow network changes has; an older one would take the setting for nothing. */
export interface NativeWiseSipNetworkChanges {
  readonly followsNetworkChanges: boolean;
}

export interface NativeWiseSip {
  /** `microphoneToneHz` 0: none given (the module's own tone). */
  createAccounts(media: MediaMode, microphoneToneHz: number): Promise<void>;
  stop(): Promise<PhoneError | null>;
  list(): Promise<Account[]>;
  add(account: Account): Promise<PhoneId>;
  remove(phone: PhoneId): Promise<void>;
  calls(): Promise<NativeCallInfo[]>;
  startCall(phone: PhoneId, target: string, video: boolean): Promise<CallId>;
  answer(call: CallId, video: boolean): Promise<void>;
  decline(call: CallId): Promise<void>;
  hangUp(call: CallId): Promise<void>;
  hold(call: CallId): Promise<void>;
  resume(call: CallId): Promise<void>;
  sendDtmf(call: CallId, digits: string): Promise<void>;
  merge(calls: CallId[]): Promise<void>;
  split(call: CallId): Promise<void>;
  focus(call: CallId): Promise<void>;
  setMuted(phone: PhoneId, muted: boolean): Promise<void>;
  setCameraEnabled(phone: PhoneId, enabled: boolean): Promise<void>;
  stats(call: CallId): Promise<CallStats | null>;
  addListener<K extends keyof NativeEvents>(name: K, listener: (payload: NativeEvents[K]) => void): { remove(): void };
}

function registrationOf(c: NativeRegistrationChange): Registration {
  switch (c.kind) {
    case 'registered': return { kind: 'registered', expires: c.expires ?? 0 };
    case 'failed': return { kind: 'failed', status: c.status ?? null, reason: c.reason ?? '' };
    case 'lost': return { kind: 'lost', reason: c.reason ?? '' };
    case 'registering': return { kind: 'registering' };
    case 'stopped': return { kind: 'stopped' };
  }
}

function callInfoOf(c: NativeCallInfo): CallInfo {
  const end = c.end ? { kind: c.end.kind, sipStatus: c.end.sipStatus ?? null, reason: c.end.reason, report: c.end.report } : null;
  return { ...c, audioPath: c.audioPath ?? 'normal', videoPath: c.videoPath ?? 'normal', end };
}

const phoneErrors: ReadonlySet<string> = new Set<PhoneErrorCode>([
  'invalidArgument', 'stopped', 'notRegistered', 'busy', 'noSuchCall', 'wrongState',
  'unsupported', 'inCallback', 'merged', 'notMerged', 'abiMismatch', 'stateUnreadable', 'stateFileLocked',
]);

function messageOf(m: NativeMessageEvent): MessageEvent {
  switch (m.kind) {
    case 'received': return { kind: 'received', from: m.from ?? '', text: m.text ?? '', encrypted: m.encrypted ?? false };
    case 'delivered': return { kind: 'delivered', id: m.id ?? '' };
    case 'trusted':
    case 'keyChanged': return { kind: m.kind, peer: m.peer ?? '', safetyNumber: m.safetyNumber ?? '' };
    case 'undecryptable': return { kind: 'undecryptable', peer: m.peer ?? '' };
    case 'stateSaveFailed': return { kind: 'stateSaveFailed' };
  }
}

/** A native refusal carries the Swift `PhoneError` case name as its code; it becomes a `PhoneException`. */
async function refused<T>(call: Promise<T>): Promise<T> {
  try {
    return await call;
  } catch (e) {
    const code = (e as { code?: unknown } | null)?.code;
    if (typeof code === 'string' && phoneErrors.has(code)) throw new PhoneException(code as PhoneErrorCode);
    throw e;
  }
}

/**
 * `native` may be a module older than this file. Without the messaging functions each messaging command rejects
 * `PhoneException('unsupported')`; without ICE so do `setIceServers` and an account with `ice`: that module would drop the
 * setting in silence, and a `relayOnly` phone would show its addresses. An account with `followsNetworkChanges` is refused in the
 * same way by a module that cannot follow them.
 */
export function createPhone(
  native: NativeWiseSip & Partial<NativeWiseSipMessaging & NativeWiseSipIce & NativeWiseSipNetworkChanges>,
): WiseSipPhone & WiseSipMessaging & WiseSipIce {
  type Later = NativeWiseSipMessaging & NativeWiseSipIce;
  const later = <K extends keyof Later>(name: K) =>
    (...args: Parameters<Later[K]>): ReturnType<Later[K]> => {
      const fn = native[name] as ((...a: unknown[]) => unknown) | undefined;
      return (fn ? refused(fn.apply(native, args) as Promise<unknown>) : Promise.reject(new PhoneException('unsupported'))) as ReturnType<Later[K]>;
    };
  const checkSettings = ({ ice, followsNetworkChanges }: Account) => {
    if (followsNetworkChanges && !native.followsNetworkChanges) throw new PhoneException('unsupported');
    if (ice !== undefined && ice !== 'off' && !native.setIceServers) throw new PhoneException('unsupported');
  };
  return {
    addWithEndToEnd: async (account, namespace) => {
      checkSettings(account);
      return later('addWithEndToEnd')(account, namespace);
    },
    sendText: async (phone, to, text) => {
      const sent = await later('sendText')(phone, to, text);
      if (typeof sent === 'string') return sent;
      const { reason, status } = sent.failure;
      throw new MessageFailure(reason, typeof status === 'number' ? status : undefined);
    },
    acceptIdentity: later('acceptIdentity'),
    rejectIdentity: later('rejectIdentity'),
    safetyNumber: async (phone, peer) => (await later('safetyNumber')(phone, peer)) ?? null,
    forgetEndToEnd: later('forgetEndToEnd'),
    setIceServers: later('setIceServers'),
    createAccounts: ({ media, microphoneToneHz }) => refused(native.createAccounts(media, microphoneToneHz ?? 0)),
    stop: () => refused(native.stop()),
    list: () => refused(native.list()),
    calls: async () => (await refused(native.calls())).map(callInfoOf),
    add: async (account) => {
      checkSettings(account);
      return refused(native.add(account));
    },
    remove: (phone) => refused(native.remove(phone)),
    startCall: (phone, target, video) => refused(native.startCall(phone, target, video)),
    answer: (call, video) => refused(native.answer(call, video)),
    decline: (call) => refused(native.decline(call)),
    hangUp: (call) => refused(native.hangUp(call)),
    hold: (call) => refused(native.hold(call)),
    resume: (call) => refused(native.resume(call)),
    sendDtmf: (call, digits) => refused(native.sendDtmf(call, digits)),
    merge: (calls) => refused(native.merge(calls)),
    split: (call) => refused(native.split(call)),
    focus: (call) => refused(native.focus(call)),
    setMuted: (phone, muted) => refused(native.setMuted(phone, muted)),
    setCameraEnabled: (phone, enabled) => refused(native.setCameraEnabled(phone, enabled)),
    stats: (call) => refused(native.stats(call)),
    subscribe(listener: PhoneListener) {
      const subs = [
        native.addListener('onRegistrationChanged', (c) =>
          listener({ type: 'registration', account: c.phone, registration: registrationOf(c) })),
        native.addListener('onCallEvent', (e) =>
          listener(e.type === 'mode'
            ? { type: 'mode', account: e.account, call: e.callId, mode: e.mode }
            : { type: e.type, account: e.account, call: callInfoOf(e.call) })),
        native.addListener('onMessageEvent', (m) => listener({ type: 'message', account: m.phone, message: messageOf(m) })),
      ];
      return () => subs.forEach((s) => s.remove());
    },
  };
}
