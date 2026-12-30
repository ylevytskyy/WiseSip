// The options of an automated run (Swift MessengerKit/Automation/LaunchOptions.swift). They reach the app from three
// sources and are all parsed to one `LaunchOptions`:
//   - the deep link `wisesip-messenger://launch?<query>` (Android and iOS),
//   - iOS launch arguments, `-name value` pairs read by name (`xcrun simctl launch <device> <bundle> -lang uk`),
//   - the web query `?<query>`.
// The names are Swift's without the dashes: data-dir, account, transport, ca-file, ca-pem, media-encryption, key-exchange, ice, turn, turn-later, follow-network, synthetic, seed,
// shots-dir, appearance, lang, script. They carry passwords, so they are honoured only when `automationAllowed` is true (the
// softphone's rule: `__DEV__ || EXPO_PUBLIC_WISESIP_AUTOMATION === '1'`); otherwise everything is ignored.

import type { Ice, KeyExchange, MediaEncryption } from 'wisesip-expo/src/types';

/** One step of `script`: what a person would do, done by the app itself. */
export type ScriptStep =
  /** Seconds to let pass before the next step. */
  | { kind: 'wait'; seconds: number }
  | { kind: 'text'; peer: string; text: string }
  | { kind: 'call'; peer: string; video: boolean }
  /** Answers the call that rings (waits for one, up to 30 s). */
  | { kind: 'answer' }
  | { kind: 'hangUp' }
  | { kind: 'acceptKey'; peer: string }
  | { kind: 'open'; peer: string }
  | { kind: 'screen'; screen: ScreenName }
  /** Announces the screen as shot `<name>` and holds it until the gate acknowledges it. */
  | { kind: 'screenshot'; name: string }
  | { kind: 'quit' };

export type ScreenName = 'chats' | 'conversation' | 'calls' | 'contact';
export type LaunchTransport = 'udp' | 'tcp' | 'tls';
export type Appearance = 'system' | 'light' | 'dark';

const screens: readonly string[] = ['chats', 'conversation', 'calls', 'contact'];
const transports: readonly string[] = ['udp', 'tcp', 'tls'];
const encryptions: readonly string[] = ['off', 'optional', 'required'];
const keyExchanges: readonly string[] = ['sdes', 'dtls'];
const iceSettings: readonly string[] = ['off', 'on', 'relayOnly'];
const appearances: readonly string[] = ['system', 'light', 'dark'];
const DECIMAL = /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/;
const BASE64 = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;
const SHOT_NAME = /^[a-z0-9-]{1,40}$/;

/** Swift `split(separator:, maxSplits: 1, omittingEmptySubsequences: false)`. */
function splitOnce(text: string, separator: string): string[] {
  const at = text.indexOf(separator);
  return at < 0 ? [text] : [text.slice(0, at), text.slice(at + separator.length)];
}

/** `wait=2`, `text=1212:Hi`, `call=1212`, `call-audio=1212`, `answer`, `hang-up`, `accept-key=1212`, `open=1212`,
 * `screen=calls`, `screenshot=chat-list`, `quit`; null for anything else. A text may hold colons but not a comma. */
export function parseScriptStep(step: string): ScriptStep | null {
  const parts = splitOnce(step, '=');
  const name = parts[0];
  const hasEquals = parts.length === 2;
  const value = hasEquals && parts[1] !== '' ? parts[1] : null;
  if (value !== null) {
    switch (name) {
      case 'wait': {
        if (!DECIMAL.test(value)) return null;
        const seconds = Number(value);
        return Number.isFinite(seconds) && seconds >= 0 && seconds <= 3600 ? { kind: 'wait', seconds } : null;
      }
      case 'text': {
        const pair = splitOnce(value, ':');
        return pair.length === 2 && pair[0] !== '' && pair[1] !== '' ? { kind: 'text', peer: pair[0], text: pair[1] } : null;
      }
      case 'call': return { kind: 'call', peer: value, video: true };
      case 'call-audio': return { kind: 'call', peer: value, video: false };
      case 'accept-key': return { kind: 'acceptKey', peer: value };
      case 'open': return { kind: 'open', peer: value };
      case 'screen': return screens.includes(value) ? { kind: 'screen', screen: value as ScreenName } : null;
      case 'screenshot': return SHOT_NAME.test(value) ? { kind: 'screenshot', name: value } : null;
      default: return null;
    }
  }
  if (hasEquals) return null;
  switch (name) {
    case 'answer': return { kind: 'answer' };
    case 'hang-up': return { kind: 'hangUp' };
    case 'quit': return { kind: 'quit' };
    default: return null;
  }
}

export type LaunchOptionsErrorKind = 'unknownOption' | 'missingValue' | 'badValue' | 'badScriptStep';

/** Why the launch options were refused. Names a known option or a position, never a value (an account's password). */
export class LaunchOptionsError extends Error {
  constructor(
    readonly kind: LaunchOptionsErrorKind,
    /** The known option a value is missing or bad for. */
    readonly option?: string,
    /** The pair (unknownOption) or script step (badScriptStep), from 0. */
    readonly position?: number,
  ) {
    super(
      kind === 'unknownOption' ? `unknown option at argument ${position}`
        : kind === 'missingValue' ? `${option} has no value`
          : kind === 'badValue' ? `${option} has a bad value`
            : `script step ${position} is not a step`,
    );
    this.name = 'LaunchOptionsError';
  }
}

/** `account=user:password@host:port`. The password never shows: not in `toString`, JSON, `keys` or a console dump. */
export class LaunchAccount {
  readonly user!: string;
  readonly host!: string;
  readonly port!: number;
  readonly password!: string;

  constructor(user: string, password: string, host: string, port: number) {
    this.user = user;
    this.host = host;
    this.port = port;
    Object.defineProperty(this, 'password', { value: password, enumerable: false, writable: false });
  }

  toString(): string {
    return `${this.user}:<password>@${this.host}:${this.port}`;
  }

  toJSON(): { user: string; host: string; port: number } {
    return { user: this.user, host: this.host, port: this.port };
  }

  /** The user is what precedes the first colon, the host and port what follows the last at sign. */
  static parse(text: string): LaunchAccount | null {
    const colon = text.indexOf(':');
    const at = text.lastIndexOf('@');
    if (colon < 0 || at < 0 || colon > at) return null;
    const hostPort = text.slice(at + 1);
    const portColon = hostPort.lastIndexOf(':');
    if (portColon < 0) return null;
    const portText = hostPort.slice(portColon + 1);
    const port = /^\d+$/.test(portText) ? Number(portText) : 0;
    const user = text.slice(0, colon);
    const host = hostPort.slice(0, portColon);
    if (port < 1 || port > 65535 || user === '' || host === '' || colon + 1 >= at) return null;
    return new LaunchAccount(user, text.slice(colon + 1, at), host, port);
  }
}

export interface LaunchOptions {
  /** The store, state files, CA copy and secure-store service of this run. */
  dataDir?: string;
  account?: LaunchAccount;
  transport?: LaunchTransport;
  /** A path of the CA certificate. */
  caFile?: string;
  /** The CA certificate itself, base64 (an emulator cannot read a host path; the certificate is public). */
  caPem?: string;
  /** `media-encryption` and `key-exchange`: for every account of this run, not stored. */
  mediaEncryption?: MediaEncryption;
  keyExchange?: KeyExchange;
  /** `ice` (off, on, relayOnly) and `turn` (`user:password@host:port`, a TURN server over UDP): for every account of this run, not stored. */
  ice?: Ice;
  turn?: LaunchAccount;
  /** `turn-later`, as `turn`: the server that each running account gets with `setIceServers`, as an app does when a TURN password has expired. */
  turnLater?: LaunchAccount;
  /** `follow-network`: every account of this run follows network changes; not stored. */
  followNetwork: boolean;
  synthetic: boolean;
  /** `seed`: fill an empty store with the sample chats and calls (`DemoSeed`). */
  seed: boolean;
  /** Where the gate writes its acknowledgements of a `screenshot` step. */
  shotsDir?: string;
  appearance?: Appearance;
  /** `en` or `uk`. */
  lang?: 'en' | 'uk';
  script: ScriptStep[];
}

export function defaultLaunchOptions(): LaunchOptions {
  return { followNetwork: false, synthetic: false, seed: false, script: [] };
}

export function isEmpty(options: LaunchOptions): boolean {
  return (
    options.dataDir === undefined && options.account === undefined && options.transport === undefined &&
    options.caFile === undefined && options.caPem === undefined && options.mediaEncryption === undefined &&
    options.keyExchange === undefined && options.ice === undefined && options.turn === undefined && options.turnLater === undefined &&
    !options.followNetwork && !options.synthetic && !options.seed && options.shotsDir === undefined && options.appearance === undefined && options.lang === undefined && options.script.length === 0
  );
}

/** The names the options are read by, in every source. */
export const launchOptionNames: readonly string[] = [
  'data-dir', 'account', 'transport', 'ca-file', 'ca-pem', 'media-encryption', 'key-exchange', 'ice', 'turn', 'turn-later', 'follow-network',
  'synthetic', 'seed',
  'shots-dir', 'appearance', 'lang', 'script',
];

type Pair = readonly [name: string, value: string | undefined];

/** The options of the pairs, in order (a later pair of a name wins). Nothing is half applied: any bad pair throws. */
function readPairs(pairs: readonly Pair[]): LaunchOptions {
  const o = defaultLaunchOptions();
  pairs.forEach(([name, raw], position) => {
    if (!launchOptionNames.includes(name)) throw new LaunchOptionsError('unknownOption', undefined, position);
    const isFlag = name === 'follow-network' || name === 'synthetic' || name === 'seed';
    if (isFlag) {
      const on = raw === undefined || raw === '' || raw === '1' || raw === 'true';
      if (!on && raw !== '0' && raw !== 'false') throw new LaunchOptionsError('badValue', name);
      if (name === 'follow-network') o.followNetwork = on;
      else if (name === 'synthetic') o.synthetic = on;
      else o.seed = on;
      return;
    }
    if (raw === undefined || raw === '') throw new LaunchOptionsError('missingValue', name);
    const bad = () => new LaunchOptionsError('badValue', name);
    switch (name) {
      case 'data-dir': o.dataDir = raw; break;
      case 'account': {
        const account = LaunchAccount.parse(raw);
        if (!account) throw bad();
        o.account = account;
        break;
      }
      case 'transport': {
        const transport = raw.toLowerCase();
        if (!transports.includes(transport)) throw bad();
        o.transport = transport as LaunchTransport;
        break;
      }
      case 'ca-file': o.caFile = raw; break;
      case 'ca-pem':
        if (!BASE64.test(raw)) throw bad();
        o.caPem = raw;
        break;
      case 'media-encryption':
        if (!encryptions.includes(raw)) throw bad();
        o.mediaEncryption = raw as MediaEncryption;
        break;
      case 'key-exchange':
        if (!keyExchanges.includes(raw)) throw bad();
        o.keyExchange = raw as KeyExchange;
        break;
      case 'ice':
        if (!iceSettings.includes(raw)) throw bad();
        o.ice = raw as Ice;
        break;
      case 'turn':
      case 'turn-later': {
        const turn = LaunchAccount.parse(raw);
        if (!turn) throw bad();
        if (name === 'turn') o.turn = turn;
        else o.turnLater = turn;
        break;
      }
      case 'shots-dir': o.shotsDir = raw; break;
      case 'appearance':
        if (!appearances.includes(raw)) throw bad();
        o.appearance = raw as Appearance;
        break;
      case 'lang':
        if (raw !== 'en' && raw !== 'uk') throw bad();
        o.lang = raw;
        break;
      default: { // script
        o.script = raw.split(',').map((text, step) => {
          const parsed = parseScriptStep(text);
          if (!parsed) throw new LaunchOptionsError('badScriptStep', undefined, step);
          return parsed;
        });
      }
    }
  });
  return o;
}

function decode(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

/** The pairs of a query. Accepts a whole URL, a `?query` or the bare query; a fragment is dropped. */
function queryPairs(url: string): Pair[] {
  const noFragment = url.split('#')[0];
  const at = noFragment.indexOf('?');
  const query = at >= 0 ? noFragment.slice(at + 1) : noFragment.includes('://') ? '' : noFragment;
  return query
    .split('&')
    .filter((pair) => pair !== '')
    .map((pair): Pair => {
      const eq = pair.indexOf('=');
      return eq < 0 ? [decode(pair), undefined] : [decode(pair.slice(0, eq)), decode(pair.slice(eq + 1))];
    });
}

/** The web query (`?data-dir=...&script=...`), or any URL with a query. Ignored entirely unless `automationAllowed`. Throws `LaunchOptionsError`. */
export function parseLaunchQuery(url: string, automationAllowed: boolean): LaunchOptions {
  return automationAllowed ? readPairs(queryPairs(url)) : defaultLaunchOptions();
}

/**
 * The launch of a native build: the deep link `wisesip-messenger://launch?<query>` (null when there is none) and the iOS
 * launch arguments, read by name through `argument`. A name in the link wins over the argument of that name; a link
 * with an unknown name throws. Ignored entirely, and `argument` never called, unless `automationAllowed`.
 */
export function parseNativeLaunch(
  url: string | null,
  argument: (name: string) => string | undefined,
  automationAllowed: boolean,
): LaunchOptions {
  if (!automationAllowed) return defaultLaunchOptions();
  const pairs = url === null ? [] : queryPairs(url);
  for (const name of launchOptionNames) {
    if (pairs.some(([n]) => n === name)) continue;
    const value = argument(name);
    if (value !== undefined) pairs.push([name, value]);
  }
  return readPairs(pairs);
}

/** The secure-store service of this run: the app's plus the data directory's name, so runs never share keys or trust. */
export function secureStoreService(options: LaunchOptions, base = 'org.wisesip.messenger.expo'): string {
  if (options.dataDir === undefined) return base;
  const name = options.dataDir.split('/').filter((part) => part !== '').pop() ?? '';
  return name === '' ? base : `${base}.${name}`;
}
